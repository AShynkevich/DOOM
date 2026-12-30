// SPDX-License-Identifier: GPL-2.0-only

//! End-to-end smoke tests for the headless CLI renderer commands.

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

fn temp_bmp(label: &str) -> PathBuf {
    env::temp_dir().join(format!(
        "doom-render-cli-{label}-{}.bmp",
        std::process::id()
    ))
}

fn bmp_info(path: &Path) -> (u32, u32, u32, Vec<u8>) {
    let data = fs::read(path).expect("read bmp");
    assert_eq!(&data[0..2], b"BM");
    let offset = u32::from_le_bytes(data[10..14].try_into().unwrap()) as usize;
    let width = i32::from_le_bytes(data[18..22].try_into().unwrap()) as u32;
    let height = i32::from_le_bytes(data[22..26].try_into().unwrap()) as u32;
    let bpp = u16::from_le_bytes(data[28..30].try_into().unwrap()) as u32;
    (width, height, bpp, data[offset..].to_vec())
}

#[test]
fn render_frame_and_ui_cli_write_requested_bmp_sizes() {
    let Some(wad) = find_wad() else {
        return;
    };
    let bin = env!("CARGO_BIN_EXE_doom");

    let classic = temp_bmp("classic");
    let status = Command::new(bin)
        .args([
            "--render-frame",
            "E1M1",
            "--wad",
            wad.to_str().unwrap(),
            "--width",
            "320",
            "--height",
            "200",
            "--tic",
            "1",
            "--out",
            classic.to_str().unwrap(),
        ])
        .status()
        .expect("run doom --render-frame");
    assert!(status.success());
    let (w, h, bpp, _) = bmp_info(&classic);
    assert_eq!((w, h, bpp), (320, 200, 24));
    let _ = fs::remove_file(&classic);

    let hud = temp_bmp("hud");
    let status = Command::new(bin)
        .args([
            "--render-frame",
            "E1M1",
            "--ui",
            "--wad",
            wad.to_str().unwrap(),
            "--width",
            "1280",
            "--height",
            "720",
            "--aspect",
            "widescreen",
            "--screenblocks",
            "9",
            "--tic",
            "2",
            "--out",
            hud.to_str().unwrap(),
        ])
        .status()
        .expect("run doom --render-frame --ui");
    assert!(status.success());
    let (w, h, bpp, pixels) = bmp_info(&hud);
    assert_eq!((w, h, bpp), (1280, 720, 24));
    let non_black = pixels
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|px| **px != [0, 0, 0])
        .count();
    assert!(
        non_black > (1280 * 720) / 4,
        "composited HUD frame unexpectedly blank"
    );
    let _ = fs::remove_file(&hud);
}
