// SPDX-License-Identifier: GPL-2.0-only

//! Integration tests for M5 demo recording/playback and RDOOMSV2 savegames.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use doom_core::fixed::FRACUNIT;
use doom_core::info::S_PISTOL;
use doom_core::map::MapThing;
use doom_core::sounds::MUS_E1M1;
use doom_core::wad::WadDirectory;
use doom_engine::demo::{
    DEMO_HEADER_SIZE, DEMO_VERSION, DEMO_VERSION_109, DEMO_VERSION_110, DEMOMARKER, DemoHeader,
    DemoPlayOptions, DemoRecorder, RecordStatus, decode_demo_ticcmd, demo_lump_or_file,
    detect_demo_game_mode, encode_demo, encode_demo_ticcmd, parse_demo_header,
    parse_demo_header_full, parse_level_episode_map, play_demo, play_demo_with_mode,
    play_demo_with_options, quantize_demo_ticcmd,
};
use doom_engine::game::{GameError, GameMode, GameState, Skill, ThinkerEntry, ThinkerKind, TicCmd};
use doom_engine::ids::{DoorId, LineId, PlatId, SectorId};
use doom_engine::resources::Resources;
use doom_engine::save::{SaveMeta, load_save_meta, save_to_bytes_with_description};
use doom_engine::spec::{LightThinker, Plat, VerticalDoor};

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
    let entries = std::fs::read_dir(wad_dir()).ok()?;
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

fn load_wad() -> Option<WadDirectory> {
    let path = find_test_wad()?;
    let mut wad = WadDirectory::new();
    wad.add_file(&path).ok()?;
    Some(wad)
}

fn test_map(wad: &WadDirectory) -> Option<(String, GameMode)> {
    if wad.check_num_for_name("E1M1").is_some() {
        Some(("E1M1".into(), GameMode::Registered))
    } else if wad.check_num_for_name("MAP01").is_some() {
        Some(("MAP01".into(), GameMode::Commercial))
    } else {
        None
    }
}

fn base_header(episode: u8, map: u8) -> DemoHeader {
    DemoHeader {
        version: DEMO_VERSION_110,
        skill: Skill::Medium,
        episode: u32::from(episode),
        map: u32::from(map),
        deathmatch: 0,
        respawn: false,
        fast: false,
        nomonsters: false,
        consoleplayer: 0,
        playeringame: [true, false, false, false],
    }
}

fn header_for_map(map_name: &str) -> DemoHeader {
    let (episode, map) = parse_level_episode_map(map_name).expect("level episode/map");
    base_header(episode, map)
}

#[test]
fn demo_header_roundtrips_109_and_110() {
    for version in [DEMO_VERSION_109, DEMO_VERSION_110] {
        let header = DemoHeader {
            version,
            skill: Skill::Hard,
            episode: 2,
            map: 7,
            deathmatch: 2,
            respawn: true,
            fast: false,
            nomonsters: true,
            consoleplayer: 2,
            playeringame: [false, false, true, false],
        };
        let bytes = header.to_bytes();
        assert_eq!(bytes.len(), DEMO_HEADER_SIZE);
        assert_eq!(bytes[0], version);
        assert_eq!(DemoHeader::parse(&bytes).unwrap(), header);
        assert_eq!(parse_demo_header_full(&bytes).unwrap(), header);
        let tuple = parse_demo_header(&bytes).unwrap();
        assert_eq!(
            tuple,
            (Skill::Hard, 2, 7, true, true, false, true, DEMO_HEADER_SIZE)
        );
    }
    // deathmatch byte 0/1/2 roundtrip and tuple bool mapping.
    for dm in 0u8..=2 {
        let mut header = base_header(1, 1);
        header.deathmatch = dm;
        let bytes = header.to_bytes();
        let parsed = DemoHeader::parse(&bytes).unwrap();
        assert_eq!(parsed.deathmatch, dm);
        assert_eq!(parse_demo_header(&bytes).unwrap().3, dm != 0);
    }
    // Skill bytes above Nightmare clamp like G_InitNew.
    let mut raw = base_header(1, 1).to_bytes();
    raw[1] = 99;
    assert_eq!(DemoHeader::parse(&raw).unwrap().skill, Skill::Nightmare);
    // Bad version, short header, bad consoleplayer.
    raw[0] = 108;
    assert!(DemoHeader::parse(&raw).is_err());
    assert!(DemoHeader::parse(&[110u8; 12]).is_err());
    let mut bad_console = base_header(1, 1).to_bytes();
    bad_console[8] = 4;
    assert!(DemoHeader::parse(&bad_console).is_err());
    assert!(DemoHeader::parse(&[109, 0, 1, 1, 0, 0, 0, 0, 4, 1, 0, 0, 0]).is_err());

    assert_eq!(parse_level_episode_map("E1M5"), Some((1, 5)));
    assert_eq!(parse_level_episode_map("e3m9"), Some((3, 9)));
    assert_eq!(parse_level_episode_map("MAP07"), Some((1, 7)));
    assert_eq!(parse_level_episode_map("map32"), Some((1, 32)));
    assert_eq!(parse_level_episode_map("MAP00"), None);
    assert_eq!(parse_level_episode_map("notamap"), None);
}

