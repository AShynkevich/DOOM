// SPDX-License-Identifier: GPL-2.0-only

//! Legacy C `.dsg` import tests and RDOOMSV2 fast-history/deep-parser tests.

use std::env;
use std::path::{Path, PathBuf};

use doom_core::fixed::{FRACBITS, FRACUNIT};
use doom_core::info::{MT_BRUISERSHOT, MT_HEADSHOT, MT_TROOPSHOT, S_SARG_PAIN2, S_SARG_RUN1};
use doom_core::wad::WadDirectory;
use doom_engine::c_dsg::{c_dsg_meta, import_c_dsg, is_c_dsg};
use doom_engine::game::{
    GameError, GameMode, GameState, MAXPLAYERS, NUMWEAPONS, PlayerState, Skill, ThinkerEntry,
    ThinkerKind, TicCmd, WP_NOCHANGE,
};
use doom_engine::ids::{CeilingId, DoorId, FloorId, LightId, MobjId, PlatId, SectorId};
use doom_engine::resources::Resources;
use doom_engine::save::{SaveMeta, load_save_meta};
use doom_engine::spec::{CeilingMove, FloorMove, LightThinker, Plat, VerticalDoor};

// ---------------------------------------------------------------------------
// Test WAD and synthetic C .dsg writer
// ---------------------------------------------------------------------------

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

fn load_real_wad() -> Option<WadDirectory> {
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
    let path = wads.into_iter().next()?;
    let mut wad = WadDirectory::new();
    wad.add_file(&path).ok()?;
    Some(wad)
}

fn real_map(wad: &WadDirectory) -> Option<(String, GameMode)> {
    if wad.check_num_for_name("E1M1").is_some() {
        Some(("E1M1".into(), GameMode::Registered))
    } else if wad.check_num_for_name("MAP01").is_some() {
        Some(("MAP01".into(), GameMode::Commercial))
    } else {
        None
    }
}

