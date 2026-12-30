# Rust Port Plan

Status: active implementation (M0–M2 complete; M3 next). Target: a Rust
implementation of Linux Doom 1.10 with gameplay, rendering, demo, and WAD
behavior compatible with the original C release, plus a modern cross-platform
layer for Linux, macOS, and Windows and smooth presentation on displays up to
120 Hz.

The C sources stay in `linuxdoom-1.10/` as the executable specification until
the Rust port reaches parity. Do not delete or rewrite the reference tree
during the port; build it separately as the oracle.

## Implementation status

Update this table after each milestone (or major milestone slice) so future
sessions know the real state without re-reading the whole Rust tree.

| Milestone | Status | Notes |
|---|---|---|
| M0 — Oracle and fixtures | Complete | `testdata/wads/` asset convention, Rust integration/golden tests, and Docker C-oracle harness (`tools/oracle/`: static 32-bit i386 build + qemu-user, headless video/sound stubs, per-tic traces, Rust compare helper). `./tools/oracle/oracle.sh all` reports `MATCH` for DEMO1–3 on all compared gameplay fields and canonical `hash_sim` (C `rnd`/full `hash` is informational because status/sound `M_Random` is modeled in M4). Details in `tools/oracle/README.md`. |
| M1 — Workspace and pure foundations | Complete | Workspace, fixed-point/BAM tables, RNG, WAD/map parsing, generated `info`/`sounds` tables, argv/bbox, timing accumulator; 58 workspace tests passing. |
| M2 — Headless simulation parity | Complete | Resources, world/BSP, spawning, mobjs/thinkers, collision/movement, player, pickups/damage, psprites/weapons, hitscan/missiles, sight/noise/core enemy AI, specials (`p_spec`), save/load (`RDOOMSV1`), demo playback (`DEMO1`–`DEMO3`) verified tic-for-tic against the C oracle on every compared gameplay field and `hash_sim`; Rust golden hashes in `tests/golden/doom_demos.txt` updated, BFG spray/exit hooks. Exotic boss/vile/brain actions and minor p_spec edge cases outside DEMO1–3 coverage remain tracked for M5/M7 parity passes. |
| M3 — Software renderer/window | Not started | Only temporary top-down BMP previews (`doom-engine::preview`) exist; real index-8 renderer, X11/winit presentation, input, 120 Hz loop UI are TODO. |
| M4 — Cross-platform audio | Not started | `cpal` mixer/audio backend not started. |
| M5 — Full single-player parity | Not started | Config/save paths, CLI parity, demo record/loadgame, polish. |
| M6 — Multiplayer | Not started | UDP protocol/port; single-player loop only today. |
| M7 — Hardening/cutover | Not started | CI matrix, fuzzing, performance, docs. |

Agent execution workflow (phase-completion protocol and subagent roles) is in
`doc/agent-workflow.md`.

Current user-visible hooks: `cargo run -p doom -- --wad-info`, `--validate-maps`,
`--spawn-preview E1M1`, `--map-preview E1M1`, `--walk-preview E1M1`,
`--shoot-preview E1M1`, `--monster-preview E1M1` (see `AGENTS.md`).

## Goals and non-goals

### Goals

- Load and play the original IWADs and PWADs (`doom1.wad`, `doom.wad`,
  `doomu.wad`, `doom2.wad`, plus `-file` PWADs) exactly as the C version does.
- Match simulation behavior tic-for-tic: demos must desync nowhere, including
  monster AI, collision, specials, RNG order, and save/load restoration.
- Match the software renderer output for the original 320x200 frame buffer,
  palette, colormaps, lighting, and screen-size multipliers (`-2`/`-3`/`-4`).
- Preserve existing CLI behavior useful to players: `-warp`, `-skill`,
  `-file`, `-playdemo`, `-timedemo`, `-record`, `-loadgame`, `-config`,
  response files (`@file`), `-nomonsters`, `-fast`, `-respawn`, `-turbo`,
  network flags, etc.
