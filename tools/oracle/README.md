# C oracle (Docker) and Rust comparison harness

This directory contains the reproducible headless build of the original Linux
Doom 1.10 C sources (`linuxdoom-1.10/`) and a per-tic trace comparison against
the Rust port.

**Nothing outside `tools/oracle/` is modified.** The C tree is copied inside
the Docker image and patched there (`patches/oracle.patch`); the original
`linuxdoom-1.10/` files and Rust crates are untouched.

## Layout

```text
tools/oracle/
  Dockerfile                  Debian bookworm + 32-bit i686 cross toolchain + qemu-user
  build.sh                    copies/patch sources inside image, builds static i386 oracle
  run_demo.sh                 extracts demos from WAD, runs -timedemo -nodraw for each demo
  oracle.sh                   host-side convenience wrapper (build/run/rust-trace/compare/audio-golden)
  extract_demos.py            extracts DEMO1..DEMO3 raw lumps to demo1.lmp...
  compare_traces.py           per-field C vs Rust trace comparator
  overlay/
    i_video_headless.c        no-X11 replacement for i_video.c
    i_sound_headless.c        no-sndserver//dev/dsp replacement for i_sound.c
    oracle_trace.c/.h         deterministic per-tic trace hooks + M3 renderer frame hashes/dumps
  audio_harness.c             deterministic sndserv mixer golden-buffer harness
  patches/oracle.patch        minimal patches applied to the copied C tree in the image
  rust-trace/                 small external helper using existing public Rust engine API
  out/                        generated traces/logs/frame dumps (gitignored)
```

The oracle is built as a **32-bit i386** static binary with
`i686-linux-gnu-gcc` and executed with `qemu-i386` inside the container. This
keeps the original 32-bit assumptions (e.g. `m_misc.c` storing string pointers
through `int`) without requiring 32-bit binfmt support on the host. The image
is multi-arch: it builds natively on arm64 (`debian:bookworm-slim` + cross
toolchain) and also works on amd64 Docker hosts.

## Exact commands

From the repository root:

```sh
# 1. Build the Docker image and the 32-bit C oracle
./tools/oracle/oracle.sh build
# equivalently:
# docker build -f tools/oracle/Dockerfile -t doom-oracle .

# 2. Run C oracle demo playback (DEMO1-3 by default)
./tools/oracle/oracle.sh run
# selected demos:
./tools/oracle/oracle.sh run demo1

# 3. Emit per-tic traces from the Rust engine (external helper, no crate edits)
./tools/oracle/oracle.sh rust-trace

# 4. Compare C vs Rust traces field-by-field
./tools/oracle/oracle.sh compare
# 5. Regenerate the M4 sndserv golden mixer PCM fixture
./tools/oracle/oracle.sh audio-golden
# or all trace steps:
./tools/oracle/oracle.sh all

# Use a WAD outside testdata/wads/ (or when only lowercase doom.wad exists):
WAD=/path/to/DOOM.WAD ./tools/oracle/oracle.sh all
```

`oracle.sh` resolves the host WAD as `$WAD` if set, otherwise
`testdata/wads/DOOM.WAD`, then `testdata/wads/doom.wad`; it fails with a clear
message if none exists. The selected file is bind-mounted into the container as
`/wads/DOOM.WAD`, so either host filename works. `all` checks for the WAD before
building the image. `build` does not need a WAD.

Raw Docker invocation if preferred:

```sh
mkdir -p tools/oracle/out
docker run --rm \
  -v "$PWD/testdata/wads:/wads:ro" \
  -v "$PWD/tools/oracle/out:/out" \
  doom-oracle demo1 demo2 demo3
```

`run_demo.sh` accepts `/wads/DOOM.WAD` (preferred) or `/wads/doom.wad` (and a
container-side `WAD` env override), copies the selected file to
`/work/doom.wad` (the C `IdentifyVersion` probe is lowercase/case-sensitive on
Linux), and extracts `DEMO1..DEMO3` lumps to `/work/demo1.lmp..demo3.lmp`
before running:

```sh
cd /work
ORACLE_TRACE_FILE=/out/demo1.trace \
  qemu-i386 /oracle/build/doom-oracle -timedemo demo1 -nodraw
```

`-timedemo` sets `singletics` (no wall-clock dependency) and `-nodraw` skips
`D_Display` rendering. The demo end path in the original C calls
`I_Error("timed N gametics...")`, so the process exits 255; `run_demo.sh`
treats that as success when both the `timed ... gametics` message and trace
lines are present.

Generated files:

```text
tools/oracle/out/demo1.trace        C oracle trace (one line per tic)
tools/oracle/out/demo1.rust.trace   Rust trace (same format)
tools/oracle/out/demo1.log          C startup/timing log
```

Determinism check:

```sh
./tools/oracle/oracle.sh run
cp tools/oracle/out/demo1.trace /tmp/demo1.a
./tools/oracle/oracle.sh run
cmp /tmp/demo1.a tools/oracle/out/demo1.trace   # byte-identical
```

## What the oracle harness patches in the image copy

`tools/oracle/patches/oracle.patch` contains only these changes:

- `p_tick.c`: call `oracle_reset_mobjs()` in `P_InitThinkers`; call
  `oracle_trace_tick()` at the end of `P_Ticker` (after `leveltime++`).
- `p_mobj.c`: call `oracle_note_spawn()` in `P_SpawnMobj` and
  `oracle_note_remove()` in `P_RemoveMobj` so spawn order and removed-mobj
  snapshots are preserved.
- `g_game.c`: accept demo format byte `109` (standard v1.9 IWAD DEMO1-3)
  in addition to `VERSION` 110; call `oracle_trace_init()` after demo load.
- `r_things.c`: bound `sprnames[]` scan to `NUMSPRITES` (this source tree's
  `sprnames[NUMSPRITES]` has no NULL sentinel; unbounded scan read past the
  array and segfaulted with the modern static link).
- `w_wad.c`: allocate 256 extra zero bytes after every cached lump. Original
  `R_DrawColumn`/`R_DrawMaskedColumn` occasionally read a few bytes past short
  patch columns (e.g. when `frac` is negative at a clipped post edge); the
  padding makes those legacy out-of-bounds reads deterministic zeros, matching
  the Rust renderer's zero-padded post buffers.

Platform files are replaced in the build copy only:

- `i_video.c` -> `overlay/i_video_headless.c` (no X11/XShm; no-op present)
- `i_sound.c` -> `overlay/i_sound_headless.c` (SNDSERV-compatible stub; keeps
  `I_GetSfxLumpNum` / `I_StartSound` / `I_SoundIsPlaying` behavior so
  `s_sound.c` still performs its deterministic `M_Random` calls)

Compiler flags: `-O2 -g -DNORMALUNIX -DLINUX -fno-strict-aliasing -fcommon
-fwrapv`, static i386 link with `-lm`.

## Trace format

Each non-comment line is `key=value` tokens (both C and Rust emitters use the
same order/format):

```text
tic=1 leveltime=1 rnd=0 prnd=195 kills=... items=... secrets=...
p0_state=0 p0_health=100 p0_armor=0 p0_ammo=50,0,0,0 p0_ready=1 p0_pending=10
p0_hasmo=1 p0_mx=... p0_my=... p0_mz=... p0_angle=... p0_mstate=...
p0_armortype=... p0_weapons=... p0_killcount=... p0_itemcount=... p0_secretcount=...
p0_ps0_state=... p0_ps0_tics=... p0_ps1_state=... p0_ps1_tics=... p0_powers=...
mobjs=257 active=257 hash=0x... hash_sim=0x... hash_players=0x...
hash_mobjs=0x... hash_world=0x... view=320x200+0+0
view_hash=0x... frame_hash=0x...
```

Hashes use the same FNV-1a 64-bit byte mixing as Rust's
`GameState::trace_hash()` (`crates/doom-engine/src/save.rs`):

- `hash`: exact Rust `trace_hash()` field list, including `rnd_index` and all
  4 player slots.
- `hash_sim`: canonical gameplay hash (`hash` minus `rnd_index`, skipping
  inactive player slots; keeps `prnd_index`, active players, all mobjs in
  spawn order, sectors/lines/sides).
- `hash_players`, `hash_mobjs`, `hash_world`: independent component hashes.
- `p0_*` is the console player summary for quick inspection.

Setting `ORACLE_TRACE_DUMP=1` on either side prints initial post-load state
(`DUMP init ...`) and the full static world (`DUMP sector/line/side ...`) to
stderr, which is useful for isolating the first differing field.

`compare_traces.py` checks every shared trace field: gameplay fields,
`hash_sim`, `hash_players`, `hash_mobjs`, `hash_world`, full `hash`, `rnd`,
and renderer fields when present. A `MATCH` verdict requires equal tic counts
and zero mismatches in every compared field. (In M2/M3 `hash`/`rnd` were
informational; M4 models the status-bar and sound `M_Random` stream.)

### Renderer-only fields (M3)

Each C oracle trace line also emits three renderer-only fields, computed after
the gameplay hashes for that tic (so gameplay values remain bit-identical to
M0–M2):