#[test]
fn demo_ticcmd_quantization_and_encode_demo_do_not_overflow() {
    let cases: [(i16, u8, i16); 7] = [
        (0, 0, 0),
        (127, 0, 0),
        (128, 1, 256),
        (640, 3, 768),
        (-200, 0xff, -256),
        (i16::MAX, 128, i16::MIN),
        (i16::MIN, 128, i16::MIN),
    ];
    for (angle, byte, expected_back) in cases {
        let cmd = TicCmd {
            forward_move: -128,
            side_move: 127,
            angle_turn: angle,
            consistancy: 0x1234,
            chat_char: 0xab,
            buttons: 0xe5,
        };
        let encoded = encode_demo_ticcmd(&cmd);
        assert_eq!(encoded, [0x80, 0x7f, byte, 0xe5], "angle {angle}");
        let decoded = decode_demo_ticcmd(encoded);
        assert_eq!(decoded.forward_move, -128);
        assert_eq!(decoded.side_move, 127);
        assert_eq!(decoded.angle_turn, expected_back);
        assert_eq!(decoded.buttons, 0xe5);
        assert_eq!(decoded.consistancy, 0);
        assert_eq!(decoded.chat_char, 0);
        let quantized = quantize_demo_ticcmd(&cmd);
        assert_eq!(quantized.forward_move, decoded.forward_move);
        assert_eq!(quantized.side_move, decoded.side_move);
        assert_eq!(quantized.angle_turn, decoded.angle_turn);
        assert_eq!(quantized.buttons, decoded.buttons);
        // C G_WriteDemoTiccmd read-back preserves non-stream fields.
        assert_eq!(quantized.consistancy, 0x1234);
        assert_eq!(quantized.chat_char, 0xab);
    }

    // encode_demo must not panic on extreme i16 angle values and writes v110.
    let tics = vec![
        TicCmd {
            forward_move: 0x32,
            side_move: -0x32,
            angle_turn: i16::MAX,
            consistancy: 0,
            chat_char: 0,
            buttons: 1,
        },
        TicCmd {
            forward_move: -10,
            side_move: 15,
            angle_turn: i16::MIN,
            consistancy: 0,
            chat_char: 0,
            buttons: 2,
        },
    ];
    let bytes = encode_demo(Skill::Hard, 1, 1, &tics);
    assert_eq!(bytes[0], DEMO_VERSION);
    assert_eq!(bytes[0], DEMO_VERSION_110);
    let header = DemoHeader::parse(&bytes).unwrap();
    assert_eq!(header.skill, Skill::Hard);
    assert_eq!((header.episode, header.map), (1, 1));
    assert_eq!(bytes.len(), DEMO_HEADER_SIZE + tics.len() * 4 + 1);
    assert_eq!(bytes[bytes.len() - 1], DEMOMARKER);
    assert_eq!(bytes[DEMO_HEADER_SIZE + 2], 128);
    assert_eq!(bytes[DEMO_HEADER_SIZE + 4 + 2], 128);
}