- Keep `.doomrc` key/config compatibility where it still makes sense.
- Run natively on Linux, macOS, and Windows using one Rust codebase and
  platform libraries, with no X11 or OSS/`sndserver` requirement for the Rust
  binary.
- Present smoothly on modern displays at their refresh rate up to 120 Hz
  (60/75/90/100/120 Hz and similar), without changing the 35 Hz simulation.
- Keep the repository GPL-2.0 compliant: preserve copyright/license notices
  and license the new Rust code under GPL-2.0.

### Initially out of scope

- New rendering features (OpenGL/Vulkan, high resolution, widescreen, mouselook).
  The first target is a faithful 8-bit software renderer presented through a
  modern window.
- Modding/scripting APIs, new game modes, or gameplay rebalancing.
- `-statcopy` (a raw pointer passed in argv), `-cdrom` (Windows path hack),
  and developer-only flags that point at the missing `../data` tree
  (`-shdev`, `-regdev`, `-comdev`, `-wart`). Document them as unsupported or
  drop them after confirming no demo/test relies on them.
- Exact legacy `.dsg` savegame import/export in the first milestones. The C
  format is raw struct `memcpy` with 32-bit pointer/layout assumptions
  (`p_saveg.c`), so the Rust port should define a new versioned save format.
  A legacy importer can be added later if there is demand.
- Bit-identical performance characteristics. Playable 35 Hz tic cadence and
  reasonable frame rate are required; matching C timing quirks is not.

## Fidelity constraints discovered in the C tree

These are the main traps; encode them as tests rather than rediscovering them.

1. **The reference is implicitly 32-bit.** `m_misc.c` stores default string
   pointers through `int` casts, `p_saveg.c` converts pointers to byte offsets,
   and `d_net.c` uses pointer arithmetic on packet layouts. Pin the oracle
   build to a 32-bit Linux toolchain (i386 container or `-m32` with the needed
   X11/OSS headers); don't use random 64-bit C builds as golden behavior.
   Reproduce observable behavior from demos, not undefined 64-bit artifacts.
2. **WAD/map data is little-endian packed bytes.** `w_wad.c` and `p_setup.c`
   read raw structs. Rust must parse fields explicitly with
   `from_le_bytes`/fixed-size arrays; never `transmute` or cast byte slices to
   `#[repr(C)]` structs. Map/thing/linedef/sector structures are in
   `doomdata.h`; runtime structures are in `r_defs.h`/`p_mobj.h`.
3. **Fixed point and angle math are exact.** `fixed_t` is signed Q16.16
   (`m_fixed.c`), angles are 32-bit BAM, and trig/atan come from lookup tables
   in `tables.c` (`finesine`, `finecosine`, `finetangent`, `tantoangle`).
   Float math changes rounding and breaks demos. Match C signed overflow
   behavior with wrapping arithmetic (Rust debug builds panic on overflow),
   and do not substitute a generic fixed-point crate.
4. **Tic rate is 35 Hz.** `TICRATE` is 35 (`doomdef.h`). Some comments
   (notably `i_system.c:I_GetTime`) say 1/70th; trust the code and demos.
   Display refresh (60–120 Hz) must never become the simulation step rate.
5. **Game state is one large mutable graph.** `doomstat.h` exposes dozens of
   cross-module globals; `mobj_t`, sectors, lines, players, thinkers, sound,
   and the renderer all point at each other. A direct `Rc<RefCell<...>>`
   translation will be slow and awkward; design the state model deliberately
   (see below).
6. **RNG order matters.** `m_random.c` is a fixed table; every caller order
   change is a demo desync. Port call sites literally and diff traces.
7. **Renderer state is global and incremental.** `r_*` uses globals such as
   view position/angle, fixed-point projections, texture/flat caches, screen
   arrays from `v_video.c`, and colormaps from `r_data.c`. Keep the 8-bit
   indexed buffer as the renderer's native output; convert to 32-bit only at
   presentation time.