- `view=WxH+X+Y`: the active view window, i.e. `scaledviewwidth`,
  `viewheight`, `viewwindowx`, `viewwindowy`.
- `view_hash=0x%016llx`: FNV-1a 64-bit over the active view-window pixels in
  `screens[0]`: rows `viewwindowy..viewwindowy+viewheight-1`, columns
  `viewwindowx..viewwindowx+scaledviewwidth-1`, row-major top-to-bottom,
  left-to-right, one 8-bit palette-index byte per pixel, no palette
  conversion.
- `frame_hash=0x%016llx`: FNV-1a 64-bit over the entire 320x200 `screens[0]`
  buffer, row-major top-to-bottom left-to-right (64000 raw palette-index
  bytes).

The default oracle baseline is `screenblocks=11`, `detailLevel=0`:
`view=320x200+0+0`, fullscreen world view with no status bar, so
`view_hash == frame_hash`. `ORACLE_SCREENBLOCKS=10` selects the 320x168 world
viewport at `0,0` (`view=320x168+0+0`); the status-bar strip is not drawn by
the oracle world-frame renderer, so `frame_hash` includes those unrendered
rows while `view_hash` covers only the world window. Values 3..11 are
accepted; default is 11 (the original config default is 9, overridden here
only for the oracle render baseline).

`-nodraw` skips `D_Display`, which normally calls `R_ExecuteSetViewSize` on
its first frame. The oracle overlay therefore forces `R_SetViewSize` +
`R_ExecuteSetViewSize` at demo load (after `R_Init`/`V_Init`/`P_Init` have
initialized textures, flats, sprites, colormaps, translation tables and
`PLAYPAL` access), then calls `R_RenderPlayerView(&players[0])` once per demo
tic after `P_Ticker` has run (same point in the frame as `D_Display` would
render). This draws the full original C software world view: walls, flats,
sky, masked mid-textures, sprites and player psprites, including the engine's
`validcount` and `ML_MAPPED` renderer side effects, verified not to change any
gameplay trace field or `hash_sim` on DEMO1–3. It does not run `ST_Drawer`,
`HU_Drawer`, automap, menus, wipes, palette tinting (red/bonus/gold) or
`I_UpdateNoBlit`/`I_FinishUpdate`.

The Rust trace helper now emits the same `view`/`view_hash`/`frame_hash`
fields from the Rust software renderer, so `compare_traces.py` compares all
three on every tic (use `--require-renderer` in CI/scripts to fail if a helper
omits them). Full `hash` and `rnd` are compared by default too.

### Frame dumps for visual inspection

Set these environment variables when running the container (the `/out` volume
is already mounted; `ORACLE_FRAME_DIR` defaults to `/out`):

```sh
docker run --rm \
  -v "$PWD/testdata/wads:/wads:ro" \
  -v "$PWD/tools/oracle/out:/out" \
  -e ORACLE_DUMP_FRAME_TIC=1,60,300,1000 \
  -e ORACLE_DUMP_VIEW_TIC=1,60,300,1000 \
  doom-oracle demo1
```

- `ORACLE_DUMP_FRAME_TIC=<tic[,tic...]>` writes `frame_<tag>_<tic>.raw`
  (64000 bytes, 320x200 8-bit palette indices, row-major) and
  `frame_<tag>_<tic>.ppm` (24-bit P6 PPM via `PLAYPAL` palette 0, gamma 0).
- `ORACLE_DUMP_VIEW_TIC=<tic[,tic...]>` writes `view_<tag>_<tic>.raw` /
  `.ppm` cropped to the active view window (`scaledviewwidth x viewheight`).
- `<tag>` is the demo name from `defdemoname` (e.g. `demo1`), avoiding
  collisions when dumping sample tics from all demos into the shared `/out`.
- Dumps are debug-only and do not alter hashes or traces; raw frame bytes and
  traces are identical across repeated runs.

Sample 320x200 default-view hashes (`view=320x200+0+0`,
`view_hash == frame_hash`):

| Demo | Tic 1 | Tic 60 | Tic 300 | Tic 1000 |
|---|---|---|---|---|
| DEMO1 | `0x8a5ae2d68f889830` | `0x03a70ed3fa914462` | `0x108a5271f2de11e9` | `0x48b287ad89890a8b` |
| DEMO2 | `0x863fc3c5f40e952d` | `0x9b27027518bbf148` | `0xfa22a3858f056015` | `0x4be10807b3ff1ff0` |
| DEMO3 | `0xe43c53ba7edcf6ce` | `0xe5e00a30d8de4941` | `0x2dca79ef97295d26` | `0x0998760e86409274` |

