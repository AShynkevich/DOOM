#!/usr/bin/env python3
"""Generate crates/doom-core/src/info.rs and sounds.rs from the C sources.

The C compiler evaluates the original initializers (macros, FRACUNIT
expressions, enum values, sfx link pointers) so the Rust tables are exact.
Requires a host C compiler; generated files are checked in.
"""

from __future__ import annotations

import json
import pathlib
import re
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
C_DIR = ROOT / "linuxdoom-1.10"
OUT_DIR = ROOT / "crates" / "doom-core" / "src"


def strip_comments(text: str) -> str:
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    text = re.sub(r"//[^\n]*", "", text)
    return text


def parse_enum(text: str, typedef_name: str) -> list[tuple[str, int]]:
    match = re.search(
        r"typedef\s+enum\s*\{([^{}]*)\}\s*" + re.escape(typedef_name) + r"\s*;",
        strip_comments(text),
        re.S,
    )
    if not match:
        raise SystemExit(f"enum {typedef_name} not found")
    body = match.group(1)
    result: list[tuple[str, int]] = []
    next_value = 0
    for part in body.split(","):
        part = part.strip()
        if not part:
            continue
        if "=" in part:
            name, expr = part.split("=", 1)
            name = name.strip()
            expr = expr.strip()
            try:
                value = int(expr, 0)
            except ValueError:
                # Simple integer expressions in these headers (e.g. shifts).
                if not re.fullmatch(r"[0-9a-fA-FxX\s()<>|&+\-*]+", expr):
                    raise SystemExit(f"unsupported enum expression: {name} = {expr}")
                value = int(eval(expr, {"__builtins__": {}}, {}))
        else:
            name = part
            value = next_value
        result.append((name, value))
        next_value = value + 1
    return result


def rust_str(value: str) -> str:
    # JSON string escaping is compatible with Rust for the ASCII names here.
    return json.dumps(value)


def rust_ident(name: str) -> str:
    return name


def emit_constants(lines: list[str], name: str, value: int) -> None:
    lines.append(f"pub const {name}: usize = {value};")