8. **Sound is duplicated.** `sndserv/` has its own WAD reader and mixer; the
   game speaks a line protocol to it over stdin (`p%2.2x%2.2x%2.2x%2.2x\n`,
   `q\n` in `i_sound.c`). `SNDSERV` is enabled in `doomdef.h`. The Rust port
   can replace OSS/`sndserver` with an in-process mixer, but the mixer math
   (`sounds.c`, `soundsrv.c`) must first be understood and tested.
9. **Network packets are byte-swapped manually.** `i_net.c`/`d_net.c` use
   packed `doomdata_t` structs over UDP, swap only selected fields, and
   disable checksums under `NORMALUNIX`. A Rust implementation needs explicit
   encode/decode functions; preserving wire compatibility with C clients is
   a stretch goal, not a prerequisite for single-player parity.

## Recommended architecture

### Workspace layout

Start with a small Cargo workspace; split crates only where dependency
direction is clean. Over-splitting the engine creates borrow-boundary pain
because the renderer reads the same world objects the simulation mutates.

```text
Cargo.toml                  # workspace
crates/
  doom-core/                # no OS dependencies:
                            # fixed-point, BAM/trig, RNG, WAD reader/lump table,
                            # map lump parsing, resource/data definitions
  doom-engine/              # world model, simulation, game flow, menus/HUD/
                            # automap/finale, renderer, save system, sfx mixer
  doom-platform/            # traits + native implementations for clock, input,
                            # window/framebuffer presentation, audio output, UDP
  doom/                     # binary crate: CLI/response files, config, startup,
                            # WAD discovery, event loop wiring, shutdown
tools/
  codegen/                  # one-off generators for large C data tables
  oracle/                   # C reference trace hooks/test harness (outside
                            # linuxdoom-1.10, or built in the oracle container)
tests/
  golden/                   # small deterministic trace/frame-hash fixtures
```

Keep `doom-render` inside `doom-engine` initially. It is tightly coupled to
level/mobj/view state and splitting it early mostly fights the borrow checker.
Extract it only after the world model is stable.

### State model

Prefer index/arena ownership over raw pointers and over `Rc<RefCell<_>>`.

- Create typed IDs (`SectorId(u16)`, `LineId(u16)`, `SideId(u16)`,
  `VertexId(u16)`, `SegId`, `SubsectorId`, `NodeId`, `MobjId`, `StateId`)
  and store level/runtime objects in vectors or a generational arena
  (`slotmap`-style; a small internal arena is enough to avoid extra deps).
- Replace C pointer fields with IDs: `mobj->sector/subsector`, `target`,
  `tracer`, `player->mo/attacker`, `sector->soundtarget`, `side->sector`,
  `line->v1/v2`, `state_t*` -> `StateId`, `mobjinfo`/`sfxinfo` table refs.
- Replace thinker function pointers with an enum/tag or a function taking
  `(&mut World, ThinkerId)`; keep thinker list order identical to C.
- Group mutable state into cohesive structs (`World`, `Players`, `Level`,
  `RenderState`, `UiState`, `GameFlow`, `Config`) rather than one giant
  `GameState` grab bag; pass `&mut` to the relevant sub-structs to reduce
  borrow conflicts. Static tables (`states`, `mobjinfo`, trig tables, strings)
  can be `&'static` data returned by generated modules.
- Keep simulation/event code platform-agnostic: platform sends `event_t`s and
  ticks; engine owns all timing decisions and calls presentation/audio/net
  interfaces.

### Memory and errors

- Do not port `z_zone.c` literally. Use ordinary Rust ownership (`Vec<u8>`,
  `Box`, `Arc<[u8]>`) for WAD/lump data; keep a lump cache keyed by lump
  index. Preserve externally visible lifetime/purge behavior only if a test
  shows it matters (it normally should not on modern memory budgets).