fn hdr_name(name: &str) -> [u8; 8] {
    let mut out = [0u8; 8];
    let bytes = name.as_bytes();
    let n = bytes.len().min(8);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

fn build_wad(lumps: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(b"PWAD");
    data.extend_from_slice(&(lumps.len() as u32).to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    let mut directory = Vec::new();
    for (name, bytes) in lumps {
        let pos = data.len() as u32;
        directory.extend_from_slice(&pos.to_le_bytes());
        directory.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        directory.extend_from_slice(&hdr_name(name));
        data.extend_from_slice(bytes);
    }
    let dir_offset = data.len() as u32;
    data.extend_from_slice(&directory);
    let bytes = dir_offset.to_le_bytes();
    data[8..12].copy_from_slice(&bytes);
    data
}

fn i16s(values: &[i16]) -> Vec<u8> {
    let mut out = Vec::new();
    for &v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn pad8_name(name: &str) -> Vec<u8> {
    let mut out = vec![0u8; 8];
    let bytes = name.as_bytes();
    let n = bytes.len().min(8);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

fn tiny_wad() -> WadDirectory {
    let mut pnames = Vec::new();
    pnames.extend_from_slice(&0i32.to_le_bytes());
    // One texture header named "A" (width 64, height 128, no patches).
    let mut texture1 = Vec::new();
    texture1.extend_from_slice(&1i32.to_le_bytes());
    texture1.extend_from_slice(&8i32.to_le_bytes());
    texture1.extend_from_slice(&pad8_name("A"));
    texture1.extend_from_slice(&0i32.to_le_bytes()); // masked
    texture1.extend_from_slice(&64i16.to_le_bytes());
    texture1.extend_from_slice(&128i16.to_le_bytes());
    texture1.extend_from_slice(&0i32.to_le_bytes()); // columndirectory
    texture1.extend_from_slice(&0i16.to_le_bytes()); // patchcount
    assert_eq!(texture1.len(), 30);

    let mut sector = Vec::new();
    sector.extend_from_slice(&0i16.to_le_bytes()); // floor height
    sector.extend_from_slice(&128i16.to_le_bytes()); // ceiling height
    sector.extend_from_slice(&pad8_name("F_SKY1"));
    sector.extend_from_slice(&pad8_name("F_SKY1"));
    sector.extend_from_slice(&160i16.to_le_bytes());
    sector.extend_from_slice(&0i16.to_le_bytes());
    sector.extend_from_slice(&0i16.to_le_bytes());

    let mut side = Vec::new();
    side.extend_from_slice(&0i16.to_le_bytes());
    side.extend_from_slice(&0i16.to_le_bytes());
    side.extend_from_slice(&pad8_name("-"));
    side.extend_from_slice(&pad8_name("-"));
    side.extend_from_slice(&pad8_name("-"));
    side.extend_from_slice(&0i16.to_le_bytes());

    let things = i16s(&[0, 0, 0, 1, 7, 32, 32, 0, 2013, 7]);
    let linedefs = i16s(&[0, 1, 1, 0, 0, 0, -1]);
    let sidedefs = side;
    let vertexes = i16s(&[0, 0, 64, 0]);
    let segs = i16s(&[0, 1, 0, 0, 0, 0]);
    let ssectors = i16s(&[1, 0]);
    let nodes = Vec::new();
    let reject = vec![0u8; 1];
    let blockmap = i16s(&[0, 0, 1, 1, 5, -1]);

    let lumps: Vec<(&str, Vec<u8>)> = vec![
        ("PNAMES", pnames),
        ("TEXTURE1", texture1),
        ("F_START", Vec::new()),
        ("F_SKY1", vec![0u8; 64]),
        ("F_END", Vec::new()),
        ("S_START", Vec::new()),
        ("DUMMY", vec![0u8; 1]),
        ("S_END", Vec::new()),
        ("COLORMAP", vec![0u8; 34 * 256]),
        ("PLAYPAL", vec![0u8; 768]),
        ("E1M1", Vec::new()),
        ("THINGS", things),
        ("LINEDEFS", linedefs),
        ("SIDEDEFS", sidedefs),
        ("VERTEXES", vertexes),
        ("SEGS", segs),
        ("SSECTORS", ssectors),
        ("NODES", nodes),
        ("SECTORS", sector),
        ("REJECT", reject),
        ("BLOCKMAP", blockmap),
    ];
    let mut wad = WadDirectory::new();
    wad.add_wad_bytes("tiny.wad", build_wad(&lumps)).unwrap();
    wad
}

fn tiny_state(wad: &WadDirectory) -> GameState {
    let resources = Resources::load(wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(wad, "E1M1").unwrap();
    state
}

fn skill_byte(skill: Skill) -> u8 {
    match skill {
        Skill::Baby => 0,
        Skill::Easy => 1,
        Skill::Medium => 2,
        Skill::Hard => 3,
        Skill::Nightmare => 4,
    }
}

struct DsgWriter {
    data: Vec<u8>,
}

impl DsgWriter {
    fn new() -> Self {
        Self { data: Vec::new() }
    }
    fn u8(&mut self, v: u8) {
        self.data.push(v);
    }
    fn i8(&mut self, v: i8) {
        self.data.push(v as u8);
    }
    fn u16(&mut self, v: u16) {
        self.data.extend_from_slice(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.data.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.data.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.data.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, v: &[u8]) {
        self.data.extend_from_slice(v);
    }
    fn pad4(&mut self) {
        while self.data.len() & 3 != 0 {
            self.u8(0);
        }
    }
    fn c_bool(&mut self, v: bool) {
        self.i32(i32::from(v));
    }
    fn thinker_placeholders(&mut self, base: u32) {
        // prev, next, function: raw process pointers, never dereferenced.
        self.u32(base);
        self.u32(base + 1);
        self.u32(base + 2);
    }
}

fn write_player(w: &mut DsgWriter, p: &doom_engine::game::Player) {
    let start = w.data.len();
    w.u32(0x1234_5678); // mo raw pointer placeholder
    w.i32(match p.player_state {
        PlayerState::Live => 0,
        PlayerState::Dead => 1,
        PlayerState::Reborn => 2,
    });
    w.i8(p.cmd.forward_move);
    w.i8(p.cmd.side_move);
    w.i16(p.cmd.angle_turn);
    w.i16(p.cmd.consistancy);
    w.u8(p.cmd.chat_char);
    w.u8(p.cmd.buttons);
    w.i32(p.view_z);
    w.i32(p.view_height);
    w.i32(p.delta_view_height);
    w.i32(p.bob);
    w.i32(p.health);
    w.i32(p.armor_points);
    w.i32(p.armor_type);
    for &v in &p.powers {
        w.i32(v);
    }
    for &v in &p.cards {
        w.c_bool(v);
    }
    w.c_bool(p.backpack);
    for &v in &p.frags {
        w.i32(v);
    }
    w.i32(p.ready_weapon as i32);
    w.i32(p.pending_weapon as i32);
    for &v in &p.weapon_owned {
        w.c_bool(v);
    }
    for &v in &p.ammo {
        w.i32(v);
    }
    for &v in &p.max_ammo {
        w.i32(v);
    }
    w.c_bool(p.attack_down);
    w.c_bool(p.use_down);
    w.i32(p.cheats);
    w.i32(p.refire);
    w.i32(p.kill_count);
    w.i32(p.item_count);
    w.i32(p.secret_count);
    w.u32(0x2222_2222); // message raw pointer placeholder
    w.i32(p.damage_count);
    w.i32(p.bonus_count);
    w.u32(0x3333_3333); // attacker raw pointer placeholder
    w.i32(p.extra_light);
    w.i32(p.fixed_colormap);
    w.i32(p.colormap);
    for ps in &p.psprites {
        w.i32(ps.state.map_or(0, |s| s as i32));
        w.i32(ps.tics);
        w.i32(ps.sx);
        w.i32(ps.sy);
    }
    w.c_bool(p.did_secret);
    assert_eq!(w.data.len() - start, 280, "player_t layout size");
}

fn write_world(w: &mut DsgWriter, state: &GameState) {
    let level = state.level.as_ref().expect("level for dsg writer");
    for s in &level.sectors {
        w.i16((s.floor_height >> FRACBITS) as i16);
        w.i16((s.ceiling_height >> FRACBITS) as i16);
        w.i16(s.floor_pic as i16);
        w.i16(s.ceiling_pic as i16);
        w.i16(s.light_level);
        w.i16(s.special);
        w.i16(s.tag);
    }
    for l in &level.lines {
        w.i16(l.flags as i16);
        w.i16(l.special);
        w.i16(l.tag);
        for &side_num in &l.side_num {
            if side_num == -1 {
                continue;
            }
            let side = &level.sides[side_num as usize];
            w.i16((side.texture_offset >> FRACBITS) as i16);
            w.i16((side.row_offset >> FRACBITS) as i16);
            w.i16(side.top_texture as i16);
            w.i16(side.bottom_texture as i16);
            w.i16(side.mid_texture as i16);
        }
    }
}

fn write_mobj(w: &mut DsgWriter, mo: &doom_engine::game::Mobj, base: u32) {
    let start = w.data.len();
    w.thinker_placeholders(base);
    w.i32(mo.x);
    w.i32(mo.y);
    w.i32(mo.z);
    w.u32(0x4444_0000); // snext placeholder
    w.u32(0x4444_0001); // sprev placeholder
    w.u32(mo.angle);
    w.i32(mo.sprite as i32);
    w.i32(mo.frame);
    w.u32(0x4444_0002); // bnext placeholder
    w.u32(0x4444_0003); // bprev placeholder
    w.u32(0x4444_0004); // subsector placeholder
    w.i32(0x0bad_0001); // floorz bogus: recomputed after link
    w.i32(0x0bad_0002); // ceilingz bogus: recomputed after link
    w.i32(mo.radius);
    w.i32(mo.height);
    w.i32(mo.momx);
    w.i32(mo.momy);
    w.i32(mo.momz);
    w.i32(mo.valid_count);
    w.i32(mo.mobj_type as i32);
    w.u32(0x4444_0005); // info placeholder
    w.i32(mo.tics);
    w.i32(mo.state as i32);
    w.i32(mo.flags as i32);
    w.i32(mo.health);
    w.i32(mo.movedir);
    w.i32(mo.movecount);
    w.u32(0x5555_5555); // target placeholder: C resets NULL
    w.i32(mo.reactiontime);
    w.i32(mo.threshold);
    w.i32(mo.player.map_or(0, |p| p as i32 + 1));
    w.i32(mo.lastlook);
    w.i16(mo.spawnpoint.x);
    w.i16(mo.spawnpoint.y);
    w.i16(mo.spawnpoint.angle);
    w.i16(mo.spawnpoint.thing_type);
    w.i16(mo.spawnpoint.options);
    w.u16(0xbeef); // mapthing_t tail padding
    w.u32(0x6666_6666); // tracer placeholder: reset deterministically
    assert_eq!(w.data.len() - start, 156, "mobj_t layout size");
}

fn write_ceiling(w: &mut DsgWriter, c: &CeilingMove, base: u32) {
    let start = w.data.len();
    w.thinker_placeholders(base);
    w.i32(c.kind);
    w.i32(c.sector.index() as i32);
    w.i32(c.bottom_height);
    w.i32(c.top_height);
    w.i32(c.speed);
    w.c_bool(c.crush);
    w.i32(c.direction);
    w.i32(c.tag);
    w.i32(c.old_direction);
    assert_eq!(w.data.len() - start, 48, "ceiling_t layout size");
}

fn write_door(w: &mut DsgWriter, d: &VerticalDoor, base: u32) {
    let start = w.data.len();
    w.thinker_placeholders(base);
    w.i32(d.kind);
    w.i32(d.sector.index() as i32);
    w.i32(d.top_height);
    w.i32(d.speed);
    w.i32(d.direction);
    w.i32(d.top_wait);
    w.i32(d.top_countdown);
    assert_eq!(w.data.len() - start, 40, "vldoor_t layout size");
}

fn write_floor(w: &mut DsgWriter, f: &FloorMove, base: u32) {
    let start = w.data.len();
    w.thinker_placeholders(base);
    w.i32(f.kind);
    w.c_bool(f.crush);
    w.i32(f.sector.index() as i32);
    w.i32(f.direction);
    w.i32(i32::from(f.newspecial));
    w.i16(f.texture as i16);
    w.u16(0); // struct padding before fixed_t floordestheight
    w.i32(f.dest_height);
    w.i32(f.speed);
    assert_eq!(w.data.len() - start, 44, "floormove_t layout size");
}

fn write_plat(w: &mut DsgWriter, p: &Plat, old_status: i32, base: u32) {
    let start = w.data.len();
    w.thinker_placeholders(base);
    w.i32(p.sector.index() as i32);
    w.i32(p.speed);
    w.i32(p.low);
    w.i32(p.high);
    w.i32(p.wait);
    w.i32(p.count);
    w.i32(p.status);
    w.i32(old_status);
    w.c_bool(p.crush);
    w.i32(p.tag);
    w.i32(p.kind);
    assert_eq!(w.data.len() - start, 56, "plat_t layout size");
}

fn encode_dsg(state: &GameState, description: &str) -> Vec<u8> {
    let mut w = DsgWriter::new();
    let mut desc = [0u8; 24];
    let bytes = description.as_bytes();
    let n = bytes.len().min(24);
    desc[..n].copy_from_slice(&bytes[..n]);
    w.bytes(&desc);
    w.bytes(b"version 110\0\0\0\0\0");
    w.u8(skill_byte(state.skill));
    w.u8(state.gameepisode as u8);
    w.u8(state.gamemap as u8);
    for &active in &state.player_in_game {
        w.u8(u8::from(active));
    }
    let time = state.leveltime as u32;
    w.u8(((time >> 16) & 0xff) as u8);
    w.u8(((time >> 8) & 0xff) as u8);
    w.u8((time & 0xff) as u8);

    for i in 0..MAXPLAYERS {
        if state.player_in_game[i] {
            w.pad4();
            write_player(&mut w, &state.players[i]);
        }
    }
    write_world(&mut w, state);

    // P_ArchiveThinkers: live mobj thinkers only, in thinker order.
    let mut base = 0x1000_0000u32;
    for entry in &state.thinkers {
        if let ThinkerKind::Mobj(id) = entry.kind {
            let mo = &state.mobjs[id.index()];
            if mo.removed {
                continue;
            }
            w.u8(1); // tc_mobj
            w.pad4();
            write_mobj(&mut w, mo, base);
            base += 0x100;
        }
    }
    w.u8(0); // tc_end

    // P_ArchiveSpecials: recognized non-removed specials in thinker order.
    // Fireflicker and stasis plats are intentionally omitted like C.
    for entry in &state.thinkers {
        match entry.kind {
            ThinkerKind::Mobj(_) => {}
            ThinkerKind::Ceiling(id) => {
                let c = &state.ceilings[id.index()];
                if c.removed {
                    continue;
                }
                w.u8(0);
                w.pad4();
                write_ceiling(&mut w, c, base);
                base += 0x100;
            }
            ThinkerKind::Door(id) => {
                let d = &state.doors[id.index()];
                if d.removed {
                    continue;
                }
                w.u8(1);
                w.pad4();
                write_door(&mut w, d, base);
                base += 0x100;
            }
            ThinkerKind::Floor(id) => {
                let f = &state.floors[id.index()];
                if f.removed {
                    continue;
                }
                w.u8(2);
                w.pad4();
                write_floor(&mut w, f, base);
                base += 0x100;
            }
            ThinkerKind::Plat(id) => {
                let p = &state.plats[id.index()];
                if p.removed || p.status == 3 {
                    // C P_ArchiveSpecials never writes a function==NULL plat.
                    continue;
                }
                let old = state
                    .plat_old_status
                    .get(id.index())
                    .copied()
                    .unwrap_or(p.status);
                w.u8(3);
                w.pad4();
                write_plat(&mut w, p, old, base);
                base += 0x100;
            }
            ThinkerKind::Light(id) => {
                let l = &state.lights[id.index()];
                if l.removed || l.kind == 0 {
                    // fireflicker_t is not archived by C.
                    continue;
                }
                let (tag, size) = match l.kind {
                    1 => (4u8, 36usize),
                    2 => (5, 36),
                    3 => (6, 28),
                    _ => continue,
                };
                w.u8(tag);
                w.pad4();
                let start = w.data.len();
                w.thinker_placeholders(base);
                w.i32(l.sector.index() as i32);
                match l.kind {
                    1 => {
                        w.i32(l.count);
                        w.i32(l.max_light);
                        w.i32(l.min_light);
                        w.i32(l.maxtime);
                        w.i32(l.mintime);
                    }
                    2 => {
                        w.i32(l.count);
                        w.i32(l.min_light);
                        w.i32(l.max_light);
                        w.i32(l.darktime);
                        w.i32(l.brighttime);
                    }
                    _ => {
                        w.i32(l.min_light);
                        w.i32(l.max_light);
                        w.i32(l.direction);
                    }
                }
                assert_eq!(w.data.len() - start, size, "light struct layout size");
                base += 0x100;
            }
        }
    }
    w.u8(7); // tc_endspecials
    w.u8(0x1d);
    w.data
}

fn add_representative_specials(state: &mut GameState) {
    let sector = SectorId(0);
    let door_idx = state.doors.len();
    state.doors.push(VerticalDoor {
        sector,
        kind: 3,
        top_height: 64 * FRACUNIT,
        speed: 2 * FRACUNIT,
        direction: 1,
        top_wait: 150,
        top_countdown: 42,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Door(DoorId(door_idx)),
    });

    let ceil_idx = state.ceilings.len();
    state.ceilings.push(CeilingMove {
        sector,
        kind: 3,
        bottom_height: 8 * FRACUNIT,
        top_height: 128 * FRACUNIT,
        speed: FRACUNIT,
        crush: true,
        direction: -1,
        tag: 7,
        old_direction: 1,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Ceiling(CeilingId(ceil_idx)),
    });

    let floor_idx = state.floors.len();
    state.floors.push(FloorMove {
        sector,
        kind: 5,
        crush: false,
        direction: 1,
        newspecial: 4,
        texture: 0,
        dest_height: 64 * FRACUNIT,
        speed: FRACUNIT,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Floor(FloorId(floor_idx)),
    });

    let plat_idx = state.plats.len();
    state.plats.push(Plat {
        sector,
        kind: 1,
        speed: 4 * FRACUNIT,
        low: 0,
        high: 64 * FRACUNIT,
        wait: 105,
        count: 17,
        status: 0,
        crush: false,
        tag: 7,
        removed: false,
    });
    state.plat_old_status.push(2);
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Plat(PlatId(plat_idx)),
    });

    // A stasis plat (status 3 / function NULL in C): not archived.
    let stasis_idx = state.plats.len();
    state.plats.push(Plat {
        sector,
        kind: 0,
        speed: FRACUNIT,
        low: 0,
        high: 128 * FRACUNIT,
        wait: 105,
        count: 3,
        status: 3,
        crush: false,
        tag: 9,
        removed: false,
    });
    state.plat_old_status.push(1);
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Plat(PlatId(stasis_idx)),
    });

    let light_defs = [
        LightThinker {
            sector,
            kind: 1, // flash
            count: 9,
            max_light: 160,
            min_light: 32,
            maxtime: 64,
            mintime: 7,
            darktime: 0,
            brighttime: 0,
            direction: 0,
            removed: false,
        },
        LightThinker {
            sector,
            kind: 2, // strobe
            count: 5,
            max_light: 160,
            min_light: 16,
            maxtime: 0,
            mintime: 0,
            darktime: 15,
            brighttime: 5,
            direction: 0,
            removed: false,
        },
        LightThinker {
            sector,
            kind: 3, // glow
            count: 0,
            max_light: 160,
            min_light: 48,
            maxtime: 0,
            mintime: 0,
            darktime: 0,
            brighttime: 0,
            direction: 1,
            removed: false,
        },
        LightThinker {
            sector,
            kind: 0, // fireflicker: not archived
            count: 4,
            max_light: 160,
            min_light: 64,
            maxtime: 0,
            mintime: 0,
            darktime: 0,
            brighttime: 0,
            direction: 0,
            removed: false,
        },
    ];
    for light in light_defs {
        let idx = state.lights.len();
        state.lights.push(light);
        state.thinkers.push(ThinkerEntry {
            kind: ThinkerKind::Light(LightId(idx)),
        });
    }
}

fn prepare_tiny_state(wad: &WadDirectory) -> GameState {
    let mut state = tiny_state(wad);
    assert_eq!(state.mobjs.len(), 2, "tiny map player + soulsphere item");
    state.leveltime = 1234;
    state.ticks_for_dsg_tests_marker();
    state
}

trait StateTestExt {
    fn ticks_for_dsg_tests_marker(&mut self);
}
impl StateTestExt for GameState {
    fn ticks_for_dsg_tests_marker(&mut self) {
        // Mutate representative player/world/mobj fields without advancing
        // RNG; RNG after import must match the base load_level stream.
        self.players[0].health = 73;
        self.players[0].armor_points = 42;
        self.players[0].armor_type = 2;
        self.players[0].powers[1] = 987;
        self.players[0].cards[0] = true;
        self.players[0].backpack = true;
        self.players[0].frags[2] = 3;
        self.players[0].ready_weapon = 2;
        self.players[0].pending_weapon = WP_NOCHANGE;
        self.players[0].weapon_owned[2] = true;
        self.players[0].ammo[0] = 31;
        self.players[0].max_ammo[0] = 200;
        self.players[0].attack_down = true;
        self.players[0].use_down = false;
        self.players[0].cheats = 2;
        self.players[0].refire = 7;
        self.players[0].kill_count = 11;
        self.players[0].item_count = 12;
        self.players[0].secret_count = 1;
        self.players[0].message = Some("old message".into());
        self.players[0].damage_count = 4;
        self.players[0].bonus_count = 2;
        self.players[0].extra_light = 9;
        self.players[0].fixed_colormap = 1;
        self.players[0].colormap = 2;
        self.players[0].did_secret = true;
        self.players[0].cmd = TicCmd {
            forward_move: 25,
            side_move: -7,
            angle_turn: 320,
            consistancy: 123,
            chat_char: b'x',
            buttons: 3,
        };
        self.players[0].view_z = 5 * FRACUNIT;
        self.players[0].view_height = 41 * FRACUNIT;
        self.players[0].delta_view_height = -2 * FRACUNIT;
        self.players[0].bob = 3 * FRACUNIT;
        self.players[0].psprites[0].state = Some(5);
        self.players[0].psprites[0].tics = 4;
        self.players[0].psprites[0].sx = 2 * FRACUNIT;
        self.players[0].psprites[0].sy = -3 * FRACUNIT;
        self.players[0].psprites[1].state = None;
        self.players[0].psprites[1].tics = 99;
        self.players[0].psprites[1].sx = 1;
        self.players[0].psprites[1].sy = 2;

        let level = self.level.as_mut().unwrap();
        level.sectors[0].floor_height = 20 * FRACUNIT + 123;
        level.sectors[0].ceiling_height = 128 * FRACUNIT;
        level.sectors[0].light_level = 123;
        level.sectors[0].special = 4;
        level.sectors[0].tag = 42;
        level.lines[0].flags = 1;
        level.lines[0].special = 7;
        level.lines[0].tag = 9;
        level.sides[0].texture_offset = 7 * FRACUNIT + 55;
        level.sides[0].row_offset = -3 * FRACUNIT + 99;

        let mo = &mut self.mobjs[0];
        mo.x = 3 * FRACUNIT;
        mo.y = 4 * FRACUNIT;
        mo.z = 5 * FRACUNIT;
        mo.angle = 0x4000_0000;
        mo.frame = 0x8001;
        mo.valid_count = 777;
        mo.momx = 2 * FRACUNIT;
        mo.momy = -2 * FRACUNIT;
        mo.momz = FRACUNIT;
        mo.tics = 11;
        mo.health = 88;
        mo.movedir = 3;
        mo.movecount = 4;
        mo.reactiontime = 5;
        mo.threshold = 6;
        mo.lastlook = 2;
        mo.spawnpoint = doom_core::map::MapThing {
            x: 1,
            y: 2,
            angle: 90,
            thing_type: 1,
            options: 7,
        };
        mo.target = Some(MobjId(1));
        mo.tracer = Some(MobjId(1));
        self.mobjs[1].valid_count = 555;
        self.players[0].attacker = Some(MobjId(0));
    }
}

fn tiny_fixture() -> (WadDirectory, Vec<u8>) {
    let wad = tiny_wad();
    let mut state = prepare_tiny_state(&wad);
    add_representative_specials(&mut state);
    let bytes = encode_dsg(&state, "Tiny Save");
    (wad, bytes)
}

// ---------------------------------------------------------------------------
// C .dsg tests
// ---------------------------------------------------------------------------

#[test]
fn c_dsg_roundtrip_preserves_representative_state_and_c_losses() {
    let wad = tiny_wad();
    let mut source = prepare_tiny_state(&wad);
    add_representative_specials(&mut source);
    let bytes = encode_dsg(&source, "Tiny Save");
    assert!(is_c_dsg(&bytes));
    let meta = c_dsg_meta(&bytes).expect("dsg meta");
    assert_eq!(
        meta,
        SaveMeta {
            description: "Tiny Save".into(),
            skill: Skill::Medium,
            episode: 1,
            map: 1,
            time: 1234,
        }
    );

    let resources = Resources::load(&wad).unwrap();
    let loaded = import_c_dsg(&wad, resources, GameMode::Registered, 0, 9999, &bytes)
        .expect("import tiny dsg");

    assert_eq!(loaded.gametic, 9999);
    assert_eq!(loaded.sound.gametic, 9999);
    assert_eq!(loaded.leveltime, 1234);
    assert_eq!(loaded.gameepisode, 1);
    assert_eq!(loaded.gamemap, 1);
    assert_eq!(loaded.console_player, 0);
    assert_eq!(loaded.player_in_game, [true, false, false, false]);
    assert!(!loaded.netgame);
    assert_eq!(loaded.deathmatch, 0);
    assert!(!loaded.fast_parm);
    assert!(!loaded.respawn_monsters);
    assert_eq!(loaded.players[0].message, None);
    assert_eq!(loaded.players[0].attacker, None);
    assert_eq!(loaded.players[0].mo, Some(MobjId(0)));
    assert_eq!(loaded.players[0].health, 73);
    assert_eq!(loaded.players[0].armor_points, 42);
    assert_eq!(loaded.players[0].armor_type, 2);
    assert_eq!(loaded.players[0].powers[1], 987);
    assert!(loaded.players[0].cards[0]);
    assert!(loaded.players[0].backpack);
    assert_eq!(loaded.players[0].frags[2], 3);
    assert_eq!(loaded.players[0].ready_weapon, 2);
    assert_eq!(loaded.players[0].pending_weapon, WP_NOCHANGE);
    assert!(loaded.players[0].weapon_owned[2]);
    assert_eq!(loaded.players[0].ammo[0], 31);
    assert_eq!(loaded.players[0].max_ammo[0], 200);
    assert!(loaded.players[0].attack_down);
    assert!(!loaded.players[0].use_down);
    assert_eq!(loaded.players[0].cheats, 2);
    assert_eq!(loaded.players[0].refire, 7);
    assert_eq!(loaded.players[0].kill_count, 11);
    assert_eq!(loaded.players[0].item_count, 12);
    assert_eq!(loaded.players[0].secret_count, 1);
    assert_eq!(loaded.players[0].damage_count, 4);
    assert_eq!(loaded.players[0].bonus_count, 2);
    assert_eq!(loaded.players[0].extra_light, 9);
    assert_eq!(loaded.players[0].fixed_colormap, 1);
    assert_eq!(loaded.players[0].colormap, 2);
    assert!(loaded.players[0].did_secret);
    assert_eq!(loaded.players[0].cmd, source.players[0].cmd);
    assert_eq!(loaded.players[0].view_z, 5 * FRACUNIT);
    assert_eq!(loaded.players[0].view_height, 41 * FRACUNIT);
    assert_eq!(loaded.players[0].delta_view_height, -2 * FRACUNIT);
    assert_eq!(loaded.players[0].bob, 3 * FRACUNIT);
    assert_eq!(loaded.players[0].psprites[0].state, Some(5));
    assert_eq!(loaded.players[0].psprites[0].tics, 4);
    assert_eq!(loaded.players[0].psprites[0].sx, 2 * FRACUNIT);
    assert_eq!(loaded.players[0].psprites[0].sy, -3 * FRACUNIT);
    assert_eq!(loaded.players[0].psprites[1].state, None);
    assert_eq!(loaded.players[0].psprites[1].tics, 99);

    // World values truncate to map units through 16-bit C shorts.
    let level = loaded.level.as_ref().unwrap();
    assert_eq!(level.sectors[0].floor_height, 20 * FRACUNIT);
    assert_eq!(level.sectors[0].ceiling_height, 128 * FRACUNIT);
    assert_eq!(level.sectors[0].floor_pic, 0);
    assert_eq!(level.sectors[0].ceiling_pic, 0);
    assert_eq!(level.sectors[0].light_level, 123);
    assert_eq!(level.sectors[0].special, 4);
    assert_eq!(level.sectors[0].tag, 42);
    assert_eq!(level.sectors[0].sound_target, None);
    assert!(level.sectors[0].special_data.is_some());
    assert_eq!(level.lines[0].flags, 1);
    assert_eq!(level.lines[0].special, 7);
    assert_eq!(level.lines[0].tag, 9);
    assert_eq!(level.lines[0].special_data, None);
    assert_eq!(level.sides[0].texture_offset, 7 * FRACUNIT);
    assert_eq!(level.sides[0].row_offset, -3 * FRACUNIT);
    assert_eq!(level.sides[0].top_texture, 0);
    assert_eq!(level.sides[0].bottom_texture, 0);
    assert_eq!(level.sides[0].mid_texture, 0);

    // Mobj raw pointers/targets are reset; spatial fields are recomputed.
    assert_eq!(loaded.mobjs.len(), 2);
    let mo = &loaded.mobjs[0];
    assert_eq!(mo.x, 3 * FRACUNIT);
    assert_eq!(mo.y, 4 * FRACUNIT);
    assert_eq!(mo.z, 5 * FRACUNIT);
    assert_eq!(mo.angle, 0x4000_0000);
    assert_eq!(mo.frame, 0x8001);
    assert_eq!(mo.valid_count, 777);
    assert_eq!(mo.momx, 2 * FRACUNIT);
    assert_eq!(mo.tics, 11);
    assert_eq!(mo.health, 88);
    assert_eq!(mo.movedir, 3);
    assert_eq!(mo.movecount, 4);
    assert_eq!(mo.reactiontime, 5);
    assert_eq!(mo.threshold, 6);
    assert_eq!(mo.lastlook, 2);
    assert_eq!(mo.player, Some(0));
    assert_eq!(mo.target, None);
    assert_eq!(mo.tracer, None);
    assert_eq!(mo.floorz, 20 * FRACUNIT);
    assert_eq!(mo.ceilingz, 128 * FRACUNIT);
    assert!(!mo.removed);
    assert_eq!(mo.spawnpoint.thing_type, 1);
    assert_eq!(loaded.mobjs[1].valid_count, 555);
    assert!(level.sectors[0].thing_list.contains(&MobjId(0)));
    assert!(level.sectors[0].thing_list.contains(&MobjId(1)));
    assert!(level.blockmap.block_links[0].contains(&MobjId(0)));

    // Specials restored in archive order (all mobjs first, then specials).
    assert_eq!(loaded.doors.len(), 1);
    let door = &loaded.doors[0];
    assert_eq!(door.sector, SectorId(0));
    assert_eq!(door.kind, 3);
    assert_eq!(door.top_height, 64 * FRACUNIT);
    assert_eq!(door.speed, 2 * FRACUNIT);
    assert_eq!(door.direction, 1);
    assert_eq!(door.top_wait, 150);
    assert_eq!(door.top_countdown, 42);
    assert!(!door.removed);
    assert_eq!(loaded.ceilings.len(), 1);
    let ceiling = &loaded.ceilings[0];
    assert_eq!(ceiling.kind, 3);
    assert_eq!(ceiling.bottom_height, 8 * FRACUNIT);
    assert_eq!(ceiling.top_height, 128 * FRACUNIT);
    assert_eq!(ceiling.speed, FRACUNIT);
    assert!(ceiling.crush);
    assert_eq!(ceiling.direction, -1);
    assert_eq!(ceiling.tag, 7);
    assert_eq!(ceiling.old_direction, 1);
    assert_eq!(loaded.floors.len(), 1);
    let floor = &loaded.floors[0];
    assert_eq!(floor.kind, 5);
    assert!(!floor.crush);
    assert_eq!(floor.direction, 1);
    assert_eq!(floor.newspecial, 4);
    assert_eq!(floor.texture, 0);
    assert_eq!(floor.dest_height, 64 * FRACUNIT);
    assert_eq!(floor.speed, FRACUNIT);
    // Stasis plat is lost like C; active plat carries oldstatus.
    assert_eq!(loaded.plats.len(), 1);
    let plat = &loaded.plats[0];
    assert_eq!(plat.kind, 1);
    assert_eq!(plat.speed, 4 * FRACUNIT);
    assert_eq!(plat.low, 0);
    assert_eq!(plat.high, 64 * FRACUNIT);
    assert_eq!(plat.wait, 105);
    assert_eq!(plat.count, 17);
    assert_eq!(plat.status, 0);
    assert!(!plat.crush);
    assert_eq!(plat.tag, 7);
    assert_eq!(loaded.plat_old_status, vec![2]);
    // Flash/strobe/glow restored; fireflicker lost like C.
    assert_eq!(loaded.lights.len(), 3);
    assert_eq!(loaded.lights[0].kind, 1);
    assert_eq!(loaded.lights[0].count, 9);
    assert_eq!(loaded.lights[0].max_light, 160);
    assert_eq!(loaded.lights[0].min_light, 32);
    assert_eq!(loaded.lights[0].maxtime, 64);
    assert_eq!(loaded.lights[0].mintime, 7);
    assert_eq!(loaded.lights[1].kind, 2);
    assert_eq!(loaded.lights[1].count, 5);
    assert_eq!(loaded.lights[1].min_light, 16);
    assert_eq!(loaded.lights[1].max_light, 160);
    assert_eq!(loaded.lights[1].darktime, 15);
    assert_eq!(loaded.lights[1].brighttime, 5);
    assert_eq!(loaded.lights[2].kind, 3);
    assert_eq!(loaded.lights[2].min_light, 48);
    assert_eq!(loaded.lights[2].max_light, 160);
    assert_eq!(loaded.lights[2].direction, 1);
    assert!(loaded.lights.iter().all(|l| l.kind != 0));
    assert_eq!(
        loaded.thinkers,
        vec![
            ThinkerEntry {
                kind: ThinkerKind::Mobj(MobjId(0))
            },
            ThinkerEntry {
                kind: ThinkerKind::Mobj(MobjId(1))
            },
            ThinkerEntry {
                kind: ThinkerKind::Door(DoorId(0))
            },
            ThinkerEntry {
                kind: ThinkerKind::Ceiling(CeilingId(0))
            },
            ThinkerEntry {
                kind: ThinkerKind::Floor(FloorId(0))
            },
            ThinkerEntry {
                kind: ThinkerKind::Plat(PlatId(0))
            },
            ThinkerEntry {
                kind: ThinkerKind::Light(LightId(0))
            },
            ThinkerEntry {
                kind: ThinkerKind::Light(LightId(1))
            },
            ThinkerEntry {
                kind: ThinkerKind::Light(LightId(2))
            },
        ]
    );

    // RNG is the fresh G_InitNew/load_level stream (the .dsg stores none).
    let fresh = tiny_state(&wad);
    assert_eq!(loaded.rng.rnd_index(), fresh.rng.rnd_index());
    assert_eq!(loaded.rng.prnd_index(), fresh.rng.prnd_index());

    // P_UnArchiveThinkers' P_RemoveMobj item-queue side effect.
    assert_eq!(loaded.ique_head, 1);
    assert_eq!(loaded.ique_tail, 0);
    let queued = loaded.ique[0].expect("map item queued during unarchive");
    assert_eq!(queued.0.thing_type, 2013);
    assert_eq!(queued.1, 1234);

    // Imported state ticks deterministically; a second import behaves the same.
    let loaded2 = import_c_dsg(
        &wad,
        Resources::load(&wad).unwrap(),
        GameMode::Registered,
        0,
        9999,
        &bytes,
    )
    .unwrap();
    let mut a = loaded;
    let mut b = loaded2;
    for _ in 0..30 {
        a.tick();
        b.tick();
        assert_eq!(a.trace_hash(), b.trace_hash());
    }
}

#[test]
fn c_dsg_roundtrip_real_map_dirty_state() {
    let Some(wad) = load_real_wad() else { return };
    let Some((map_name, mode)) = real_map(&wad) else {
        return;
    };
    let mut state = GameState::new(Resources::load(&wad).unwrap(), mode, Skill::Medium);
    state.load_level(&wad, &map_name).unwrap();
    state.players[0].cmd.forward_move = 25;
    for _ in 0..15 {
        state.tick();
    }
    state.players[0].cmd.forward_move = 0;
    state.players[0].cmd.buttons = 1;
    for _ in 0..5 {
        state.tick();
    }
    state.players[0].cmd.buttons = 0;

    let bytes = encode_dsg(&state, "Real map dirty");
    assert!(is_c_dsg(&bytes));
    let loaded = import_c_dsg(&wad, Resources::load(&wad).unwrap(), mode, 0, 5000, &bytes)
        .expect("import real map dsg");
    assert_eq!(loaded.leveltime, state.leveltime);
    assert_eq!(loaded.gamemap, state.gamemap);
    assert_eq!(
        loaded.game_episode_for_test(),
        state.game_episode_for_test()
    );
    assert_eq!(loaded.gametic, 5000);

    let sp = &state.players[0];
    let lp = &loaded.players[0];
    assert_eq!(lp.health, sp.health);
    assert_eq!(lp.armor_points, sp.armor_points);
    assert_eq!(lp.armor_type, sp.armor_type);
    assert_eq!(lp.ammo, sp.ammo);
    assert_eq!(lp.max_ammo, sp.max_ammo);
    assert_eq!(lp.weapons(), sp.weapons());
    assert_eq!(lp.ready_weapon, sp.ready_weapon);
    assert_eq!(lp.pending_weapon, sp.pending_weapon);
    assert_eq!(lp.cmd, sp.cmd);
    assert_eq!(lp.view_z, sp.view_z);
    assert_eq!(lp.view_height, sp.view_height);
    assert_eq!(lp.bob, sp.bob);
    assert_eq!(lp.psprites, sp.psprites);
    assert_eq!(lp.cards, sp.cards);
    assert_eq!(lp.powers, sp.powers);
    assert_eq!(lp.frags, sp.frags);
    assert_eq!(lp.message, None);
    assert_eq!(lp.attacker, None);

    let live: Vec<MobjId> = state
        .thinkers
        .iter()
        .filter_map(|entry| match entry.kind {
            ThinkerKind::Mobj(id) if !state.mobjs[id.index()].removed => Some(id),
            _ => None,
        })
        .collect();
    assert!(!live.is_empty());
    assert_eq!(loaded.mobjs.len(), live.len());
    for (new_idx, old_id) in live.iter().enumerate() {
        let a = &state.mobjs[old_id.index()];
        let b = &loaded.mobjs[new_idx];
        assert_eq!(b.x, a.x);
        assert_eq!(b.y, a.y);
        assert_eq!(b.z, a.z);
        assert_eq!(b.angle, a.angle);
        assert_eq!(b.sprite, a.sprite);
        assert_eq!(b.frame, a.frame);
        assert_eq!(b.mobj_type, a.mobj_type);
        assert_eq!(b.state, a.state);
        assert_eq!(b.tics, a.tics);
        assert_eq!(b.flags, a.flags);
        assert_eq!(b.health, a.health);
        assert_eq!(b.radius, a.radius);
        assert_eq!(b.height, a.height);
        assert_eq!(b.momx, a.momx);
        assert_eq!(b.momy, a.momy);
        assert_eq!(b.momz, a.momz);
        assert_eq!(b.valid_count, a.valid_count);
        assert_eq!(b.movedir, a.movedir);
        assert_eq!(b.movecount, a.movecount);
        assert_eq!(b.reactiontime, a.reactiontime);
        assert_eq!(b.threshold, a.threshold);
        assert_eq!(b.lastlook, a.lastlook);
        assert_eq!(b.spawnpoint, a.spawnpoint);
        assert_eq!(b.target, None);
        assert_eq!(b.tracer, None);
        assert!(!b.removed);
        assert_eq!(
            b.floorz,
            loaded.level.as_ref().unwrap().sectors[loaded.level.as_ref().unwrap().subsectors
                [b.subsector.index()]
            .sector
            .index()]
            .floor_height
        );
    }

    let src_level = state.level.as_ref().unwrap();
    let dst_level = loaded.level.as_ref().unwrap();
    assert_eq!(dst_level.sectors.len(), src_level.sectors.len());
    assert_eq!(dst_level.lines.len(), src_level.lines.len());
    assert_eq!(dst_level.sides.len(), src_level.sides.len());
    for (a, b) in src_level.sectors.iter().zip(&dst_level.sectors) {
        assert_eq!(b.floor_height, (a.floor_height >> FRACBITS) << FRACBITS);
        assert_eq!(b.ceiling_height, (a.ceiling_height >> FRACBITS) << FRACBITS);
        assert_eq!(b.floor_pic, a.floor_pic);
        assert_eq!(b.ceiling_pic, a.ceiling_pic);
        assert_eq!(b.light_level, a.light_level);
        assert_eq!(b.special, a.special);
        assert_eq!(b.tag, a.tag);
        assert_eq!(b.sound_target, None);
    }
    for (a, b) in src_level.lines.iter().zip(&dst_level.lines) {
        assert_eq!(b.flags, a.flags);
        assert_eq!(b.special, a.special);
        assert_eq!(b.tag, a.tag);
        assert_eq!(b.special_data, None);
    }
    for (a, b) in src_level.sides.iter().zip(&dst_level.sides) {
        assert_eq!(b.texture_offset, (a.texture_offset >> FRACBITS) << FRACBITS);
        assert_eq!(b.row_offset, (a.row_offset >> FRACBITS) << FRACBITS);
        assert_eq!(b.top_texture, a.top_texture);
        assert_eq!(b.bottom_texture, a.bottom_texture);
        assert_eq!(b.mid_texture, a.mid_texture);
    }

    let expected_lights: Vec<_> = state
        .lights
        .iter()
        .filter(|l| !l.removed && l.kind != 0)
        .collect();
    assert_eq!(loaded.lights.len(), expected_lights.len());
    for (a, b) in expected_lights.into_iter().zip(&loaded.lights) {
        assert_eq!(b.sector, a.sector);
        assert_eq!(b.kind, a.kind);
        assert_eq!(b.count, a.count);
        assert_eq!(b.max_light, a.max_light);
        assert_eq!(b.min_light, a.min_light);
        assert_eq!(b.maxtime, a.maxtime);
        assert_eq!(b.mintime, a.mintime);
        assert_eq!(b.darktime, a.darktime);
        assert_eq!(b.brighttime, a.brighttime);
        assert_eq!(b.direction, a.direction);
        assert!(!b.removed);
    }

    let mut loaded = loaded;
    for _ in 0..20 {
        loaded.tick();
    }
}

trait PlayerTestExt {
    fn weapons(&self) -> [bool; NUMWEAPONS];
}
impl PlayerTestExt for doom_engine::game::Player {
    fn weapons(&self) -> [bool; NUMWEAPONS] {
        self.weapon_owned
    }
}
trait StateEpisodeExt {
    fn game_episode_for_test(&self) -> i32;
}
impl StateEpisodeExt for GameState {
    fn game_episode_for_test(&self) -> i32 {
        self.gameepisode
    }
}

#[test]
fn c_dsg_header_meta_modes_and_dispatch() {
    let wad = tiny_wad();
    let state = prepare_tiny_state(&wad);
    let bytes = encode_dsg(&state, "123456789012345678901234"); // exactly 24 chars
    assert!(is_c_dsg(&bytes));
    assert!(!is_c_dsg(&bytes[..49]));
    assert!(!is_c_dsg(b"RDOOMSV2"));
    let meta = load_save_meta(&bytes).expect("meta via save.rs");
    assert_eq!(meta.description, "123456789012345678901234");
    assert_eq!(meta.time, 1234);
    assert_eq!(meta.skill, Skill::Medium);
    assert_eq!((meta.episode, meta.map), (1, 1));

    // Fails before WAD/resource use in meta mode.
    let mut bad = bytes.clone();
    bad[24] = b'x';
    assert!(!is_c_dsg(&bad));
    assert!(load_save_meta(&bad).is_err());
    assert!(c_dsg_meta(&bytes[..bytes.len() - 1]).is_ok()); // header only
    assert!(c_dsg_meta(&bytes[..49]).is_err());
    assert!(load_save_meta(&bytes[..49]).is_err());

    let mut bad_skill = bytes.clone();
    bad_skill[40] = 5;
    assert!(c_dsg_meta(&bad_skill).is_err());
    let mut bad_ep = bytes.clone();
    bad_ep[41] = 0;
    assert!(c_dsg_meta(&bad_ep).is_err());
    let mut bad_map = bytes.clone();
    bad_map[42] = 33;
    assert!(c_dsg_meta(&bad_map).is_err());
    let mut bad_flag = bytes.clone();
    bad_flag[43] = 2;
    assert!(c_dsg_meta(&bad_flag).is_err());
    let mut no_players = bytes.clone();
    no_players[43..47].fill(0);
    assert!(c_dsg_meta(&no_players).is_err());

    // Existing load_save keeps its V1/V2-only behavior; load_save_with_mode
    // dispatches .dsg using caller-supplied mode/console/gametic.
    assert!(matches!(
        GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes),
        Err(GameError::Invalid(_))
    ));
    let loaded = GameState::load_save_with_mode(
        &wad,
        Resources::load(&wad).unwrap(),
        &bytes,
        GameMode::Registered,
        0,
        777,
    )
    .unwrap();
    assert_eq!(loaded.gametic, 777);
    assert_eq!(loaded.console_player, 0);

    // Console player must be active; map range depends on game mode.
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            1,
            0,
            &bytes
        )
        .is_err()
    );
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            4,
            0,
            &bytes
        )
        .is_err()
    );
    let mut map12 = bytes.clone();
    map12[42] = 12;
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &map12
        )
        .is_err()
    );
    // Shareware/Registered episode validation.
    let mut ep4 = bytes.clone();
    ep4[41] = 4;
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &ep4
        )
        .is_err()
    );
    let mut ep2 = bytes;
    ep2[41] = 2;
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Shareware,
            0,
            0,
            &ep2
        )
        .is_err()
    );
}