#[test]
fn demo_recorder_enforces_c_maxdemo_boundary_and_stop_flag() {
    let header = base_header(1, 1);
    // max = 64 => max-16 = 48. Start offsets are 13,17,...; the first
    // offset > 48 is 49, so exactly 9 commands are recorded.
    let mut recorder = DemoRecorder::from_header(header.clone(), 64).expect("recorder");
    let mut recorded = 0usize;
    for i in 0..20 {
        let mut cmd = TicCmd {
            forward_move: (i as i8).wrapping_mul(3),
            side_move: -(i as i8),
            angle_turn: (i as i16).wrapping_mul(401).wrapping_sub(2000),
            consistancy: i as i16,
            chat_char: 0,
            buttons: (i as u8) & 3,
        };
        let original = cmd;
        let (executed, status) = recorder.record_cmd(&mut cmd);
        assert_eq!(executed, quantize_demo_ticcmd(&original));
        assert_eq!(cmd, executed, "record_cmd must quantize cmd in place");
        if status == RecordStatus::Recorded {
            recorded += 1;
        } else {
            assert_eq!(status, RecordStatus::Stopped);
            break;
        }
    }
    assert_eq!(recorded, 9, "C demoend - 16 boundary recorded count");
    assert_eq!(recorder.bytes_written(), DEMO_HEADER_SIZE + 9 * 4);
    // Subsequent calls stay stopped and do not append bytes.
    let mut cmd = TicCmd::default();
    let (_, status) = recorder.record_cmd(&mut cmd);
    assert_eq!(status, RecordStatus::Stopped);
    assert_eq!(recorder.bytes_written(), DEMO_HEADER_SIZE + 9 * 4);
    let bytes = recorder.finish();
    assert_eq!(bytes.len(), DEMO_HEADER_SIZE + 9 * 4 + 1);
    assert!(bytes.len() <= 64);
    assert_eq!(*bytes.last().unwrap(), DEMOMARKER);
    assert_eq!(DemoHeader::parse(&bytes).unwrap(), header);
    let mut offset = DEMO_HEADER_SIZE;
    while bytes[offset] != DEMOMARKER {
        assert_eq!(
            bytes[offset],
            (recorded_count_index(offset) as u8).wrapping_mul(3)
        );
        offset += 4;
    }
    assert_eq!(offset, bytes.len() - 1);

    // Remaining exactly 16 bytes is still allowed by C (`demo_p >
    // demoend - 16` is false): max=45 => max-16=29; offsets 13..29 (=5
    // commands) record, then offset 33 stops.
    let mut recorder = DemoRecorder::from_header(header.clone(), 45).unwrap();
    let mut recorded = 0;
    for _ in 0..10 {
        let mut cmd = TicCmd::default();
        if recorder.record_cmd(&mut cmd).1 == RecordStatus::Recorded {
            recorded += 1;
        } else {
            break;
        }
    }
    assert_eq!(recorded, 5);
    let bytes = recorder.finish();
    assert_eq!(bytes.len(), DEMO_HEADER_SIZE + 5 * 4 + 1);

    // Explicit stop request stops before writing the next command.
    let mut recorder = DemoRecorder::from_header(header, 1024).unwrap();
    let mut cmd = TicCmd::default();
    assert_eq!(recorder.record_cmd(&mut cmd).1, RecordStatus::Recorded);
    assert_eq!(recorder.record_cmd(&mut cmd).1, RecordStatus::Recorded);
    recorder.request_stop();
    assert!(recorder.is_stopped());
    let mut cmd = TicCmd {
        forward_move: 99,
        ..TicCmd::default()
    };
    let (executed, status) = recorder.record_cmd(&mut cmd);
    assert_eq!(status, RecordStatus::Stopped);
    assert_eq!(executed.forward_move, 99);
    assert_eq!(recorder.bytes_written(), DEMO_HEADER_SIZE + 8);
    let bytes = recorder.finish();
    assert_eq!(bytes.len(), DEMO_HEADER_SIZE + 8 + 1);
    assert_eq!(*bytes.last().unwrap(), DEMOMARKER);

    // Construction errors.
    let mut bad = base_header(1, 1);
    bad.version = 108;
    assert!(DemoRecorder::from_header(bad, 1024).is_err());
    let mut bad = base_header(1, 1);
    bad.consoleplayer = 4;
    assert!(DemoRecorder::from_header(bad, 1024).is_err());
    assert!(DemoRecorder::from_header(base_header(1, 1), DEMO_HEADER_SIZE).is_err());
}

fn recorded_count_index(offset: usize) -> usize {
    (offset - DEMO_HEADER_SIZE) / 4
}

#[test]
fn demo_lump_or_file_resolution() {
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let base = format!("RDOOM_TEST_DEMO_{}_{}", std::process::id(), n);
    let path = PathBuf::from(format!("{base}.lmp"));
    std::fs::write(&path, b"CWD-DEMO-BYTES").unwrap();
    let cleanup = Cleanup(path.clone());
    let empty = WadDirectory::new();
    // Bare name resolves <name>.lmp in cwd.
    assert_eq!(demo_lump_or_file(&empty, &base).unwrap(), b"CWD-DEMO-BYTES");
    // Explicit .lmp path reads that path.
    assert_eq!(
        demo_lump_or_file(&empty, path.to_str().unwrap()).unwrap(),
        b"CWD-DEMO-BYTES"
    );
    // Missing WAD lump reports an error.
    assert!(demo_lump_or_file(&empty, "NO_SUCH_LUMP").is_err());
    // Missing explicit file reports an error.
    assert!(demo_lump_or_file(&empty, "MISSING_DEMO.lmp").is_err());
    drop(cleanup);
}

