// SPDX-License-Identifier: GPL-2.0-only

//! `cargo package-doom` helper: builds the release binary and packages it
//! together with empty `main_wads/` and `custom_wads/` folders (plus docs)
//! into `dist/doom-<version>-<platform>.zip`. No external zip tool needed.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = ((2024 - 1980) << 9) | (1 << 5) | 1;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn workspace_version(root: &Path) -> Result<String, String> {
    let text = fs::read_to_string(root.join("Cargo.toml"))
        .map_err(|e| format!("failed to read Cargo.toml: {e}"))?;
    let mut in_package = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[workspace.package]";
            continue;
        }
        if in_package
            && line.starts_with("version")
            && let Some(start) = line.find('"')
            && let Some(end) = line[start + 1..].find('"')
        {
            return Ok(line[start + 1..start + 1 + end].to_string());
        }
    }
    Err("could not find [workspace.package] version in Cargo.toml".into())
}

/// Normalize a Rust target triple to the archive platform suffix
/// (`linux-x86_64`, `windows-x86_64`, `macos-aarch64`, ...). Without a target
/// use the host OS/architecture naming.
fn platform_tag_for_target(target: Option<&str>) -> String {
    let Some(target) = target else {
        return format!("{}-{}", env::consts::OS, env::consts::ARCH);
    };
    let os = if target.contains("windows") {
        "windows"
    } else if target.contains("apple-darwin") {
        "macos"
    } else if target.contains("linux") {
        "linux"
    } else if target.contains("freebsd") {
        "freebsd"
    } else {
        env::consts::OS
    };
    let arch = target
        .split('-')
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(env::consts::ARCH);
    format!("{os}-{arch}")
}

fn executable_name(target: Option<&str>) -> &'static str {
    let windows = match target {
        Some(target) => target.contains("windows"),
        None => cfg!(windows),
    };
    if windows { "doom.exe" } else { "doom" }
}