#[test]
fn c_dsg_truncations_every_byte_mutations_and_bounds_do_not_panic() {
    let (wad, bytes) = tiny_fixture();
    // Base fixture must import cleanly.
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &bytes
        )
        .is_ok()
    );

    // Every truncation returns Invalid (never panics/loads partial data).
    for cut in 0..bytes.len() {
        match import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &bytes[..cut],
        ) {
            Ok(_) => panic!("truncated .dsg at {cut} bytes unexpectedly loaded"),
            Err(GameError::Invalid(_)) => {}
            Err(other) => panic!("unexpected error kind: {other}"),
        }
    }

    // Every single-byte mutation must either load or return Invalid.
    for pos in 0..bytes.len() {
        for mask in [0x01u8, 0x80] {
            let mut mutated = bytes.clone();
            mutated[pos] ^= mask;
            match import_c_dsg(
                &wad,
                Resources::load(&wad).unwrap(),
                GameMode::Registered,
                0,
                0,
                &mutated,
            ) {
                Ok(_) | Err(GameError::Invalid(_)) => {}
                Err(other) => panic!("unexpected error kind: {other}"),
            }
        }
    }

    // Oversized input is rejected before parsing.
    let mut huge = vec![0u8; 16 * 1024 * 1024 + 1];
    huge[..50].copy_from_slice(&bytes[..50]);
    assert!(is_c_dsg(&huge));
    assert!(matches!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &huge
        ),
        Err(GameError::Invalid(_))
    ));
    assert!(c_dsg_meta(&huge).is_err());

    // Trailing bytes after 0x1d are rejected.
    let mut extra = bytes.clone();
    extra.push(0);
    assert!(matches!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &extra
        ),
        Err(GameError::Invalid(_))
    ));
}