#[test]
fn demo_playback_and_recording_roundtrip_with_wad() {
    let Some(wad) = load_wad() else { return };
    let Some((map_name, mode)) = test_map(&wad) else {
        return;
    };
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, mode, Skill::Hard);
    state.respawn_parm = true;
    state.fast_parm = true;
    state.nomonsters = true;
    state.respawn_monsters = true;
    state.deathmatch = 0;
    state.load_level(&wad, &map_name).unwrap();
    let mut recorder = DemoRecorder::new(&state).expect("begin recording");

    // Scripted commands exercise forward/side quantization, angle rounding
    // including i16 extremes, and attack/use buttons.
    let mut recorded_hashes = Vec::new();
    for t in 0..32i32 {
        let angle_turn = match t {
            0 => i16::MAX,
            1 => i16::MIN,
            _ => ((t * 239) % 4000 - 2000) as i16,
        };
        let mut cmd = TicCmd {
            forward_move: match t % 4 {
                0 => 20,
                1 => -10,
                _ => 0,
            },
            side_move: if t % 7 == 0 { 12 } else { 0 },
            angle_turn,
            consistancy: (t * 13) as i16,
            chat_char: 0,
            buttons: if t % 9 == 2 { 1 } else { 0 },
        };
        let original = cmd;
        let (executed, status) = recorder.record_cmd(&mut cmd);
        assert_eq!(status, RecordStatus::Recorded);
        assert_eq!(executed, quantize_demo_ticcmd(&original));
        state.players[0].cmd = executed;
        state.tick();
        recorded_hashes.push(state.trace_hash());
    }
    let bytes = recorder.finish();
    assert_eq!(bytes[0], DEMO_VERSION_110);
    assert_eq!(bytes.len(), DEMO_HEADER_SIZE + 32 * 4 + 1);
    assert_eq!(*bytes.last().unwrap(), DEMOMARKER);

    let result = play_demo_with_mode(&wad, Resources::load(&wad).unwrap(), &bytes, mode, None)
        .expect("play recorded demo");
    assert_eq!(result.tics, 32);
    assert_eq!(result.hashes, recorded_hashes);
    assert_eq!(result.final_hash, *recorded_hashes.last().unwrap());
    assert_eq!(result.state.skill, Skill::Hard);
    assert_eq!(result.state.game_mode, mode);
    assert!(result.state.respawn_parm);
    assert!(result.state.fast_parm);
    assert!(result.state.nomonsters);
    assert!(result.state.respawn_monsters);
    assert_eq!(result.state.deathmatch, 0);
    assert_eq!(result.state.console_player, 0);
    assert_eq!(result.state.player_in_game, [true, false, false, false]);

    // play_demo auto-detects the same mode/map and produces identical traces.
    let auto = play_demo(&wad, Resources::load(&wad).unwrap(), &bytes, None).unwrap();
    assert_eq!(auto.tics, result.tics);
    assert_eq!(auto.hashes, result.hashes);
    assert_eq!(auto.final_hash, result.final_hash);

    // Standard golden compatibility: DEMO1 if this IWAD has it.
    if wad.check_num_for_name("DEMO1").is_some() && wad.check_num_for_name("E1M1").is_some() {
        let lump = demo_lump_or_file(&wad, "DEMO1").expect("DEMO1");
        assert_eq!(lump, wad.read_lump_by_name("DEMO1").unwrap());
        let demo = play_demo(&wad, Resources::load(&wad).unwrap(), &lump, None).unwrap();
        assert!(demo.tics > 100);
    }

    // Mode detection follows C IdentifyVersion filename rules when the
    // source name is known (e.g. doom.wad stays registered even with E4
    // maps), and otherwise falls back to map labels.
    let detected = detect_demo_game_mode(&wad);
    let source_name = wad
        .sources()
        .find_map(|(label, header)| {
            header?;
            Path::new(label)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_ascii_lowercase)
        })
        .unwrap_or_default();
    match source_name.as_str() {
        "doom2f.wad" | "doom2.wad" | "plutonia.wad" | "tnt.wad" => {
            assert_eq!(detected, GameMode::Commercial);
        }
        "doomu.wad" => assert_eq!(detected, GameMode::Retail),
        "doom.wad" => assert_eq!(detected, GameMode::Registered),
        "doom1.wad" => assert_eq!(detected, GameMode::Shareware),
        _ => {
            if wad.check_num_for_name("MAP01").is_some() {
                assert_eq!(detected, GameMode::Commercial);
            } else if wad.check_num_for_name("E4M1").is_some() {
                assert_eq!(detected, GameMode::Retail);
            } else if wad.check_num_for_name("E2M1").is_some() {
                assert_eq!(detected, GameMode::Registered);
            } else {
                assert_eq!(detected, GameMode::Shareware);
            }
        }
    }
}

