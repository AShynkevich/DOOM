// SPDX-License-Identifier: GPL-2.0-only

//! Integration tests against a real IWAD in `testdata/wads/` (or
//! `$DOOM_TEST_WADS`). Tests skip cleanly when no WAD is present.

use std::env;
use std::path::{Path, PathBuf};

use doom_core::wad::{LumpName, WadDirectory};

fn wad_dir() -> PathBuf {
    if let Ok(dir) = env::var("DOOM_TEST_WADS") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("testdata")
        .join("wads")
}

fn find_test_wad() -> Option<PathBuf> {
    let dir = wad_dir();
    let entries = std::fs::read_dir(&dir).ok()?;
    let mut wads: Vec<PathBuf> = entries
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

#[test]
fn loads_iwad_directory_and_core_lumps() {
    let Some(path) = find_test_wad() else {
        eprintln!(
            "skipping IWAD test: no .wad file in {} (set DOOM_TEST_WADS to override)",
            wad_dir().display()
        );
        return;
    };

    let mut wads = WadDirectory::new();
    wads.add_file(&path).expect("failed to load IWAD");
    assert!(wads.source_count() >= 1);
    assert!(wads.num_lumps() > 1000, "unexpectedly small IWAD");

    let header = wads
        .sources()
        .next()
        .and_then(|(_, header)| header)
        .expect("expected a WAD header");
    assert!(header.is_iwad(), "test asset should be an IWAD");

    let playpal_index = wads
        .check_num_for_name("playpal")
        .expect("PLAYPAL lump not found");
    assert_eq!(
        wads.check_num_for_name("PLAYPAL"),
        Some(playpal_index),
        "lump lookup must be case-insensitive"
    );
    let playpal = wads.read_lump(playpal_index).unwrap();
    assert!(!playpal.is_empty());
    assert_eq!(playpal.len() % 768, 0, "PLAYPAL contains 768-byte palettes");

    let colormap = wads.read_lump_by_name("COLORMAP").unwrap();
    assert!(colormap.len() >= 256);
    assert_eq!(colormap.len() % 256, 0);

    assert!(
        wads.get_num_for_name("DOESNOTEXIST").is_err(),
        "unknown lump must error"
    );
}

#[test]
fn loads_and_validates_all_maps_in_iwad() {
    let Some(path) = find_test_wad() else {
        eprintln!("skipping map test: no test IWAD found");
        return;
    };

    let mut wads = WadDirectory::new();
    wads.add_file(&path).expect("failed to load IWAD");

    let map_names: Vec<String> = (0..wads.num_lumps())
        .filter_map(|i| {
            let name = wads.lump_name(i).ok()?;
            if !is_map_label(&name) {
                return None;
            }
            let next_is_things = i + 1 < wads.num_lumps()
                && wads.lump_name(i + 1).ok()? == LumpName::from_str_lossy("THINGS");
            next_is_things.then(|| name.as_str().to_string())
        })
        .collect();
    assert!(!map_names.is_empty(), "no maps found in test IWAD");

    for name in &map_names {
        let map = wads
            .load_map(name)
            .unwrap_or_else(|e| panic!("failed to load map {name}: {e}"));
        map.validate()
            .unwrap_or_else(|e| panic!("map {name} failed validation: {e}"));
        assert!(!map.vertices.is_empty(), "{name}: no vertices");
        assert!(!map.sectors.is_empty(), "{name}: no sectors");
        assert!(!map.line_defs.is_empty(), "{name}: no linedefs");
        assert!(!map.side_defs.is_empty(), "{name}: no sidedefs");
        assert!(!map.segs.is_empty(), "{name}: no segs");
        assert!(!map.sub_sectors.is_empty(), "{name}: no subsectors");
        assert!(!map.nodes.is_empty(), "{name}: no nodes");
        assert!(!map.things.is_empty(), "{name}: no things");
        assert!(!map.blockmap.data.is_empty(), "{name}: empty blockmap");
        assert!(!map.reject.data.is_empty(), "{name}: empty reject");
    }
}

fn is_map_label(name: &LumpName) -> bool {
    let bytes = name.as_bytes();
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(8);
    match len {
        4 => {
            bytes[0] == b'E'
                && (b'1'..=b'4').contains(&bytes[1])
                && bytes[2] == b'M'
                && (b'1'..=b'9').contains(&bytes[3])
        }
        5 => bytes[0..3] == *b"MAP" && bytes[3].is_ascii_digit() && bytes[4].is_ascii_digit(),
        _ => false,
    }
}