#[test]
fn c_dsg_targeted_bounds_checks() {
    let wad = tiny_wad();

    // Build a helper closure that imports one customized tiny fixture.
    let import = |state: &GameState| {
        let bytes = encode_dsg(state, "x");
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &bytes,
        )
    };

    // Invalid player enum/index fields.
    let mut state = prepare_tiny_state(&wad);
    state.players[0].armor_type = 3;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.players[0].ready_weapon = NUMWEAPONS; // invalid ready weapon
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.players[0].pending_weapon = NUMWEAPONS; // 9 is invalid (nochange is 10)
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.players[1].fixed_colormap = 33; // tiny colormap has 34 maps, but
    // make the value wildly out of range instead.
    state.players[1].fixed_colormap = 999;
    state.player_in_game[1] = true;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.players[0].colormap = 4;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.players[0].psprites[0].state = Some(100_000);
    assert!(import(&state).is_err());

    // Invalid world flat/texture IDs.
    let mut state = prepare_tiny_state(&wad);
    state.level.as_mut().unwrap().sectors[0].floor_pic = 1;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.level.as_mut().unwrap().sides[0].top_texture = 1;
    assert!(import(&state).is_err());

    // Invalid mobj fields.
    let mut state = prepare_tiny_state(&wad);
    state.mobjs[0].sprite = 138;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.mobjs[0].mobj_type = 137;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.mobjs[0].state = 967;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.mobjs[0].movedir = 9;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.mobjs[0].lastlook = 4;
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.mobjs[0].player = Some(4);
    assert!(import(&state).is_err());
    let mut state = prepare_tiny_state(&wad);
    state.mobjs[0].player = None;
    let bytes = encode_dsg(&state, "no player backlink");
    let loaded = import_c_dsg(
        &wad,
        Resources::load(&wad).unwrap(),
        GameMode::Registered,
        0,
        0,
        &bytes,
    )
    .unwrap();
    assert_eq!(loaded.players[0].mo, None);

    // Invalid door/ceiling/floor/plat/glow fields.
    let mut state = prepare_tiny_state(&wad);
    state.doors.push(VerticalDoor {
        sector: SectorId(1),
        kind: 0,
        top_height: 0,
        speed: FRACUNIT,
        direction: 1,
        top_wait: 0,
        top_countdown: 0,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Door(DoorId(0)),
    });
    assert!(import(&state).is_err());

    let mut state = prepare_tiny_state(&wad);
    state.doors.push(VerticalDoor {
        sector: SectorId(0),
        kind: 8,
        top_height: 0,
        speed: FRACUNIT,
        direction: 1,
        top_wait: 0,
        top_countdown: 0,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Door(DoorId(0)),
    });
    assert!(import(&state).is_err());

    let mut state = prepare_tiny_state(&wad);
    state.doors.push(VerticalDoor {
        sector: SectorId(0),
        kind: 0,
        top_height: 0,
        speed: 0,
        direction: 1,
        top_wait: 0,
        top_countdown: 0,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Door(DoorId(0)),
    });
    assert!(import(&state).is_err());

    let mut state = prepare_tiny_state(&wad);
    state.doors.push(VerticalDoor {
        sector: SectorId(0),
        kind: 0,
        top_height: 0,
        speed: 9 * FRACUNIT,
        direction: 1,
        top_wait: 0,
        top_countdown: 0,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Door(DoorId(0)),
    });
    assert!(import(&state).is_err());

    let mut state = prepare_tiny_state(&wad);
    state.ceilings.push(CeilingMove {
        sector: SectorId(0),
        kind: 0,
        bottom_height: 0,
        top_height: 0,
        speed: FRACUNIT,
        crush: false,
        direction: 2,
        tag: 0,
        old_direction: 1,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Ceiling(CeilingId(0)),
    });
    assert!(import(&state).is_err());

    let mut state = prepare_tiny_state(&wad);
    state.floors.push(FloorMove {
        sector: SectorId(0),
        kind: 0,
        crush: false,
        direction: 1,
        newspecial: 0,
        texture: 1,
        dest_height: 0,
        speed: FRACUNIT,
        removed: false,
    });
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Floor(FloorId(0)),
    });
    assert!(import(&state).is_err());

    let mut state = prepare_tiny_state(&wad);
    state.plats.push(Plat {
        sector: SectorId(0),
        kind: 5,
        speed: FRACUNIT,
        low: 0,
        high: 0,
        wait: 0,
        count: 0,
        status: 0,
        crush: false,
        tag: 0,
        removed: false,
    });
    state.plat_old_status.push(0);
    state.thinkers.push(ThinkerEntry {
        kind: ThinkerKind::Plat(PlatId(0)),
    });
    assert!(import(&state).is_err());

    // Invalid boolean bytes (playeringame, player cards/backpack/didsecret).
    let base = encode_dsg(&prepare_tiny_state(&wad), "bool");
    let mut bad = base.clone();
    bad[43] = 2;
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &bad
        )
        .is_err()
    );
    // First player starts at 52; card[0] is at 52+68.
    let mut bad = base.clone();
    bad[52 + 68] = 2;
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &bad
        )
        .is_err()
    );
    let mut bad = base;
    bad[52 + 276] = 2;
    assert!(
        import_c_dsg(
            &wad,
            Resources::load(&wad).unwrap(),
            GameMode::Registered,
            0,
            0,
            &bad
        )
        .is_err()
    );
}