#[test]
fn demo_marker_truncation_and_netdemo_errors() {
    let Some(wad) = load_wad() else { return };
    let Some((map_name, mode)) = test_map(&wad) else {
        return;
    };
    let header = header_for_map(&map_name);
    let header_bytes = header.to_bytes().to_vec();

    // Marker ends playback immediately; trailing bytes after marker ignored.
    let mut demo = header_bytes.clone();
    demo.push(DEMOMARKER);
    demo.extend_from_slice(&[1, 2, 3, 4, 5]);
    let result = play_demo_with_mode(&wad, Resources::load(&wad).unwrap(), &demo, mode, None)
        .expect("marker-only demo");
    assert_eq!(result.tics, 0);
    assert_eq!(result.hashes, Vec::<u64>::new());

    // Clean EOF on a tic boundary ends playback.
    let mut eof_demo = header_bytes.clone();
    eof_demo.extend_from_slice(&encode_demo_ticcmd(&TicCmd::default()));
    let result = play_demo_with_mode(&wad, Resources::load(&wad).unwrap(), &eof_demo, mode, None)
        .expect("EOF-terminated demo");
    assert_eq!(result.tics, 1);

    // Truncation mid-ticcmd (1-3 bytes) is an error.
    for tail_len in 1..4 {
        let mut truncated = header_bytes.clone();
        truncated.extend_from_slice(&vec![0u8; tail_len]);
        match play_demo_with_mode(&wad, Resources::load(&wad).unwrap(), &truncated, mode, None) {
            Ok(_) => panic!("truncated demo ({tail_len} tail bytes) unexpectedly played"),
            Err(GameError::Invalid(msg)) => assert!(msg.contains("truncated"), "{msg}"),
            Err(other) => panic!("unexpected error {other}"),
        }
    }

    // Truncated C command stream after one full ticcmd also errors.
    let mut truncated = header_bytes.clone();
    truncated.extend_from_slice(&encode_demo_ticcmd(&TicCmd::default()));
    truncated.push(0x7f);
    assert!(matches!(
        play_demo_with_mode(&wad, Resources::load(&wad).unwrap(), &truncated, mode, None),
        Err(GameError::Invalid(_))
    ));

    // playeringame[1] / netdemo rejected with a clear M6 message.
    let mut netdemo = header.clone();
    netdemo.playeringame[1] = true;
    match play_demo_with_mode(
        &wad,
        Resources::load(&wad).unwrap(),
        &netdemo.to_bytes(),
        mode,
        None,
    ) {
        Ok(_) => panic!("netdemo unexpectedly played"),
        Err(GameError::Invalid(msg)) => {
            assert!(msg.contains("M6"), "netdemo error should mention M6: {msg}");
        }
        Err(other) => panic!("unexpected error {other}"),
    }

    // No active player / inactive consoleplayer errors.
    let mut no_players = header.clone();
    no_players.playeringame = [false; 4];
    assert!(
        play_demo_with_mode(
            &wad,
            Resources::load(&wad).unwrap(),
            &no_players.to_bytes(),
            mode,
            None
        )
        .is_err()
    );
    let mut bad_console = header.clone();
    bad_console.consoleplayer = 1;
    assert!(
        play_demo_with_mode(
            &wad,
            Resources::load(&wad).unwrap(),
            &bad_console.to_bytes(),
            mode,
            None
        )
        .is_err()
    );

    // C-compatible option is available and default keeps level_completed
    // stop behavior; a marker-only demo behaves identically either way.
    let result = play_demo_with_options(
        &wad,
        Resources::load(&wad).unwrap(),
        &demo,
        Some(mode),
        None,
        DemoPlayOptions::c_compat(),
    )
    .unwrap();
    assert_eq!(result.tics, 0);
}

fn save_dirty_state(wad: &WadDirectory, map_name: &str, mode: GameMode) -> GameState {
    let resources = Resources::load(wad).unwrap();
    let mut state = GameState::new(resources, mode, Skill::Medium);
    state.load_level(wad, map_name).unwrap();
    state.players[0].cmd.forward_move = 30;
    for _ in 0..12 {
        state.tick();
    }
    state.players[0].cmd.forward_move = 0;
    state.players[0].cmd.buttons = 1;
    for _ in 0..4 {
        state.tick();
    }
    state.players[0].cmd.buttons = 0;

    // Activate a manual door line if present (E1M1/MAP01 have one).
    if let Some((idx, _)) = state
        .level
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .enumerate()
        .find(|(_, line)| line.special == 1 && line.back_sector.is_some())
        && let Some(player) = state.players[0].mo
    {
        let _ = state.use_special_line(player, LineId(idx), 0);
        for _ in 0..3 {
            state.tick();
        }
    }
    state
}