def main() -> int:
    info_c = (C_DIR / "info.c").read_text()
    info_h = (C_DIR / "info.h").read_text()
    p_mobj_h = (C_DIR / "p_mobj.h").read_text()
    sounds_c = (C_DIR / "sounds.c").read_text()
    sounds_h = (C_DIR / "sounds.h").read_text()

    sprites = parse_enum(info_h, "spritenum_t")
    states_enum = parse_enum(info_h, "statenum_t")
    mobjtypes = parse_enum(info_h, "mobjtype_t")
    mobjflags = parse_enum(p_mobj_h, "mobjflag_t")
    sfx_enum = parse_enum(sounds_h, "sfxenum_t")
    music_enum = parse_enum(sounds_h, "musicenum_t")

    actions = re.findall(r"^void\s+(A_\w+)\s*\(", info_c, re.M)
    if not actions:
        raise SystemExit("no action prototypes found in info.c")

    with tempfile.TemporaryDirectory() as tmp_name:
        tmp = pathlib.Path(tmp_name)
        stub = ["/* auto-generated stubs for table dump */"]
        for action in actions:
            stub.append(f"void {action}() {{}}")
        (tmp / "stub.c").write_text("\n".join(stub) + "\n")

        action_entries = []
        for action in actions:
            action_entries.append(
                f'    {{ .act = {{ .acp1 = (actionf_p1){action} }}, .name = "{action[2:]}" }}'
            )
        action_protos = "\n".join(f"void {action}();" for action in actions)
        action_table = (
            '#include "d_think.h"\n'
            + action_protos
            + "\ntypedef struct { actionf_t act; const char* name; } actentry_t;\n"
            "const actentry_t action_table[] = {\n"
            + ",\n".join(action_entries)
            + "\n};\n"
            "const int action_table_len = sizeof(action_table)/sizeof(action_table[0]);\n"
        )
        (tmp / "actions.c").write_text(action_table)

        dumper = r"""
#include <stdio.h>
#include <string.h>
#include "info.h"
#include "sounds.h"
#include "p_mobj.h"

typedef struct { actionf_t act; const char* name; } actentry_t;
extern const actentry_t action_table[];
extern const int action_table_len;
extern state_t states[];
extern mobjinfo_t mobjinfo[];
extern char *sprnames[];
extern sfxinfo_t S_sfx[];
extern musicinfo_t S_music[];

static const char* action_name(actionf_t act) {
    if (act.acp1 == NULL) return "NONE";
    for (int i = 0; i < action_table_len; i++) {
        if (act.acp1 == action_table[i].act.acp1) return action_table[i].name;
    }
    return "UNKNOWN";
}

int main(void) {
    printf("STATES %d\n", NUMSTATES);
    for (int i = 0; i < NUMSTATES; i++) {
        state_t *s = &states[i];
        printf("STATE %d %ld %ld %s %d %ld %ld\n",
               (int)s->sprite, s->frame, s->tics, action_name(s->action),
               (int)s->nextstate, s->misc1, s->misc2);
    }
    printf("SPRITES %d\n", NUMSPRITES);
    for (int i = 0; i < NUMSPRITES; i++) {
        printf("SPRITE %s\n", sprnames[i]);
    }
    printf("MOBJS %d\n", NUMMOBJTYPES);
    for (int i = 0; i < NUMMOBJTYPES; i++) {
        mobjinfo_t *m = &mobjinfo[i];
        printf("MOBJ %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %d %u %d\n",
               m->doomednum, m->spawnstate, m->spawnhealth, m->seestate,
               m->seesound, m->reactiontime, m->attacksound, m->painstate,
               m->painchance, m->painsound, m->meleestate, m->missilestate,
               m->deathstate, m->xdeathstate, m->deathsound, m->speed,
               m->radius, m->height, m->mass, m->damage, m->activesound,
               (unsigned)m->flags, m->raisestate);
    }
    printf("SFX %d\n", NUMSFX);
    for (int i = 0; i < NUMSFX; i++) {
        sfxinfo_t *s = &S_sfx[i];
        printf("SFXLINE %d %d %ld %d %d %d %d %s\n",
               s->singularity, s->priority,
               s->link ? (long)(s->link - S_sfx) : -1L,
               s->pitch, s->volume, s->usefulness, s->lumpnum,
               s->name ? s->name : "");
    }
    printf("MUSIC %d\n", NUMMUSIC);
    for (int i = 0; i < NUMMUSIC; i++) {
        musicinfo_t *m = &S_music[i];
        printf("MUSICLINE %d %s\n", m->lumpnum, m->name ? m->name : "");
    }
    return 0;
}
"""
        (tmp / "dumper.c").write_text(dumper)

        cc = "cc"
        base_cmd = [cc, "-std=gnu11", "-w", f"-I{C_DIR}"]
        objects = []
        for source, obj in [
            (C_DIR / "info.c", "info.o"),
            (C_DIR / "sounds.c", "sounds.o"),
            (tmp / "stub.c", "stub.o"),
            (tmp / "actions.c", "actions.o"),
            (tmp / "dumper.c", "dumper.o"),
        ]:
            target = tmp / obj
            subprocess.run(base_cmd + ["-c", str(source), "-o", str(target)], check=True)
            objects.append(str(target))
        exe = tmp / "dumper"
        subprocess.run([cc] + objects + ["-o", str(exe)], check=True)
        output = subprocess.run([str(exe)], check=True, capture_output=True, text=True).stdout

    # Parse dump.
    state_rows: list[tuple] = []
    sprite_names: list[str] = []
    mobj_rows: list[tuple] = []
    sfx_rows: list[tuple] = []
    music_rows: list[tuple] = []
    section = None
    for line in output.splitlines():
        parts = line.split(" ", 1)
        tag = parts[0]
        rest = parts[1] if len(parts) > 1 else ""
        if tag == "STATES":
            section = "states"
            if int(rest) != len(states_enum) - 1:
                raise SystemExit("NUMSTATES mismatch vs header")
        elif tag == "SPRITES":
            section = "sprites"
            if int(rest) != len(sprites) - 1:
                raise SystemExit("NUMSPRITES mismatch vs header")
        elif tag == "MOBJS":
            section = "mobjs"
            if int(rest) != len(mobjtypes) - 1:
                raise SystemExit("NUMMOBJTYPES mismatch vs header")
        elif tag == "SFX":
            section = "sfx"
            if int(rest) != len(sfx_enum) - 1:
                raise SystemExit("NUMSFX mismatch vs header")
        elif tag == "MUSIC":
            section = "music"
            if int(rest) != len(music_enum) - 1:
                raise SystemExit("NUMMUSIC mismatch vs header")
        elif tag == "STATE":
            state_rows.append(rest.split(" "))
        elif tag == "SPRITE":
            sprite_names.append(rest)
        elif tag == "MOBJ":
            mobj_rows.append(tuple(int(x) for x in rest.split(" ")))
        elif tag == "SFXLINE":
            fields = rest.split(" ", 7)
            sfx_rows.append(
                (
                    int(fields[0]),
                    int(fields[1]),
                    int(fields[2]),
                    int(fields[3]),
                    int(fields[4]),
                    int(fields[5]),
                    int(fields[6]),
                    fields[7] if len(fields) > 7 else "",
                )
            )
        elif tag == "MUSICLINE":
            lump, name = rest.split(" ", 1)
            music_rows.append((int(lump), name))

    if "UNKNOWN" in [row[3] for row in state_rows]:
        raise SystemExit("unknown action function pointer in states table")
    if not state_rows or not mobj_rows or not sfx_rows or not music_rows:
        raise SystemExit("incomplete dump")

    # ---- info.rs ----
    lines: list[str] = [
        "// @generated by tools/codegen/gen_game_data.py from linuxdoom-1.10/info.c,",
        "// info.h, sounds.h and p_mobj.h. Do not hand-edit.",
        "// SPDX-License-Identifier: GPL-2.0-only",
        "",
        "//! Static sprite, state, mobj and flag tables.",
        "",
        "pub type SpriteId = usize;",
        "pub type StateId = usize;",
        "pub type MobjTypeId = usize;",
        "",
    ]
    for name, value in sprites:
        if name == "NUMSPRITES":
            lines.append(f"pub const NUMSPRITES: usize = {value};")
        else:
            lines.append(f"pub const {name}: SpriteId = {value};")
    lines.append("")
    for name, value in states_enum:
        if name == "NUMSTATES":
            lines.append(f"pub const NUMSTATES: usize = {value};")
        else:
            lines.append(f"pub const {name}: StateId = {value};")
    lines.append("")
    for name, value in mobjtypes:
        if name == "NUMMOBJTYPES":
            lines.append(f"pub const NUMMOBJTYPES: usize = {value};")
        else:
            lines.append(f"pub const {name}: MobjTypeId = {value};")
    lines.append("")
    for name, value in mobjflags:
        lines.append(f"pub const {name}: u32 = {value};")
    lines.append("")
    lines.extend(
        [
            "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
            "pub enum Action {",
            "    None,",
        ]
    )
    for action in actions:
        lines.append(f"    {action[2:]},")
    lines.extend(["}", ""])
    lines.extend(
        [
            "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
            "pub struct State {",
            "    pub sprite: SpriteId,",
            "    pub frame: i32,",
            "    pub tics: i32,",
            "    pub action: Action,",
            "    pub next_state: StateId,",
            "    pub misc1: i32,",
            "    pub misc2: i32,",
            "}",
            "",
            "pub static STATES: [State; NUMSTATES] = [",
        ]
    )
    for row in state_rows:
        sprite = int(row[0])
        frame = int(row[1])
        tics = int(row[2])
        action = row[3]
        action_variant = "None" if action == "NONE" else action
        next_state = int(row[4])
        misc1 = int(row[5])
        misc2 = int(row[6])
        lines.append(
            f"    State {{ sprite: {sprite}, frame: {frame}, tics: {tics}, "
            f"action: Action::{action_variant}, next_state: {next_state}, "
            f"misc1: {misc1}, misc2: {misc2} }},"
        )
    lines.append("];")
    lines.append("")
    lines.append(
        "pub static SPR_NAMES: [&str; NUMSPRITES] = ["
    )
    for name in sprite_names:
        lines.append(f"    {rust_str(name)},")
    lines.append("];")
    lines.append("")
    lines.extend(
        [
            "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
            "pub struct MobjInfo {",
            "    pub doomed_num: i32,",
            "    pub spawn_state: StateId,",
            "    pub spawn_health: i32,",
            "    pub see_state: StateId,",
            "    pub see_sound: usize,",
            "    pub reaction_time: i32,",
            "    pub attack_sound: usize,",
            "    pub pain_state: StateId,",
            "    pub pain_chance: i32,",
            "    pub pain_sound: usize,",
            "    pub melee_state: StateId,",
            "    pub missile_state: StateId,",
            "    pub death_state: StateId,",
            "    pub xdeath_state: StateId,",
            "    pub death_sound: usize,",
            "    pub speed: i32,",
            "    pub radius: i32,",
            "    pub height: i32,",
            "    pub mass: i32,",
            "    pub damage: i32,",
            "    pub active_sound: usize,",
            "    pub flags: u32,",
            "    pub raise_state: StateId,",
            "}",
            "",
            "pub static MOBJ_INFO: [MobjInfo; NUMMOBJTYPES] = [",
        ]
    )
    for row in mobj_rows:
        (
            doomed_num,
            spawn_state,
            spawn_health,
            see_state,
            see_sound,
            reaction_time,
            attack_sound,
            pain_state,
            pain_chance,
            pain_sound,
            melee_state,
            missile_state,
            death_state,
            xdeath_state,
            death_sound,
            speed,
            radius,
            height,
            mass,
            damage,
            active_sound,
            flags,
            raise_state,
        ) = row
        lines.append(
            f"    MobjInfo {{ doomed_num: {doomed_num}, spawn_state: {spawn_state}, "
            f"spawn_health: {spawn_health}, see_state: {see_state}, "
            f"see_sound: {see_sound}, reaction_time: {reaction_time}, "
            f"attack_sound: {attack_sound}, pain_state: {pain_state}, "
            f"pain_chance: {pain_chance}, pain_sound: {pain_sound}, "
            f"melee_state: {melee_state}, missile_state: {missile_state}, "
            f"death_state: {death_state}, xdeath_state: {xdeath_state}, "
            f"death_sound: {death_sound}, speed: {speed}, radius: {radius}, "
            f"height: {height}, mass: {mass}, damage: {damage}, "
            f"active_sound: {active_sound}, flags: {flags}u32, "
            f"raise_state: {raise_state} }},"
        )
    lines.append("];")
    lines.append("")
    (OUT_DIR / "info.rs").write_text("\n".join(lines))

    # ---- sounds.rs ----
    slines: list[str] = [
        "// @generated by tools/codegen/gen_game_data.py from linuxdoom-1.10/sounds.c",
        "// and sounds.h. Do not hand-edit.",
        "// SPDX-License-Identifier: GPL-2.0-only",
        "",
        "//! Static sound and music definitions (`sounds.c`).",
        "",
        "pub type SfxId = usize;",
        "pub type MusicId = usize;",
        "",
    ]
    for name, value in sfx_enum:
        const_name = name.upper()
        if const_name == "NUMSFX":
            slines.append(f"pub const NUMSFX: usize = {value};")
        else:
            slines.append(f"pub const {const_name}: SfxId = {value};")
    slines.append("")
    for name, value in music_enum:
        const_name = name.upper()
        if const_name == "NUMMUSIC":
            slines.append(f"pub const NUMMUSIC: usize = {value};")
        else:
            slines.append(f"pub const {const_name}: MusicId = {value};")
    slines.extend(
        [
            "",
            "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
            "pub struct SfxInfo {",
            "    pub name: &'static str,",
            "    pub singularity: bool,",
            "    pub priority: i32,",
            "    pub link: Option<SfxId>,",
            "    pub pitch: i32,",
            "    pub volume: i32,",
            "    pub usefulness: i32,",
            "    pub lumpnum: i32,",
            "}",
            "",
            "pub static SFX_INFO: [SfxInfo; NUMSFX] = [",
        ]
    )
    for singularity, priority, link, pitch, volume, usefulness, lumpnum, name in sfx_rows:
        link_expr = "None" if link < 0 else f"Some({link})"
        slines.append(
            f"    SfxInfo {{ name: {rust_str(name)}, singularity: "
            f"{'true' if singularity else 'false'}, priority: {priority}, "
            f"link: {link_expr}, pitch: {pitch}, volume: {volume}, "
            f"usefulness: {usefulness}, lumpnum: {lumpnum} }},"
        )
    slines.extend(
        [
            "];",
            "",
            "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
            "pub struct MusicInfo {",
            "    pub name: &'static str,",
            "    pub lumpnum: i32,",
            "}",
            "",
            "pub static MUSIC_INFO: [MusicInfo; NUMMUSIC] = [",
        ]
    )
    for lumpnum, name in music_rows:
        slines.append(
            f"    MusicInfo {{ name: {rust_str(name)}, lumpnum: {lumpnum} }},"
        )
    slines.append("];")
    slines.append("")
    (OUT_DIR / "sounds.rs").write_text("\n".join(slines))

    print(f"wrote {OUT_DIR / 'info.rs'} and {OUT_DIR / 'sounds.rs'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