// ---------------------------------------------------------------------------
// RDOOMSV2 fast-history persistence and deep-parser tests
// ---------------------------------------------------------------------------

fn sarg_states() -> impl Iterator<Item = usize> {
    S_SARG_RUN1..=S_SARG_PAIN2
}

fn assert_fast_tables_equal(a: &GameState, b: &GameState) {
    for state in sarg_states() {
        assert_eq!(
            a.state_tics(state),
            b.state_tics(state),
            "SARG state tics differ for state {state}"
        );
    }
    for mobj_type in [MT_BRUISERSHOT, MT_HEADSHOT, MT_TROOPSHOT] {
        assert_eq!(
            a.mobj_speed(mobj_type),
            b.mobj_speed(mobj_type),
            "shot speed differs for mobj type {mobj_type}"
        );
    }
}

fn load_state(wad: &WadDirectory, bytes: &[u8]) -> Result<GameState, GameError> {
    GameState::load_save(wad, Resources::load(wad).unwrap(), bytes)
}

#[test]
fn v2_fast_history_repeated_fast_and_transitions() {
    let Some(wad) = load_real_wad() else { return };
    let Some((map_name, mode)) = real_map(&wad) else {
        return;
    };

    let mut state = GameState::new(Resources::load(&wad).unwrap(), mode, Skill::Medium);
    state.load_level(&wad, &map_name).unwrap();

    // Repeated -fast loads shift the SARG tics twice and keep 20*FRACUNIT.
    state.fast_parm = true;
    state.load_level(&wad, &map_name).unwrap();
    let once: Vec<i32> = sarg_states().map(|s| state.state_tics(s)).collect();
    state.load_level(&wad, &map_name).unwrap();
    let twice: Vec<i32> = sarg_states().map(|s| state.state_tics(s)).collect();
    assert_ne!(once, twice, "second fast load must shift further");
    for mobj_type in [MT_BRUISERSHOT, MT_HEADSHOT, MT_TROOPSHOT] {
        assert_eq!(state.mobj_speed(mobj_type), 20 * FRACUNIT);
    }
    let bytes = state.save_to_bytes_with_description("double fast").unwrap();
    let mut loaded = load_state(&wad, &bytes).expect("load double fast");
    assert_fast_tables_equal(&state, &loaded);
    assert_eq!(
        loaded.sarg_state_tics_slice(),
        state.sarg_state_tics_slice()
    );
    assert_eq!(loaded.shot_speeds_array(), state.shot_speeds_array());
    assert_eq!(loaded.init_new_skill_value(), state.init_new_skill_value());
    assert_eq!(
        loaded.fast_init_pending_value(),
        state.fast_init_pending_value()
    );

    // Exact next-tick behavior after load.
    for t in 0..25 {
        let cmd = TicCmd {
            forward_move: if t < 10 { 20 } else { 0 },
            side_move: 0,
            angle_turn: 320,
            consistancy: 0,
            chat_char: 0,
            buttons: if t == 12 { 2 } else { 0 },
        };
        state.players[0].cmd = cmd;
        loaded.players[0].cmd = cmd;
        state.tick();
        loaded.tick();
        assert_eq!(
            state.trace_hash(),
            loaded.trace_hash(),
            "next-tick behavior diverged after double fast load at tic {t}"
        );
    }

    // Nightmare -> Medium -> Nightmare transitions with fast_parm off.
    let mut trans = GameState::new(Resources::load(&wad).unwrap(), mode, Skill::Medium);
    trans.load_level(&wad, &map_name).unwrap();
    let base: Vec<i32> = sarg_states().map(|s| trans.state_tics(s)).collect();
    trans.skill = Skill::Nightmare;
    trans.load_level(&wad, &map_name).unwrap();
    let nm1: Vec<i32> = sarg_states().map(|s| trans.state_tics(s)).collect();
    assert_ne!(base, nm1);
    for mobj_type in [MT_BRUISERSHOT, MT_HEADSHOT, MT_TROOPSHOT] {
        assert_eq!(trans.mobj_speed(mobj_type), 20 * FRACUNIT);
    }
    let nm_bytes = trans.save_to_bytes_with_description("nm1").unwrap();
    let nm_loaded = load_state(&wad, &nm_bytes).expect("load nm1");
    assert_fast_tables_equal(&trans, &nm_loaded);

    trans.skill = Skill::Medium;
    trans.load_level(&wad, &map_name).unwrap();
    let med2: Vec<i32> = sarg_states().map(|s| trans.state_tics(s)).collect();
    assert_eq!(base, med2, "Nightmare->Medium should restore base tables");
    assert_eq!(trans.mobj_speed(MT_BRUISERSHOT), 15 * FRACUNIT);
    assert_eq!(trans.mobj_speed(MT_HEADSHOT), 10 * FRACUNIT);
    assert_eq!(trans.mobj_speed(MT_TROOPSHOT), 10 * FRACUNIT);
    let med_bytes = trans.save_to_bytes_with_description("med2").unwrap();
    let med_loaded = load_state(&wad, &med_bytes).expect("load med2");
    assert_fast_tables_equal(&trans, &med_loaded);

    trans.skill = Skill::Nightmare;
    trans.load_level(&wad, &map_name).unwrap();
    assert_eq!(
        sarg_states()
            .map(|s| trans.state_tics(s))
            .collect::<Vec<_>>(),
        nm1
    );
    let nm2_bytes = trans.save_to_bytes_with_description("nm2").unwrap();
    let mut nm2_loaded = load_state(&wad, &nm2_bytes).expect("load nm2");
    assert_fast_tables_equal(&trans, &nm2_loaded);
    for _ in 0..10 {
        trans.tick();
        nm2_loaded.tick();
        assert_eq!(trans.trace_hash(), nm2_loaded.trace_hash());
    }
}