#[test]
fn save_v2_roundtrip_preserves_new_fields_and_continuation() {
    let Some(wad) = load_wad() else { return };
    let Some((map_name, mode)) = test_map(&wad) else {
        return;
    };
    let mut state = save_dirty_state(&wad, &map_name, mode);
    let sector_count = state.level.as_ref().unwrap().sectors.len();
    let line_count = state.level.as_ref().unwrap().lines.len();
    let flat_count = state.resources.flats.len();
    let last_sector = SectorId(sector_count - 1);
    let last_sector_floor = state.level.as_ref().unwrap().sectors[last_sector.index()].floor_height;

    // Line flags/tag/special_data/valid_count.
    {
        let line = &mut state.level.as_mut().unwrap().lines[line_count - 1];
        line.flags |= 128;
        line.tag = 77;
        line.special_data = Some(123);
        line.valid_count = 7777;
    }
    // Player/deathmatch starts.
    if let Some(start) = state.player_starts[0].as_mut() {
        start.x = start.x.wrapping_add(3);
        start.y = start.y.wrapping_add(4);
    }
    state.player_starts[2] = Some(MapThing {
        x: 11,
        y: 22,
        angle: 90,
        thing_type: 3,
        options: 0,
    });
    if state.deathmatch_starts.is_empty() {
        state.deathmatch_starts.push(MapThing {
            x: 33,
            y: 44,
            angle: 180,
            thing_type: 11,
            options: 0,
        });
    } else {
        state.deathmatch_starts[0].x = state.deathmatch_starts[0].x.wrapping_add(5);
    }
    // Valid-count collision guard fields.
    state.valid_count = 7777;
    state.level.as_mut().unwrap().sectors[last_sector.index()].valid_count = 7777;
    state.mobjs[0].valid_count = 7777;

    // Ensure door/plat/light exist with non-default fields so save
    // serialization is exercised even on maps without active alterable
    // specials.
    if state.doors.is_empty() {
        let idx = state.doors.len();
        let ceiling = state.level.as_ref().unwrap().sectors[last_sector.index()].ceiling_height;
        state.doors.push(VerticalDoor {
            sector: last_sector,
            kind: 0,
            top_height: ceiling,
            speed: 2 * FRACUNIT,
            direction: 0,
            top_wait: 100,
            top_countdown: 5,
            removed: false,
        });
        state.thinkers.push(ThinkerEntry {
            kind: ThinkerKind::Door(DoorId(idx)),
        });
    }
    {
        let d = &mut state.doors[0];
        d.kind = (d.kind + 1) % 8;
        if d.direction == 0 {
            d.direction = 1;
        }
        d.top_height = d.top_height.wrapping_add(4096);
        d.top_wait = d.top_wait.wrapping_add(11);
        d.top_countdown = d.top_countdown.wrapping_add(7);
        d.speed = d.speed.wrapping_add(1);
    }
    let plat_index = if let Some(first) = state.plats.first_mut() {
        first.count = first.count.wrapping_add(9);
        first.wait = first.wait.wrapping_add(2);
        first.tag = 42;
        0
    } else {
        let idx = state.plats.len();
        state.plats.push(Plat {
            sector: last_sector,
            kind: 1,
            speed: FRACUNIT,
            low: last_sector_floor,
            high: last_sector_floor + 64 * FRACUNIT,
            wait: 3,
            count: 5,
            status: 2,
            crush: false,
            tag: 42,
            removed: false,
        });
        state.plat_old_status.push(2);
        state.thinkers.push(ThinkerEntry {
            kind: ThinkerKind::Plat(PlatId(idx)),
        });
        idx
    };
    if state.plat_old_status.len() <= plat_index {
        state.plat_old_status.resize(state.plats.len(), 0);
    }
    let plat_status = state.plats[plat_index].status;
    state.plat_old_status[plat_index] = plat_status;

    if let Some(first) = state.lights.first_mut() {
        first.count = first.count.wrapping_add(3);
        first.max_light = first.max_light.wrapping_add(1);
        first.darktime = 17;
        first.brighttime = 23;
    } else {
        let idx = state.lights.len();
        state.lights.push(LightThinker {
            sector: SectorId(0),
            kind: 1,
            count: 3,
            max_light: 200,
            min_light: 50,
            maxtime: 64,
            mintime: 7,
            darktime: 17,
            brighttime: 23,
            direction: 1,
            removed: false,
        });
        state.thinkers.push(ThinkerEntry {
            kind: ThinkerKind::Light(doom_engine::ids::LightId(idx)),
        });
    }
    // Also exercise floor/ceiling if present; if empty leave as-is (V2 still
    // serializes the empty lists).
    if !state.floors.is_empty() {
        let f = &mut state.floors[0];
        f.dest_height = f.dest_height.wrapping_add(16);
        f.newspecial = 9;
        f.direction = if f.direction >= 0 { 1 } else { -1 };
        f.texture = f.texture.min(flat_count - 1);
    }
    // Psprite state/tics/offsets.
    state.players[0].psprites[0] = doom_engine::game::PSprite {
        state: Some(S_PISTOL),
        tics: 9,
        sx: 3 * FRACUNIT,
        sy: 4 * FRACUNIT,
    };
    state.players[0].psprites[1] = doom_engine::game::PSprite {
        state: None,
        tics: 11,
        sx: -5 * FRACUNIT,
        sy: 6 * FRACUNIT,
    };
    // SoundSystem public state.
    state.sound.set_num_channels(4);
    state.sound.set_sfx_volume(5).unwrap();
    state.sound.set_music_volume(6).unwrap();
    state.sound.map_number = 9;
    state.sound.gametic = 4321;
    state.gametic = 4321;
    state.sound.change_music(MUS_E1M1, true);
    state.sound.pause_music();
    assert!(state.sound.mus_paused);

    let bytes = save_to_bytes_with_description(&state, "Slot 7: test").unwrap();
    assert_eq!(
        bytes,
        state
            .save_to_bytes_with_description("Slot 7: test")
            .unwrap()
    );
    let meta: SaveMeta = load_save_meta(&bytes).unwrap();
    assert_eq!(meta.description, "Slot 7: test");
    assert_eq!(meta.skill, state.skill);
    assert_eq!(meta.time, state.leveltime);
    let (want_ep, want_map) = parse_level_episode_map(&map_name).unwrap();
    assert_eq!(
        (meta.episode, meta.map),
        (u32::from(want_ep), u32::from(want_map))
    );

    let mut loaded = GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes).unwrap();
    assert_eq!(state.trace_hash(), loaded.trace_hash());
    // Canonical save->load->save byte equality (with and without description).
    assert_eq!(
        bytes,
        loaded
            .save_to_bytes_with_description("Slot 7: test")
            .unwrap()
    );
    let empty_a = state.save_to_bytes().unwrap();
    let loaded_empty =
        GameState::load_save(&wad, Resources::load(&wad).unwrap(), &empty_a).unwrap();
    assert_eq!(empty_a, loaded_empty.save_to_bytes().unwrap());

    // Direct field checks for all newly serialized state.
    let src_line = &state.level.as_ref().unwrap().lines[line_count - 1];
    let dst_line = &loaded.level.as_ref().unwrap().lines[line_count - 1];
    assert_eq!(dst_line.flags, src_line.flags);
    assert_eq!(dst_line.tag, src_line.tag);
    assert_eq!(dst_line.special_data, src_line.special_data);
    assert_eq!(dst_line.valid_count, src_line.valid_count);
    assert_eq!(loaded.player_starts, state.player_starts);
    assert_eq!(loaded.deathmatch_starts, state.deathmatch_starts);
    assert_eq!(loaded.valid_count, 7777);
    assert_eq!(
        loaded.level.as_ref().unwrap().sectors[last_sector.index()].valid_count,
        7777
    );
    assert_eq!(loaded.mobjs[0].valid_count, 7777);
    assert_eq!(loaded.gametic, 4321);
    assert_eq!(loaded.sound.map_number, 9);
    assert_eq!(loaded.sound.gametic, 4321);
    assert_eq!(loaded.sound.sfx_volume, 5);
    assert_eq!(loaded.sound.music_volume, 6);
    assert_eq!(loaded.sound.num_channels, 4);
    assert_eq!(loaded.sound.mus_playing, Some(MUS_E1M1));
    assert!(loaded.sound.mus_paused);
    assert_eq!(loaded.doors.len(), state.doors.len());
    for (a, b) in state.doors.iter().zip(&loaded.doors) {
        assert_eq!(a.sector, b.sector);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.top_height, b.top_height);
        assert_eq!(a.speed, b.speed);
        assert_eq!(a.direction, b.direction);
        assert_eq!(a.top_wait, b.top_wait);
        assert_eq!(a.top_countdown, b.top_countdown);
        assert_eq!(a.removed, b.removed);
    }
    assert_eq!(loaded.plats.len(), state.plats.len());
    for (a, b) in state.plats.iter().zip(&loaded.plats) {
        assert_eq!(a.sector, b.sector);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.speed, b.speed);
        assert_eq!(a.low, b.low);
        assert_eq!(a.high, b.high);
        assert_eq!(a.wait, b.wait);
        assert_eq!(a.count, b.count);
        assert_eq!(a.status, b.status);
        assert_eq!(a.crush, b.crush);
        assert_eq!(a.tag, b.tag);
        assert_eq!(a.removed, b.removed);
    }
    assert_eq!(loaded.plat_old_status, state.plat_old_status);
    assert_eq!(loaded.lights.len(), state.lights.len());
    for (a, b) in state.lights.iter().zip(&loaded.lights) {
        assert_eq!(a.sector, b.sector);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.count, b.count);
        assert_eq!(a.max_light, b.max_light);
        assert_eq!(a.min_light, b.min_light);
        assert_eq!(a.maxtime, b.maxtime);
        assert_eq!(a.mintime, b.mintime);
        assert_eq!(a.darktime, b.darktime);
        assert_eq!(a.brighttime, b.brighttime);
        assert_eq!(a.direction, b.direction);
        assert_eq!(a.removed, b.removed);
    }
    for i in 0..2 {
        let a = state.players[0].psprites[i];
        let b = loaded.players[0].psprites[i];
        assert_eq!(a.state, b.state);
        assert_eq!(a.tics, b.tics);
        assert_eq!(a.sx, b.sx);
        assert_eq!(a.sy, b.sy);
    }
    if let Some(f) = state.floors.first() {
        let g = &loaded.floors[0];
        assert_eq!(f.sector, g.sector);
        assert_eq!(f.kind, g.kind);
        assert_eq!(f.crush, g.crush);
        assert_eq!(f.direction, g.direction);
        assert_eq!(f.newspecial, g.newspecial);
        assert_eq!(f.texture, g.texture);
        assert_eq!(f.dest_height, g.dest_height);
        assert_eq!(f.speed, g.speed);
        assert_eq!(f.removed, g.removed);
    }

    // Continued simulation equality after load.
    for t in 0..30 {
        let cmd = TicCmd {
            forward_move: if t < 10 { 15 } else { 0 },
            side_move: 0,
            angle_turn: 128,
            consistancy: 0,
            chat_char: 0,
            buttons: if t % 8 == 0 { 1 } else { 0 },
        };
        state.players[0].cmd = cmd;
        loaded.players[0].cmd = cmd;
        state.tick();
        loaded.tick();
        assert_eq!(
            state.trace_hash(),
            loaded.trace_hash(),
            "post-load simulation diverged at tic {t}"
        );
    }
    // Canonical bytes still equal after continued simulation? Comment only:
    // source and loaded should stay byte-identical as well.
    let src_after = state.save_to_bytes_with_description("after").unwrap();
    let dst_after = loaded.save_to_bytes_with_description("after").unwrap();
    assert_eq!(src_after, dst_after, "saves diverged after continued ticks");
}