- Replace `I_Error` varargs with a `DoomError`/`anyhow`-style error at
  startup/I-O boundaries plus a small `fatal_error!` macro for unrecoverable
  engine invariants. Centralize the cleanup behavior (`G_CheckDemoStatus`,
  `D_QuitNetGame`, graphics/sound shutdown) instead of calling `exit()` deep
  in modules.
- Use `Result` for file/WAD/network/config operations; panic only for
  impossible states. Configure a panic hook at startup for user-facing
  messages.

### Static data and codegen

`info.c` (~129 KB), `tables.c` (~114 KB), `sounds.c`, `d_englsh.h`/`d_french.h`
string headers, and `sounds.h` contain mostly generated/static tables. Write a
deterministic generator in `tools/codegen/` that parses or translates these
into checked-in Rust source (arrays/const structs), and add a test that
compares generated lookup tables element-for-element with C-derived golden
values. Do not hand-transcribe thousands of state/trig entries.

### Platform layer and dependencies

Keep the engine crate free of window-system/audio/network APIs. `doom-platform`
defines the contracts; `doom` wires them to the OS. Recommended crates:

- **Window/input**: `winit` (Win32, Cocoa, X11/Wayland).
- **Presentation**: `pixels`/`wgpu` for a GPU-presented 320x200 texture with
  vsync and nearest-neighbor scaling, or `softbuffer` as a lighter fallback.
  Convert the 8-bit indexed buffer to RGBA via the active palette in a shader
  or a CPU LUT pass; keep the software renderer itself palette-indexed.
- **Audio**: `cpal` (CoreAudio, WASAPI, ALSA/PipeWire/PulseAudio), 16-bit
  stereo/11025 Hz/8 channels to match `soundsrv.c`. The original
  `sndserver` process is only a temporary reference, not a runtime dependency
  of the Rust port.
- **Paths**: `directories` (or equivalent) for per-OS config/data dirs, with
  explicit CLI overrides and legacy `.doomrc`/cwd fallback on Linux.
- **Clock**: `std::time::Instant`, mapped to 35 Hz simulation tics.
- **Networking**: `std::net::UdpSocket` and explicit packet codecs.
- **Input**: `winit` keyboard/mouse events translated to the existing
  `doomdef.h` key codes so `.doomrc` key bindings stay meaningful; use
  relative mouse motion and cursor capture for gameplay.

Use minimal dependencies. Do not pull in `rand` (keep `m_random.c`),
generic fixed-point crates, or a physics/ECS framework. `thiserror`/`anyhow`
are optional conveniences. Avoid `unsafe` in game logic; confine any
unavoidable FFI to `doom-platform`.

## Modern platform targets (Linux, macOS, Windows)