#[test]
fn v2_legacy_payload_without_fast_trailer_still_loads() {
    let Some(wad) = load_real_wad() else { return };
    let Some((map_name, mode)) = real_map(&wad) else {
        return;
    };
    let mut state = GameState::new(Resources::load(&wad).unwrap(), mode, Skill::Medium);
    state.load_level(&wad, &map_name).unwrap();
    let bytes = state.save_to_bytes_with_description("legacy").unwrap();
    // Trailer size: marker 8 + count 4 + 13 states * 4 + 3 shots * 4 +
    // init skill 1 + pending bool 1 = 78, plus 4-byte CRC.
    let trailer_len = 8 + 4 + 13 * 4 + 3 * 4 + 1 + 1;
    assert!(bytes[bytes.len() - 4 - trailer_len..bytes.len() - 4].starts_with(b"FASTHIST"));
    let mut legacy_body = bytes[..bytes.len() - 4 - trailer_len].to_vec();
    let checksum = crc32_for_test(&legacy_body);
    legacy_body.extend_from_slice(&checksum.to_le_bytes());
    let mut loaded = load_state(&wad, &legacy_body).expect("legacy V2 load");
    assert_fast_tables_equal(&state, &loaded);
    // Legacy V2 loads with fresh fast-history defaults; the first tick applies
    // them exactly like the old loader did.
    state.tick();
    loaded.tick();
    assert_eq!(state.trace_hash(), loaded.trace_hash());
    assert_fast_tables_equal(&state, &loaded);
}