#[test]
fn save_v2_corrupt_meta_and_payload_are_rejected() {
    let Some(wad) = load_wad() else { return };
    let Some((map_name, mode)) = test_map(&wad) else {
        return;
    };
    let state = save_dirty_state(&wad, &map_name, mode);
    let bytes = state.save_to_bytes_with_description("bad test").unwrap();
    assert!(
        state
            .save_to_bytes_with_description(&"x".repeat(1025))
            .is_err()
    );

    let meta = load_save_meta(&bytes).unwrap();
    assert_eq!(meta.description, "bad test");
    let mut flipped = bytes.clone();
    flipped[12] ^= 0x40;
    assert!(load_save_meta(&flipped).is_err());
    match GameState::load_save(&wad, Resources::load(&wad).unwrap(), &flipped) {
        Ok(_) => panic!("checksum-corrupted save loaded"),
        Err(GameError::Invalid(_)) => {}
        Err(other) => panic!("unexpected error {other}"),
    }
    for len in [0usize, 4, 8, 11, bytes.len() - 1, bytes.len() - 4] {
        assert!(load_save_meta(&bytes[..len]).is_err());
        assert!(GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes[..len]).is_err());
    }
    assert!(load_save_meta(b"RDOOMSV1notreally").is_err());
    assert!(load_save_meta(&[0u8; 20]).is_err());

    // Trailing payload byte with valid recomputed checksum is rejected as
    // trailing (checksum helper in the test recomputes using the same CRC).
    let mut extended = bytes[..bytes.len() - 4].to_vec();
    extended.push(0xaa);
    let checksum = crc32_for_test(&extended);
    extended.extend_from_slice(&checksum.to_le_bytes());
    match GameState::load_save(&wad, Resources::load(&wad).unwrap(), &extended) {
        Ok(_) => panic!("trailing-byte save loaded"),
        Err(GameError::Invalid(_)) => {}
        Err(other) => panic!("unexpected error {other}"),
    }
}

fn crc32_for_test(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
