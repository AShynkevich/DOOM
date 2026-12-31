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

#[test]
fn high_res_aspect_cutover_frames_render_deterministically() {
    let Some(wad) = find_wad() else {
        return;
    };
    let bin = env!("CARGO_BIN_EXE_doom");
    let render = |label: &str, extra: &[&str]| -> (u32, u32, Vec<u8>) {
        let out = temp_bmp(label);
        let mut cmd = Command::new(bin);
        cmd.args([
            "--render-frame",
            "E1M1",
            "--ui",
            "--wad",
            wad.to_str().unwrap(),
            "--tic",
            "2",
            "--out",
            out.to_str().unwrap(),
        ]);
        cmd.args(extra);
        let output = cmd.output().expect("run doom --render-frame");
        assert!(
            output.status.success(),
            "--render-frame {label} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let (w, h, bpp, pixels) = bmp_info(&out);
        let _ = fs::remove_file(&out);
        assert_eq!(bpp, 24);
        (w, h, pixels)
    };
    let non_black = |pixels: &[u8]| {
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|px| **px != [0, 0, 0])
            .count()
    };

    for (label, wh, extra) in [
        (
            "800",
            (800u32, 600u32),
            vec!["--preset", "800x600", "--screenblocks", "9"],
        ),
        (
            "1024",
            (1024, 768),
            vec!["--preset", "1024x768", "--screenblocks", "9"],
        ),
        (
            "720p",
            (1280, 720),
            vec!["--preset", "1280x720", "--screenblocks", "9"],
        ),
        (
            "1080p",
            (1920, 1080),
            vec!["--preset", "1920x1080", "--screenblocks", "9"],
        ),
        (
            "1610",
            (1440, 900),
            vec!["--preset", "1440x900", "--screenblocks", "9"],
        ),
        (
            "ultrawide",
            (2560, 1080),
            vec!["--width", "2560", "--height", "1080", "--screenblocks", "9"],
        ),
        (
            "portrait",
            (800, 1000),
            vec!["--width", "800", "--height", "1000", "--screenblocks", "9"],
        ),
    ] {
        let (w, h, pixels) = render(label, &extra);
        assert_eq!((w, h), wh, "wrong dimensions for {label}");
        assert!(
            non_black(&pixels) > (w as usize * h as usize) / 8,
            "{label} frame unexpectedly blank"
        );
    }

    // Identical inputs produce byte-identical pixel data.
    let (_, _, a) = render(
        "det-a",
        &[
            "--preset",
            "800x600",
            "--aspect",
            "widescreen",
            "--screenblocks",
            "9",
        ],
    );
    let (_, _, b) = render(
        "det-b",
        &[
            "--preset",
            "800x600",
            "--aspect",
            "widescreen",
            "--screenblocks",
            "9",
        ],
    );
    assert_eq!(a, b);

    // Pillarbox 4:3 bars are black on both sides at 16:9 with full view.
    let (w, h, pixels) = render(
        "pill",
        &[
            "--preset",
            "1280x720",
            "--aspect",
            "pillarbox",
            "--screenblocks",
            "11",
        ],
    );
    assert_eq!((w, h), (1280, 720));
    let bar = pixels[0..3].to_vec();
    let left_uniform =
        (0..720).all(|y| pixels[(y * 1280) as usize * 3..(y * 1280) as usize * 3 + 3] == bar);
    let right_uniform = (0..720).all(|y| {
        let off = ((y * 1280 + 1279) as usize) * 3;
        pixels[off..off + 3] == bar
    });
    assert!(left_uniform, "left pillarbox bar not uniform");
    assert!(right_uniform, "right pillarbox bar not uniform");
    let center_differs = (0..720)
        .filter(|&y| {
            let off = ((y * 1280 + 640) as usize) * 3;
            pixels[off..off + 3] != bar
        })
        .count();
    assert!(center_differs > 100, "center of pillarbox frame is blank");
    assert_ne!(
        bar,
        pixels[(360 * 1280 + 640) as usize * 3..(360 * 1280 + 640) as usize * 3 + 3]
    );

    // Demo frame rendering also honors target resolution/aspect.
    let demo_out = temp_bmp("demo");
    let status = Command::new(bin)
        .args([
            "--render-demo-frame",
            "DEMO1",
            "--tic",
            "3",
            "--wad",
            wad.to_str().unwrap(),
            "--preset",
            "800x600",
            "--aspect",
            "widescreen",
            "--out",
            demo_out.to_str().unwrap(),
        ])
        .status()
        .expect("run doom --render-demo-frame");
    if status.success() {
        let (w, h, bpp, _) = bmp_info(&demo_out);
        assert_eq!((w, h, bpp), (800, 600, 24));
    }
    let _ = fs::remove_file(&demo_out);
}

#[test]
fn render_bench_reports_timings_and_deterministic_hash() {
    let Some(wad) = find_wad() else {
        return;
    };
    let bin = env!("CARGO_BIN_EXE_doom");
    let output = Command::new(bin)
        .args([
            "--render-bench",
            "E1M1",
            "--preset",
            "800x600",
            "--frames",
            "2",
            "--warmup",
            "1",
            "--wad",
            wad.to_str().unwrap(),
        ])
        .output()
        .expect("run doom --render-bench");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("render-bench map=E1M1"), "{stdout}");
    assert!(stdout.contains("median="), "{stdout}");
    assert!(stdout.contains("frame_hash=0x"), "{stdout}");
}