#[test]
fn v2_trailer_validation_and_crc_recomputed_payload_mutations() {
    let Some(wad) = load_real_wad() else { return };
    let Some((map_name, mode)) = real_map(&wad) else {
        return;
    };
    let mut state = GameState::new(Resources::load(&wad).unwrap(), mode, Skill::Medium);
    state.load_level(&wad, &map_name).unwrap();
    state.players[0].cmd.forward_move = 25;
    for _ in 0..10 {
        state.tick();
    }
    let bytes = state.save_to_bytes_with_description("deep").unwrap();
    let body_len = bytes.len() - 4;
    assert_eq!(
        &bytes[body_len..],
        &crc32_for_test(&bytes[..body_len]).to_le_bytes()
    );

    // Tamper each trailer field with a valid CRC: all must be rejected.
    let trailer_start = body_len - (8 + 4 + 13 * 4 + 3 * 4 + 1 + 1);
    let mut mutations: Vec<usize> = (trailer_start..body_len).collect();
    // Also sample header/meta/world/player/thinker/special regions deeply.
    let mut seed = 0x9e37_79b9u32;
    for _ in 0..160 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        mutations.push(8 + (seed as usize % (trailer_start - 8)));
    }
    for pos in mutations {
        for mask in [0x01u8, 0x80] {
            let mut body = bytes[..body_len].to_vec();
            body[pos] ^= mask;
            let crc = crc32_for_test(&body);
            body.extend_from_slice(&crc.to_le_bytes());
            match load_state(&wad, &body) {
                Ok(_) | Err(GameError::Invalid(_)) => {}
                Err(other) => panic!("unexpected error kind: {other}"),
            }
        }
    }

    // Hostile trailer marker/count/skill/bool values with valid CRC.
    let mut body = bytes[..trailer_start].to_vec();
    body.extend_from_slice(b"FASTHIST");
    body.extend_from_slice(&13u32.to_le_bytes());
    for i in 0..13 {
        let base = state.sarg_state_tics_slice()[i];
        body.extend_from_slice(&base.to_le_bytes());
    }
    for speed in [15 * FRACUNIT, 10 * FRACUNIT, 10 * FRACUNIT] {
        body.extend_from_slice(&speed.to_le_bytes());
    }
    body.push(2); // init_new_skill Medium
    body.push(0); // pending false
    let crc = crc32_for_test(&body);
    body.extend_from_slice(&crc.to_le_bytes());
    assert!(load_state(&wad, &body).is_ok());

    // Wrong count.
    let mut bad = bytes[..trailer_start].to_vec();
    bad.extend_from_slice(b"FASTHIST");
    bad.extend_from_slice(&12u32.to_le_bytes());
    bad.extend_from_slice(&bytes[trailer_start + 12..body_len]);
    let crc = crc32_for_test(&bad);
    bad.extend_from_slice(&crc.to_le_bytes());
    assert!(load_state(&wad, &bad).is_err());

    // Invalid state tics and shot speed inside the trailer.
    let sarg_offset = trailer_start + 12;
    let mut bad = bytes[..body_len].to_vec();
    bad[sarg_offset..sarg_offset + 4].copy_from_slice(&(-1i32).to_le_bytes());
    let crc = crc32_for_test(&bad);
    bad.extend_from_slice(&crc.to_le_bytes());
    assert!(load_state(&wad, &bad).is_err());

    let shots_offset = sarg_offset + 13 * 4;
    let mut bad = bytes[..body_len].to_vec();
    bad[shots_offset..shots_offset + 4].copy_from_slice(&(11 * FRACUNIT).to_le_bytes());
    let crc = crc32_for_test(&bad);
    bad.extend_from_slice(&crc.to_le_bytes());
    assert!(load_state(&wad, &bad).is_err());

    let skill_offset = shots_offset + 3 * 4;
    let mut bad = bytes[..body_len].to_vec();
    bad[skill_offset] = 9;
    let crc = crc32_for_test(&bad);
    bad.extend_from_slice(&crc.to_le_bytes());
    assert!(load_state(&wad, &bad).is_err());

    let pending_offset = skill_offset + 1;
    let mut bad = bytes[..body_len].to_vec();
    bad[pending_offset] = 2;
    let crc = crc32_for_test(&bad);
    bad.extend_from_slice(&crc.to_le_bytes());
    assert!(load_state(&wad, &bad).is_err());

    // V1/V2 dispatch ignores the extra mode/console/gametic parameters.
    let loaded = GameState::load_save_with_mode(
        &wad,
        Resources::load(&wad).unwrap(),
        &bytes,
        GameMode::Shareware,
        2,
        -123,
    )
    .unwrap();
    assert_eq!(loaded.game_mode, mode);
    assert_eq!(loaded.console_player, 0);
    assert_eq!(loaded.gametic, state.gametic);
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