| Concern | Linux | macOS | Windows |
|---|---|---|---|
| Window/input | X11 or Wayland via `winit` | Cocoa via `winit` | Win32 via `winit` |
| Presentation | Vulkan/GL via `wgpu`/`pixels`, or `softbuffer` | Metal via `wgpu`/`pixels` | DX12/Vulkan via `wgpu`/`pixels` |
| Audio | ALSA/PipeWire/Pulse via `cpal` | CoreAudio via `cpal` | WASAPI via `cpal` |
| Config | `$XDG_CONFIG_HOME/doom` (fallback `~/.doomrc` read/write) | `~/Library/Application Support/DOOM/` | `%APPDATA%\DOOM\` |
| Saves | user data dir (`$XDG_DATA_HOME/doom/`), legacy cwd fallback | `~/Library/Application Support/DOOM/saves/` | `%LOCALAPPDATA%\DOOM\saves\` |
| WAD search | cwd, `$DOOMWADDIR`, exe dir, data dir | cwd, `$DOOMWADDIR`, app data dir, bundle resources | cwd, `%DOOMWADDIR%`, exe dir, `%LOCALAPPDATA%\DOOM\` |

Rules:

- Engine code must compile and pass golden tests on all three OSes; OS code
  lives behind `doom-platform` traits. Do not add `cfg(unix)` shortcuts in
  game/rendering modules.
- Keep the **original CLI/config file names** working: `-config <path>`,
  `DOOMWADDIR` (`DOOMWADDIR` env var), `doomsavN.dsg`. On Linux, if
  `~/.doomrc` exists, read it; new defaults can be written to the XDG path
  unless `-config` is given. On macOS/Windows use the native per-user paths,
  not the current working directory, but still fall back to cwd for legacy
  saves/WADs when present.
- Paths use `Path`/`PathBuf`, never string concatenation with `/`. Config
  parsing must accept both LF and CRLF. WAD probe names are lowercase
  (`doom1.wad`, etc.); on case-sensitive Linux that stays exact, while
  Windows/macOS naturally resolve mixed case.
- WAD discovery order should be deterministic and documented: explicit
  `-iwad` (new optional convenience) or `-file` PWADs first, then
  `DOOMWADDIR`, cwd, exe dir, per-OS data dir. Preserve the original game-mode
  selection order (`d_main.c:IdentifyVersion`) within a directory.
- Window behavior: resizable window, fullscreen/borderless toggle, hi-DPI
  aware (Retina 2x, Windows scaling), integer or aspect-correct nearest-neighbor
  scaling with black bars rather than blurry filtering. Handle minimize/focus
  loss by pausing presentation and resetting timing baselines, not by running
  simulation in the background.
- Release builds are ordinary cargo binaries (`doom`, `doom.exe`, macOS app
  bundle optional later). Document platform prerequisites (e.g. X11/Wayland
  dev libs on Linux, MSVC build tools on Windows, Xcode command line tools on
  macOS) in the eventual Rust README.

## High-refresh presentation (up to 120 Hz)

Doom's simulation is locked to **35 tics/second** (`TICRATE`). Display refresh
must be decoupled from simulation stepping so a 60 Hz, 100 Hz, or 120 Hz
monitor does not run the game world faster or alter input/demo timing.

### Loop design

- Keep one monotonic clock and an integer/microsecond accumulator. Run
  simulation tics whenever a 35 Hz deadline passes (preserving the original
  `TryRunTics`/network wait and catch-up rules, including `-dup`/`-extratic`).
  Never call `G_Ticker` at render frequency.
- Render independently at the display's refresh rate (queried from the
  current monitor), capped at 120 Hz by default, with a configurable cap
  (`max_fps`/CLI option; `-timedemo` still bypasses vsync for benchmarking).
  Present with vsync (`AutoVsync`/FIFO-style present mode) so frames are
  paced by the compositor; if the display is 60 Hz, render at 60 Hz; on
  120 Hz, render up to 120 Hz.
- Pump window/input events at render frequency, but deliver gameplay input
  on simulation tic boundaries. Buffer key edges and accumulate relative
  mouse deltas until the next tic so the same input produces the same
  `ticcmd_t` regardless of display refresh; menus/messages still tick at
  35 Hz initially.
- Guard against spiral-of-death: cap catch-up tics per loop, drop/skip render
  frames when behind rather than skipping simulation, and reset the clock
  baseline after suspend/focus loss. Do not busy-spin; use vsync or a timed
  wait for the next frame.
- Keep the software renderer's output identical at any refresh rate. Two
  presentation policies:
  1. **Fidelity default (no interpolation)**: draw the latest completed tic's
     state each present; on a 120 Hz display the 35 Hz image is shown in
     repeated frames. Use this for golden frame-hash tests and parity runs.
  2. **Optional interpolation** (`interpolate` config/CLI flag): copy small
     render-only snapshots of the previous and current tic (at minimum view
     position/angle; later mobj/sector render transforms) and blend by the
     accumulator fraction in `[0,1]`. Never mutate simulation state, RNG, or
     save data; disable for parity tests/timedemo so demos stay bit-exact.
- Fullscreen wipes, menus, status bar, and screen-size multipliers update at
  tic rate unless explicitly made presentation-rate; that is acceptable for
  first release. If interpolating later, keep HUD/menu pixels on the exact
  tic frame.

### Verification

- Unit-test the clock/pacer with a mock presenter and virtual clock at
  60/75/100/120/144 Hz: exactly 35 simulation tics per simulated second
  (within accumulator rounding), expected render counts, no drift over long
  runs, correct handling of stalls/focus loss, and input delivered only on
  tic boundaries.
- Golden renderer tests run unmocked and must not depend on wall-clock
  refresh. Add a headless mode (`-nodraw`/offscreen target) for CI on
  Linux/macOS/Windows.
- Manual checklist on real 60 Hz and 120 Hz displays per OS: smooth pacing,
  no speed-up, no tearing with vsync, correct mouse feel, clean alt-tab/minimize
  behavior.
- Avoid `float` in simulation/timing-critical paths where integer
  microseconds/tics suffice; presentation timing may use monotonic time but
  must not feed back into game state.

## Test assets and WAD layout

Put original WADs in `testdata/wads/` at the repository root (gitignored):

```text
testdata/
  wads/
    doom1.wad      # required: shareware, used for smoke/golden tests
    doom.wad       # optional: registered
    doomu.wad      # optional: Ultimate/retail
    doom2.wad      # optional: commercial/DOOM 2
    doom2f.wad     # optional: French DOOM 2
    plutonia.wad   # optional
    tnt.wad        # optional
  demos/           # extracted/recorded .lmp files (gitignored)
  generated/       # scratch output (gitignored)