Sample raw/PPM dumps for these tics currently live in `tools/oracle/out/`
(gitignored; regenerate with the command above).

## M4 audio mixer golden buffers

`audio_harness.c` is compiled into the Docker image as `/oracle/build/audio-harness`
and executed with `qemu-i386`. It includes `sndserv/soundsrv.c` directly
(renaming its `main`) and calls the original `initdata()`, `addsfx()` and
`mix()` with a deterministic synthetic padded sound bank, so no WAD or audio
device is needed. The harness emits 12 blocks of raw little-endian interleaved
stereo signed-16-bit PCM (11,025 Hz, 512 frames/block = 24,576 bytes) covering
overlapping channels, pan/volume/pitch extremes, duplicate `sfx_pistol`
replacement, oldest-channel preemption, decay/padding and later slot reuse.

Regenerate and check (use `shasum -a 256` on macOS or `sha256sum` on Linux;
`oracle.sh audio-golden` selects whichever tool is available and prints the
digest):

```sh
./tools/oracle/oracle.sh audio-golden
shasum -a 256 tests/golden/audio_mixer.pcm    # macOS
sha256sum tests/golden/audio_mixer.pcm        # Linux
# expected: 570ece2d3978831dec26ca5831325b672e523c1ebd79b74f2a05454ed7626cde
```

`audio-golden` writes the harness output to a temporary file in
`tests/golden/` and atomically moves it over `audio_mixer.pcm` only after the
Docker/qemu harness succeeds and produces a non-empty file. If the harness
fails (for example Docker is unavailable), the existing fixture is left
untouched. The expected fixture size is 24,576 bytes (12 × 512 stereo i16
frames) and the digest above is checked by the command output.

`crates/doom-engine/src/sound.rs` (`mixer_matches_sndserv_golden_buffers`)
replays the same command schedule and synthetic clip data through the Rust
`SoundMixer` and asserts byte-identical PCM against `tests/golden/audio_mixer.pcm`.
The fixture contains only derived PCM generated from synthetic data (no WAD or
DS lump bytes). `audio-golden` is a separate command from `all` because the
mixer is independent of the demo trace pipeline.

## Results (DOOM.WAD registered, 2026-12-30)

C oracle playback succeeds headlessly for all three demos and
`./tools/oracle/oracle.sh compare` reports **MATCH** for DEMO1–DEMO3:

| Demo | Map | Tics (C/Rust) | Final `hash_sim` (C = Rust) | Final `hash` (C = Rust, golden) | Final `rnd` |
|---|---|---:|---|---|---:|
| DEMO1 | E1M5 | 1710 / 1710 | `0xb551c72e54736cb6` | `0x4b3424fda1ec42ae` | 206 |
| DEMO2 | E2M2 | 2347 / 2347 | `0x481ac49574103425` | `0xc1e95937b67991fd` | 18 |
| DEMO3 | E3M5 | 3863 / 3863 | `0xb6a99b8c285a1680` | `0x829c1bfc682628d7` | 37 |

Every compared gameplay field matches on every tic, including player
state/position/angle/health/armor/ammo/weapons/powers, both psprites
(state + tics), all mobjs, active count, spawn-order hash, player/hash/mobj/
world component hashes, canonical `hash_sim`, full `hash`, and the `M_Random`
cursor `rnd`. Rust's golden hashes in `tests/golden/doom_demos.txt` now equal
the C final `hash` values above.

**M3 software renderer parity:** `view`, `view_hash`, and `frame_hash` also
match on all **7,920 frames** (DEMO1 1710 + DEMO2 2347 + DEMO3 3863 tics)
between the 32-bit C oracle and Rust `doom-engine::render::Renderer` at the
320x200 default baseline (`screenblocks=11`, detail 0, full 320x200 view). This
covers walls/textures, flats, sky, masked midtextures, sprites, shadow/fuzz,
translation, invulnerability colormap, psprites and death lowering. Sample
hashes are in `tests/golden/render_frames.txt`; `tests/render.rs` checks those
sample tics plus high-res/widescreen framing. The C oracle frame hash covers
the world renderer only (no HUD/status bar/menu/wipe/automap/palette tinting);
those UI layers are verified separately in Rust tests/manual smoke tests.

**M4 sound/RNG parity:** Rust now models the status-bar `ST_Ticker` `M_Random`
call and every gameplay `S_StartSoundAtVolume` pitch perturbation, so `rnd`
and full `hash` match the C oracle on all 7,920 demo tics. `hash_sim` remains
the gameplay-only component hash; Rust golden hashes in
`tests/golden/doom_demos.txt` match the Rust trace helper and C full `hash`
exactly.

Parity bugs found and fixed while cross-checking against the C oracle:

- Blockmap sector bounds indexed `BOXLEFT`/`BOXRIGHT` in the wrong order, so
  `P_ChangeSector` missed things and crush/pickup timing drifted.
- Sector-special setup now clears `sector.special` like C and consumes the
  `P_Random()` calls in light/strobe spawning.
- `T_MovePlane`/`P_ChangeSector` semantics ported: height clipping,
  `crushed` vs `pastdest`, blocking/reverting moves, gibs/dropped-item
  crushing, blood spray RNG calls, and crusher speed changes.
- Doors: exact types/speeds/top/bottom/wait/close30/reopen-on-crushed
  behavior; blazed doors use `VDOORSPEED * 4`; `P_DropWeapon` on player death.
- Plats: fixed enum values, speeds (`PLATSPEED/2`, `*4`, `*8`), wait counts
  (`35 * PLATWAIT`), `raiseAndChange` floorpic/special handling, and exact
  `T_PlatRaise` state machine.
- Ceilings: exact `EV_DoCeiling` parameters and `T_MoveCeiling` state machine.
- Teleports: back-side rejection, missile rejection, `P_TeleportMove`,
  fog spawn order/positions, viewz/reactiontime updates, and RNG.
- Switch textures: corrected which specials restore/use-again per C
  `P_ChangeSector`/`P_UseSpecialLine` rules.
- `P_PathTraverse` now stops intercepts past `FRACUNIT` (`maxfrac`), fixing
  melee/hitscan hits beyond weapon range (e.g. fist at ~74 units).
- Exotic AI action details: `A_BruisAttack` does not call `A_FaceTarget` (C
  quirk); VileChase raise/attack/fire and boss/brain hooks ported closer to C.
- Player death now lowers psprites via `P_DropWeapon`; trace output includes
  psprites, powers, armor, weapons, and kill/item/secret counts.

Traces are byte-for-byte identical across repeated C oracle runs, and Rust
trace output matches the golden demo playback path.

## Scope and limitations

- The renderer trace covers the world view only (`R_RenderPlayerView`) at
  320×200: no status bar/HUD/menus/automap/wipe/intermission rendering, no
  damage or item palette shifts, and PPM dumps use base `PLAYPAL` palette 0.
  The default oracle view is `screenblocks=11` fullscreen (`320x200+0+0`);
  `ORACLE_SCREENBLOCKS=10` renders the `320x168+0+0` world viewport without
  its status-bar strip. UI layers, high-resolution modes, widescreen framing,
  interpolation, and automap output are verified by Rust golden/unit tests
  and the manual checklist (`doc/manual-checks.md`), not by C frame hashes.
- Registered IWAD required: the oracle probes `/wads/DOOM.WAD` (then
  `/wads/doom.wad`) inside the container. Place the registered file as
  `testdata/wads/DOOM.WAD` (preferred) or lowercase `doom.wad`, or pass
  `WAD=/path/to/DOOM.WAD` to `oracle.sh`. DEMO1–3 are extracted from that WAD;
  the golden hashes in this document and `tests/golden/` were captured with
  registered `DOOM.WAD`. No WAD or demo files are committed.
- The C oracle models the status-bar and sound `M_Random` streams and matches
  full `hash`/`rnd` for DEMO1–3; the port plays sound effects through
  in-process cpal while Linux Doom's music backend remains a dummy
  state/no-output stub as in the C reference. UI/intermission/finale/wipe
  parity (including exact wipe `M_Random`, switch sound-origin quirk, cast
  attack-sound table, and fast-history save persistence) is covered by the
  Rust test suite.
- Exotic AI actions and obscure `p_spec`/edge cases outside DEMO1–3 coverage
  (BossBrain/spawn cubes, Vile interactions, etc.) were completed in M5 and
  are covered by Rust synthetic parity/unit tests
  (`crates/doom-engine/tests/parity_m5.rs` and engine tests); the C oracle
  trace remains the canonical DEMO1–3 check.
- Multiplayer, save import, and high-resolution rendering are not part of the
  C oracle harness; they are verified by the workspace tests (`netgame.rs`,
  `demo_save.rs`, `render.rs`) and manual checks. The commands listed above
  are the complete oracle interface; no additional oracle harnesses are
  needed for the M7 release gates.
- Xvfb/real X11 is not used: original `i_video.c` needs 8-bit PseudoColor Xvfb
  plus obsolete `errnos.h`/XShm headers, so headless platform stubs are used
  instead.
- The C originals are patched only inside the Docker image copy for the
  documented demo-version/`sprnames`/trace-hook reasons; `linuxdoom-1.10/`
  remains untouched.