fn find_executable(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join(&exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        let candidate = PathBuf::from(home).join(".cargo").join("bin").join(&exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
            crc = (crc >> 1) ^ mask;
        }
    }
    !crc
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

struct ZipWriter {
    data: Vec<u8>,
    central: Vec<u8>,
    entries: u16,
}

impl ZipWriter {
    fn new() -> Self {
        Self {
            data: Vec::new(),
            central: Vec::new(),
            entries: 0,
        }
    }

    fn add(&mut self, name: &str, contents: &[u8], mode: u32, is_dir: bool) {
        let name_bytes = name.as_bytes();
        let crc = if is_dir { 0 } else { crc32(contents) };
        let size = if is_dir { 0 } else { contents.len() as u32 };
        let offset = self.data.len() as u32;
        let flags: u16 = 0x0800; // UTF-8 names
        let method: u16 = 0; // stored

        push_u32(&mut self.data, 0x0403_4b50);
        push_u16(&mut self.data, 20);
        push_u16(&mut self.data, flags);
        push_u16(&mut self.data, method);
        push_u16(&mut self.data, DOS_TIME);
        push_u16(&mut self.data, DOS_DATE);
        push_u32(&mut self.data, crc);
        push_u32(&mut self.data, size);
        push_u32(&mut self.data, size);
        push_u16(&mut self.data, name_bytes.len() as u16);
        push_u16(&mut self.data, 0);
        self.data.extend_from_slice(name_bytes);
        if !is_dir {
            self.data.extend_from_slice(contents);
        }

        push_u32(&mut self.central, 0x0201_4b50);
        push_u16(&mut self.central, 0x0314); // made by Unix, v2.0
        push_u16(&mut self.central, 20);
        push_u16(&mut self.central, flags);
        push_u16(&mut self.central, method);
        push_u16(&mut self.central, DOS_TIME);
        push_u16(&mut self.central, DOS_DATE);
        push_u32(&mut self.central, crc);
        push_u32(&mut self.central, size);
        push_u32(&mut self.central, size);
        push_u16(&mut self.central, name_bytes.len() as u16);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        push_u16(&mut self.central, 0);
        let external = (mode << 16) | if is_dir { 0x10 } else { 0 };
        push_u32(&mut self.central, external);
        push_u32(&mut self.central, offset);
        self.central.extend_from_slice(name_bytes);
        self.entries = self.entries.wrapping_add(1);
    }

    fn finish(mut self) -> Vec<u8> {
        let central_offset = self.data.len() as u32;
        let central_size = self.central.len() as u32;
        self.data.extend_from_slice(&self.central);
        push_u32(&mut self.data, 0x0605_4b50);
        push_u16(&mut self.data, 0);
        push_u16(&mut self.data, 0);
        push_u16(&mut self.data, self.entries);
        push_u16(&mut self.data, self.entries);
        push_u32(&mut self.data, central_size);
        push_u32(&mut self.data, central_offset);
        push_u16(&mut self.data, 0);
        self.data
    }
}

fn usage() {
    println!(
        "Usage: cargo package-doom [--no-build] [--target TRIPLE] [--output-dir DIR]\n\
         Builds the release binary and writes dist/doom-<version>-<platform>.zip\n\
         with the binary plus empty main_wads/ and custom_wads/ folders and docs.\n\
         --target builds/packages a specific Rust target triple (e.g. aarch64-apple-darwin)."
    );
}

fn run() -> Result<(), String> {
    let root = workspace_root();
    let mut build = true;
    let mut target: Option<String> = None;
    let mut output_dir = PathBuf::from("dist");
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-build" => build = false,
            "--output-dir" => {
                output_dir = PathBuf::from(
                    args.next()
                        .ok_or_else(|| "missing value for --output-dir".to_string())?,
                );
            }
            "--target" => {
                target = Some(
                    args.next()
                        .ok_or_else(|| "missing value for --target".to_string())?,
                );
            }
            "--help" | "-h" => {
                usage();
                return Ok(());
            }
            other => {
                if let Some(value) = other.strip_prefix("--output-dir=") {
                    output_dir = PathBuf::from(value);
                } else if let Some(value) = other.strip_prefix("--target=") {
                    target = Some(value.to_string());
                } else {
                    return Err(format!("unknown argument '{other}' (try --help)"));
                }
            }
        }
    }

    if build {
        let cargo = env::var_os("CARGO")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| find_executable("cargo"))
            .ok_or_else(|| "cargo not found; install Rust or add cargo to PATH".to_string())?;
        println!("Building release binary (cargo build --release -p doom --locked)");
        let mut cmd = Command::new(&cargo);
        cmd.args(["build", "--release", "-p", "doom", "--locked"]);
        if let Some(target) = &target {
            cmd.args(["--target", target]);
        }
        let status = cmd
            .current_dir(&root)
            .status()
            .map_err(|e| format!("failed to run cargo: {e}"))?;
        if !status.success() {
            return Err(format!("cargo build failed ({status})"));
        }
    }

    let exe_name = executable_name(target.as_deref());
    let binary = match &target {
        Some(target) => root
            .join("target")
            .join(target)
            .join("release")
            .join(exe_name),
        None => root.join("target").join("release").join(exe_name),
    };
    if !binary.is_file() {
        return Err(format!("release binary not found: {}", binary.display()));
    }
    let version = workspace_version(&root)?;
    let tag = platform_tag_for_target(target.as_deref());
    let base_name = format!("doom-{version}-{tag}");
    let out_dir = if output_dir.is_absolute() {
        output_dir
    } else {
        root.join(output_dir)
    };
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("failed to create {}: {e}", out_dir.display()))?;
    let archive_path = out_dir.join(format!("{base_name}.zip"));
    if archive_path.exists() {
        fs::remove_file(&archive_path)
            .map_err(|e| format!("failed to remove old {}: {e}", archive_path.display()))?;
    }

    let mut zip = ZipWriter::new();
    zip.add(&format!("{base_name}/"), &[], 0o040755, true);
    let bin_bytes =
        fs::read(&binary).map_err(|e| format!("failed to read {}: {e}", binary.display()))?;
    zip.add(
        &format!("{base_name}/{exe_name}"),
        &bin_bytes,
        0o100755,
        false,
    );
    zip.add(&format!("{base_name}/main_wads/"), &[], 0o040755, true);
    zip.add(&format!("{base_name}/custom_wads/"), &[], 0o040755, true);
    let mut docs = Vec::new();
    for doc in ["README.md", "README.TXT", "LICENSE.TXT"] {
        let src = root.join(doc);
        if src.is_file() {
            let data = fs::read(&src).map_err(|e| format!("failed to read {doc}: {e}"))?;
            zip.add(&format!("{base_name}/{doc}"), &data, 0o100644, false);
            docs.push(doc);
        }
    }
    let archive = zip.finish();
    fs::write(&archive_path, &archive)
        .map_err(|e| format!("failed to write {}: {e}", archive_path.display()))?;
    println!(
        "Created {} ({} bytes)",
        archive_path.display(),
        archive.len()
    );
    println!("  {base_name}/{exe_name}");
    println!("  {base_name}/main_wads/");
    println!("  {base_name}/custom_wads/");
    for doc in docs {
        println!("  {base_name}/{doc}");
    }
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_reference_vector() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn target_triples_map_to_archive_platform_tags() {
        assert_eq!(
            platform_tag_for_target(Some("x86_64-unknown-linux-gnu")),
            "linux-x86_64"
        );
        assert_eq!(
            platform_tag_for_target(Some("x86_64-pc-windows-msvc")),
            "windows-x86_64"
        );
        assert_eq!(
            platform_tag_for_target(Some("x86_64-apple-darwin")),
            "macos-x86_64"
        );
        assert_eq!(
            platform_tag_for_target(Some("aarch64-apple-darwin")),
            "macos-aarch64"
        );
        assert_eq!(executable_name(Some("x86_64-pc-windows-msvc")), "doom.exe");
        assert_eq!(executable_name(Some("aarch64-apple-darwin")), "doom");
    }

    fn read_u16(data: &[u8], pos: usize) -> u16 {
        u16::from_le_bytes(data[pos..pos + 2].try_into().unwrap())
    }

    fn read_u32(data: &[u8], pos: usize) -> u32 {
        u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap())
    }

    #[test]
    fn zip_writer_emits_valid_local_and_central_records() {
        let mut zip = ZipWriter::new();
        zip.add("root/", &[], 0o040755, true);
        zip.add("root/main_wads/", &[], 0o040755, true);
        zip.add("root/hello.txt", b"hello doom", 0o100644, false);
        let bytes = zip.finish();

        // First local file header: directory entry.
        assert_eq!(read_u32(&bytes, 0), 0x0403_4b50);
        assert_eq!(read_u16(&bytes, 8), 0); // stored
        assert_eq!(read_u16(&bytes, 26), "root/".len() as u16);
        assert_eq!(&bytes[30..35], b"root/");

        // End-of-central-directory record.
        let eocd = bytes.len() - 22;
        assert_eq!(read_u32(&bytes, eocd), 0x0605_4b50);
        assert_eq!(read_u16(&bytes, eocd + 10), 3);
        let central_offset = read_u32(&bytes, eocd + 16) as usize;
        let central_size = read_u32(&bytes, eocd + 12) as usize;
        assert_eq!(central_offset + central_size, eocd);
        assert_eq!(read_u32(&bytes, central_offset), 0x0201_4b50);

        // Last central directory entry is the file; verify CRC, sizes and mode.
        let mut pos = central_offset;
        let mut last = pos;
        for _ in 0..3 {
            last = pos;
            let name_len = read_u16(&bytes, pos + 28) as usize;
            let extra_len = read_u16(&bytes, pos + 30) as usize;
            let comment_len = read_u16(&bytes, pos + 32) as usize;
            pos += 46 + name_len + extra_len + comment_len;
        }
        assert_eq!(pos, eocd);
        let name_len = read_u16(&bytes, last + 28) as usize;
        assert_eq!(&bytes[last + 46..last + 46 + name_len], b"root/hello.txt");
        assert_eq!(read_u32(&bytes, last + 16), crc32(b"hello doom"));
        assert_eq!(read_u32(&bytes, last + 20), 10); // compressed size
        assert_eq!(read_u32(&bytes, last + 24), 10); // uncompressed size
        assert_eq!(read_u32(&bytes, last + 38), 0o100644 << 16);

        let local_offset = read_u32(&bytes, last + 42) as usize;
        assert_eq!(read_u32(&bytes, local_offset), 0x0403_4b50);
        let local_name_len = read_u16(&bytes, local_offset + 26) as usize;
        let payload = local_offset + 30 + local_name_len;
        assert_eq!(&bytes[payload..payload + 10], b"hello doom");
    }
}