```

- Use the lowercase filenames exactly; `d_main.c:IdentifyVersion` probes those
  names. On Linux this is case-sensitive.
- Do not commit WADs or demo lumps; they are copyrighted game data. The repo
  `.gitignore` excludes `testdata/wads/*.wad`, `testdata/demos/*.lmp`, and
  `testdata/generated/`.
- Tests read `testdata/wads/` by default; support an override entry
  `DOOM_TEST_WADS=/path/to/wads` for CI/local setups. Missing optional IWADs
  should skip their tests with a clear message, not fail the whole suite.
- Golden traces/hashes (small derived text/binary files) live in
  `tests/golden/` and may be committed; they must not contain WAD bytes.

## Testing strategy

There is no test suite in the repo, so build the safety net before porting
much logic.

1. **C oracle environment (Phase 0).** Reproduce the reference build in a
   Linux container/VM (likely 32-bit toolchain), with Xvfb for headless runs,
   and document exact packages/flags in the container files. Put WADs in
   `testdata/wads/` (see "Test assets and WAD layout"); do not commit them.
2. **Golden simulation traces.** Add a small instrumentation harness to the
   C oracle (not to the Rust engine's production behavior) that emits, per
   tic during `-playdemo`/`-timedemo`: player position/angle/health/weapon,
   RNG index/state, mobj count and sorted position/health/state summary,
   sector heights/specials, level time, and checksum of the 320x200 frame
   buffer. Extract `DEMO1`–`DEMO3` lumps from the IWAD into `.lmp` files or
   record short demos. Store compact golden traces/hashes under
   `tests/golden/`. The Rust port exposes the same trace format via a test
   feature/flag and diffs against them.
3. **Unit tests** for fixed-point ops (including overflow/div cases), BAM
   trig tables, WAD directory parsing, map lump decoding, config parsing,
   save/load round-trips, and mixer math against C `soundsrv` golden buffers.
4. **Differential renderer tests.** Hash the 320x200 buffer at fixed tics for
   several views/scenes (walls, planes, sprites, lighting, palette changes)
   and compare with the C oracle hash. Include `-2`/`-3`/`-4` presentation
   checks separately from the native buffer.
5. **Integration smoke runs.** Start the binary with `-warp`, `-timedemo`,
   `-playdemo`, `-file`, `-loadgame`, response files, alternate config paths.
   Run two local network instances for `-net`/`-port` tests; test C<->Rust
   wire interoperability only if the packet codec targets it.
6. **Manual checks** for input feel, audio output, window scaling, and
   shutdown behavior; keep automated tests deterministic and WAD-dependent
   tests behind a fixture path/env var so `cargo test` works without assets.

## Porting order and milestones

### M0 — Oracle, fixtures, and platform prerequisites

- Pin the C build environment and a repeatable build/run script.
- Populate `testdata/wads/` (at minimum `doom1.wad`; optional IWADs as
  available); create `testdata/demos/` and extract demo `.lmp` files.
- Add C trace hooks and capture baseline traces/frame hashes for several demos.
- Confirm Rust toolchain builds on Linux/macOS/Windows and add the CI matrix
  skeleton (compile + unit tests; GUI tests remain headless).
- Document oracle commands in this doc or a `doc/oracle.md` follow-up.
- Exit: reference traces are reproducible byte-for-byte across runs.

### M1 — Workspace skeleton and pure foundations

- Create the Cargo workspace/crates, CI-friendly formatting/lint setup, and
  generated data modules (`info`, `tables`, strings, `sounds`).
- Port `doomtype`/`doomdef` types, `m_fixed`, `tables`/angle helpers,
  `m_random`, `m_bbox`, `m_swap` (replaced by explicit endian readers),
  `m_argv`, config (`m_misc` parse/save subset), and `w_wad` directory/lump
  reader with tests.
- Exit: unit tests pass and generated tables match C values; WAD directory
  and lump reads match C for all test IWADs.

### M2 — Headless simulation parity

Status: complete (see Implementation status table; DEMO1–3 match the C oracle
on all compared gameplay fields and `hash_sim`).

- Implement level loading (`p_setup`, map lump readers, texture/flat/animated
  metadata needed by simulation/renderer), `p_tick` thinker management,
  `p_map`/`p_maputl` collision/blockmap/line traversal, `p_mobj`, `p_user`,
  `p_pspr`, `p_enemy`, `p_sight`, `p_inter`, and all specials (`p_spec`,
  ceilings, doors, floors, plats, lights, switches, teleports).
- Port game flow (`d_main` startup subset, `g_game` demo playback/recording
  and level lifecycle, `d_net` single-player tic loop) with fixed-timestep
  headless execution.
- Implement the Rust-native save format and round-trip tests.
- Exit: demo playback reproduces C per-tic simulation traces on shareware and
  at least one commercial IWAD; no rendering required yet.

### M3 — Video, renderer, UI, and high-refresh loop (playable single-player)

- Implement `r_data` texture/flat/sprite/colormap loading and `r_*` software
  renderer (`r_bsp`, `r_segs`, `r_plane`, `r_things`, `r_sky`, `r_draw`,
  `r_main`), verified by frame hashes.
- Implement presentation (`I_FinishUpdate` equivalent, palette, scaling) and
  input translation to Doom key codes with `winit`, mouse handling, and the
  cross-platform game loop.
- Implement the decoupled 35 Hz tic / up-to-120 Hz render loop, vsync
  presentation, monitor refresh query, optional render interpolation behind
  config, and virtual-clock pacing tests.
- Implement per-OS config/save/WAD path resolution and legacy fallbacks.
- Port UI modules: `v_video`, `m_menu`, `hu_*`, `st_*`, `am_map`, `wi_stuff`,
  `f_finale`, `f_wipe`, and `s_sound` calls into a no-op/audio backend.
- Exit: playable `-warp`/title/demo loop with menus and HUD on Linux/macOS/
  Windows; renderer hashes match C for scripted demo frames; pacing tests pass
  at 60/120 Hz virtual refresh rates.

### M4 — Cross-platform audio

- Port the `sounds.c` mixer logic and sound-lump loading (`DS*` lumps).
- Implement in-process `cpal` output on all three OSes; preserve `I_StartSound`
  volume/pan/pitch semantics and channel limits. Validate mixer output against
  `sndserv` golden buffers; add a feature flag/fallback for the old external
  `sndserver` protocol only as a temporary bring-up aid.
- Exit: sound effects play without blocking the tic loop on Linux/macOS/
  Windows and automated mixer tests match reference math.

### M5 — Full single-player feature parity

- Finish CLI/response-file handling, all WAD probing order and `-file`
  shareware/registered checks, `.doomrc` defaults/key bindings, `-config`,
  `-loadgame`, demo recording, `-timedemo`, `-turbo`, screen sizes, and
  end-game flows.
- Audit every `I_Error`/`I_Quit` path and shutdown/cleanup behavior.
- Exit: parity checklist below passes for single-player; traces and frame
  hashes cover both demos and interactive scripted sessions.

### M6 — Multiplayer

- Port `d_net` and `i_net` (`-net`, `-port`, `-dup`, `-extratic`,
  `-deathmatch`, `-altdeath`, `-timer`, `-avg`) with explicit packet codecs.
- Test two loopback instances locally; decide whether to keep original UDP
  wire compatibility with C clients (target if low cost, otherwise document
  Rust-Rust-only protocol as a compatibility break).
- Exit: two/three local instances complete a level with consistent state and
  clean disconnect/shutdown behavior.

### M7 — Hardening and cutover

- Run full golden suite, add missing edge-case tests, fuzz WAD/lump/config/
  packet parsers, check memory/performance on large levels, and run
  `cargo fmt`/`clippy`.
- Write build/run docs for the Rust binary and update `AGENTS.md`/README;
  keep `linuxdoom-1.10/` buildable as the reference implementation.
- Finish cross-platform smoke runs (Linux/macOS/Windows) and manual 60/120 Hz
  display checks; verify WAD/save/config path behavior on each OS.
- Exit: release-ready Rust binary with documented known differences.

## Suggested parallel work

- Platform/window skeleton (M3) can start once `doom-core` types exist, using
  a synthetic 320x200 test pattern before the real renderer lands.
- Audio (M4) is independent of simulation; develop the mixer against C
  `sndserv` golden buffers while M2 is in progress.
- Codegen (`info.c`/`tables.c`/sounds/strings) should land in M1 before
  simulation/renderer work needs those tables.
- Keep one person/agent on simulation parity (M2) as the critical path;
  avoid changing math/RNG/iteration order unless a golden test proves the
  difference is safe.

## Parity checklist / definition of done

- [ ] Clean Rust build on Linux, macOS, and Windows.
- [ ] All unit, WAD, mixer, and golden trace tests pass; CI covers all three
  desktop OSes.
- [ ] Simulation stays at 35 tics/s while rendering/presenting up to 120 Hz;
  pacing tests pass at 60/120 Hz and manual 120 Hz checks look smooth.
- [ ] Window scaling, input, audio, config/save paths, and legacy fallbacks
  work on each OS; no X11/OSS/`sndserver` requirement for the Rust binary.
- [ ] `testdata/wads/` is gitignored and documented; no WAD/demo binaries are
  committed.
- [ ] Demo replay (`-playdemo`/`-timedemo`) matches C traces frame-for-frame
  and tic-for-tic on shareware, registered, and DOOM 2 IWADs when available.
- [ ] Renderer frame hashes match across representative scenes and palettes.
- [ ] `-file` PWAD loading, `-warp`, `-skill`, `-nomonsters`, `-fast`,
  `-respawn`, `-turbo`, `-2/-3/-4`, response files, and `-config` behave as
  in C.
- [ ] Save/load round-trips all runtime objects and references safely.
- [ ] Sound effects match the reference mixer behavior within tolerance and
  never stall the main loop.
- [ ] Multiplayer loopback works; any protocol incompatibility with C is
  documented.
- [ ] No game-logic `unsafe`; license headers and GPL-2.0 compliance checked.
