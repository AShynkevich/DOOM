// SPDX-License-Identifier: GPL-2.0-only

//! End-to-end CLI/error-path tests for M5 parity.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_wad() -> Option<PathBuf> {
    let dir = env::var("DOOM_TEST_WADS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("testdata")
                .join("wads")
        });
    let mut wads: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("wad"))
        })
        .collect();
    wads.sort();
    wads.into_iter().next()
}

fn has_lump(wad: &Path, lump: &str) -> bool {
    let data = fs::read(wad).unwrap_or_default();
    if data.len() < 12 {
        return false;
    }
    let n = i32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let off = i32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    if n > 1_000_000 || off > data.len() {
        return false;
    }
    for i in 0..n {
        let entry = off + i * 16;
        if entry + 16 > data.len() {
            break;
        }
        let raw = &data[entry + 8..entry + 16];
        let name = raw
            .split(|&b| b == 0)
            .next()
            .unwrap_or(&[])
            .to_ascii_uppercase();
        let probe = lump.as_bytes().to_ascii_uppercase();
        if name == probe.as_slice() {
            return true;
        }
    }
    false
}

#[test]
fn fatal_cli_errors_use_c_error_prefix_and_exit_255() {
    let Some(wad) = find_wad() else {
        return;
    };
    let bin = env!("CARGO_BIN_EXE_doom");
    let out = Command::new(bin)
        .args(["--render-frame", "BADMAP", "--wad", wad.to_str().unwrap()])
        .output()
        .expect("run bad map");
    assert_eq!(out.status.code(), Some(255));
    assert!(
        String::from_utf8_lossy(&out.stderr).starts_with("Error: "),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn response_file_expands_before_headless_dispatch() {
    let Some(wad) = find_wad() else {
        return;
    };
    let bin = env!("CARGO_BIN_EXE_doom");
    let base = env::temp_dir().join(format!("doom-response-e2e-{}", std::process::id()));
    let response = base.with_extension("rsp");
    let out_path = base.with_extension("bmp");
    let text = format!(
        "--render-frame E1M1 --wad \"{}\" --preset 320x200 --out \"{}\"",
        wad.display(),
        out_path.display()
    );
    fs::write(&response, text).expect("write response file");
    let out = Command::new(bin)
        .arg(format!("@{}", response.display()))
        .output()
        .expect("run response file");
    let _ = fs::remove_file(&response);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bmp = fs::read(&out_path).expect("render output from response file");
    let _ = fs::remove_file(&out_path);
    assert_eq!(&bmp[0..2], b"BM");
    let width = i32::from_le_bytes(bmp[18..22].try_into().unwrap());
    let height = i32::from_le_bytes(bmp[22..26].try_into().unwrap());
    assert_eq!((width, height), (320, 200));
}

#[test]
fn timedemo_reports_c_error_and_exits_255() {
    let Some(wad) = find_wad() else {
        return;
    };
    if !has_lump(&wad, "DEMO1") {
        return;
    }
    let bin = env!("CARGO_BIN_EXE_doom");
    let out = Command::new(bin)
        .args([
            "-timedemo",
            "DEMO1",
            "-nodraw",
            "-iwad",
            wad.to_str().unwrap(),
        ])
        .output()
        .expect("run timedemo");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(255), "stderr: {stderr}");
    assert!(
        stderr.contains("Error: timed 1710 gametics in"),
        "unexpected stderr: {stderr}"
    );
}
