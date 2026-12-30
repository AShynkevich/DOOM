# AGENTS.md

## Repository shape

- Rust port in progress (see `doc/rust-port-plan.md`), with the original Linux Doom 1.10 C sources kept in `linuxdoom-1.10/` as the reference oracle. The C tree does not build on macOS (needs X11/OSS headers); don't try to build it here.
- Cargo workspace:
  - `crates/doom-core/` — platform-independent core. Currently: `fixed` (Q16.16), `angle`/`tables` (BAM + exact trig LUTs), `rng` (`m_random.c` LUT), `wad` (WAD/single-lump directory), `map` (little-endian map lump parser), `info`/`sounds` (generated state/mobj/sfx tables), `bbox`, `argv`.
  - `crates/doom-engine/` — platform-independent engine:
    - `timing.rs`: drift-free 35 Hz `TicAccumulator` for 60–120 Hz presentation.
    - `resources.rs`: `Resources::load` (textures from TEXTURE1/2+PNAMES, flats, sprite lump ranges, COLORMAP, `F_SKY1`, cloned WAD/`PLAYPAL` for renderer/UI).
    - `level.rs`: runtime level geometry from `MapData` (`p_setup`: fixed-point vertices/lines/sides/segs/subsectors/nodes, blockmap parse/validation, `P_GroupLines`, `R_PointInSubsector`, `R_PointOnSide`/`P_PointOnLineSide`).
    - `game.rs`: `GameState` — map-thing spawning (`P_LoadThings`/`P_SpawnMapThing`), players (`G_PlayerReborn`/`P_SpawnPlayer`), mobj/thinker arenas, linking, `P_SetMobjState`/`P_RunThinkers`/`P_Ticker` subset (`tick`).
    - `maputl.rs`: collision/geometry helpers (`P_AproxDistance`, divline/intercept, `P_BoxOnLineSide`, `P_LineOpening`, `R_PointToAngle2`).
    - `movement.rs`: `P_CheckPosition`, `P_TryMove`, block/path traversal, `P_SlideMove`, `P_XYMovement`/`P_ZMovement`, `P_MobjThinker` movement. Pickups/damage live in `inter.rs`; special lines in `spec.rs`.
    - `player.rs`: `P_Thrust`, `P_CalcHeight`, `P_MovePlayer`, `P_DeathThink`, `P_PlayerThink` (includes psprites, use-lines, special-sector damage/secrets).
    - `items.rs`/`inter.rs`: `weaponinfo` table, `P_DamageMobj`/`P_KillMobj` (armor, god/invuln, pain/aggro, drops), `P_TouchSpecialThing` pickup effects, `P_GiveAmmo`/Weapon/Body/Armor/Card/Power.
    - `attack.rs`: `P_AimLineAttack`/`P_LineAttack` hitscan traversal, puffs/blood, `P_SpawnMissile`/`P_SpawnPlayerMissile`, `P_UseLines` (uses `spec.rs` special-line handlers).
    - `pspr.rs`: psprites (`P_SetupPsprites`/`P_SetPsprite`/`P_MovePsprites`), ammo/weapon selection, firing/weapon actions (pistol, shotgun, SSG, chaingun, fist, chainsaw, rocket, plasma, BFG).
    - `sight.rs`/`enemy.rs`: `P_CheckSight` (reject matrix + BSP crossing), `P_NoiseAlert`/sound flood, core monster AI actions (`A_Look`, `A_Chase`, `P_Move`/`P_NewChaseDir`/`P_LookForPlayers`, hitscan/missile attacks, pain/death/tracer/radius actions). BFG spray, VileChase/raise/fire hooks, and boss/brain action hooks are implemented in simplified form; exact exotic AI parity is still a follow-up.
    - `spec.rs`: specials — doors, plats, floors, ceilings, light thinkers, switches/buttons, special-line use/cross/shoot, teleports, sector specials (damage/secret), deathmatch item respawn, button texture restore (`p_spec`/`p_switch`/`p_doors`/`p_plats`/`p_floor`/`p_ceilng`/`p_lights`).
    - `demo.rs`/`save.rs`: `DEMO1`–`DEMO3` playback with deterministic `trace_hash()` regression fixtures (`tests/golden/doom_demos.txt`), versioned `RDOOMSV1` savegames (`save_to_bytes`/`load_save`), BFG spray + exit flags.
    - `gfx.rs`/`render.rs`: low-level patch decoding, framebuffer/BMP/palette helpers, and the M3 8-bit software renderer (`r_data`/`r_bsp`/`r_segs`/`r_plane`/`r_things`/`r_sky`/`r_draw`/`r_main` subset) with `RenderTarget`/`AspectPolicy::{Widescreen,Pillarbox43}`, high-res square-pixel layouts, true widescreen FOV, mapped-lines tracking, and optional presentation-only camera interpolation (`ViewPose`).
    - `ui.rs`: logical 320x200 V_/m_/hu_/st_/am_/wi_/f_ UI layer — STCFN font/patches, title/menus/dialogs, status bar/HUD/messages, automap, melt wipe, intermission, finale, `UiState` actions.
    - `preview.rs`: development top-down BMP map/trail preview.
    - DEMO1–3 match the Docker C oracle tic-for-tic on all compared gameplay fields, `hash_sim`, and (M3) `view`/`view_hash`/`frame_hash` for all 7,920 tics (see `tools/oracle/README.md`). Still TODO: exotic boss/vile/brain enemy actions and minor `p_spec` edge cases outside DEMO coverage (tracked for M5/M7).
  - `tools/oracle/` — Docker C-oracle harness (static 32-bit i386 + qemu-user, headless video/sound stubs, per-tic trace hooks) and external Rust trace helper/comparator; `linuxdoom-1.10/` stays untouched.
  - `crates/doom-platform/` — platform abstraction: `Clock`/`SystemClock`, `input` (DoS key codes + winit translation, mouse scaling), `pacing` (`FramePacer`, 35 Hz tics up to 120 Hz render), `paths` (per-OS config/save/WAD search + `.doomrc` `Config`), `presenter` (softbuffer, nearest-neighbor/HiDPI aspect scaling), `window` (`run_window` winit loop, fullscreen, monitor-refresh cap, mouse capture).
  - `crates/doom/` — binary: `cli.rs` interactive/config option parsing, `app.rs` playable `DoomSession`/`DoomApp` (title/demo loop, menus, HUD compositing, input/ticcmd, interpolation, config save), `render_cmd.rs` headless frame renders. Also legacy/preview commands: `--wad-info`, `--validate-maps`, `--spawn-preview`, `--map-preview`, `--walk-preview`, `--shoot-preview`, `--monster-preview`, `--play-demo`, `--render-frame`, `--render-demo-frame`, `-timedemo`.
- `ipx/`, `sersrc/`, `sndserv/` — separate original C drivers/processes; `sndserv` is reference for sound mixing only.

## Phase completion workflow

- When the user asks to finish/complete a milestone (M<N>), execute the whole
  milestone autonomously per `doc/agent-workflow.md`: define checklist from the
  plan, parallelize reconnaissance/implementation with `explore`/`general`
  subagents, integrate, verify, update the plan status table, and only then
  report with a **Try it** block: exact copy-paste commands and expected output so the user can touch/see the phase result. No checkpoint-only replies.
- While a background subagent is still running, put a prominent `⏳ SUBAGENT RUNNING: <task>` banner at the end of the reply (see `doc/agent-workflow.md`), and clear it once integrated.
- Subagents own disjoint files; the lead owns shared interfaces and
  `doc/rust-port-plan.md`/`AGENTS.md` updates.

## Commands

- Fresh shells may not have Cargo on `PATH`; run `source "$HOME/.cargo/env"` first.
- Test: `cargo test --workspace` (WAD integration tests skip if no WAD is found).
- Lint/format: `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all`.
- Play interactively against a real IWAD: `cargo run -p doom --` (title/demo loop) or `cargo run -p doom -- -warp E1M1 -res 800x600 -aspect widescreen -skill 3`; `-playdemo DEMO1` for a single demo, `-config <path>` for config override, `-2`/`-3`/`-4` for legacy screen multipliers, `-fullscreen`, `-fit fit|integer|stretch`, `-screenblocks 3-11`. Menu Esc/F10, automap Tab, pause Pause, F11 fullscreen.
- Headless checks against a real IWAD: `cargo run -p doom -- --wad-info`, `--validate-maps`, `--spawn-preview E1M1`, `--map-preview E1M1` (writes `testdata/generated/E1M1.bmp`), `--walk-preview E1M1`, `--shoot-preview E1M1`, `--monster-preview E1M1`, `--play-demo DEMO1`, `--render-frame E1M1 --ui --width 1280 --height 720 --screenblocks 9 --out testdata/generated/E1M1-hud.bmp`, `-timedemo DEMO1`.
- C-oracle parity check (requires Docker): `./tools/oracle/oracle.sh all` (or `run`, `rust-trace`, `compare` separately). Expect `MATCH` for DEMO1–3 on every compared gameplay field, `hash_sim`, and renderer `view`/`view_hash`/`frame_hash`; `rnd`/full `hash` are informational until status/sound `M_Random` lands in M4.
- `crates/doom-engine/tests/world.rs` exercises all maps in the test IWAD plus E1M1 spawning counts; `tests/render.rs` checks the C golden frame hashes (`tests/golden/render_frames.txt`) and high-res/widescreen framing; keep them in sync when verifying against the C reference.
- M3 specifics: UI remains logical 320x200 (`ui.rs`); `doom` composites it over the true high-res world (status bar anchored to the bottom 4:3 content rect, centered in widescreen; tiled `FLOOR7_2`/`GRNROCK` border for reduced views; wipes stretch across the target). Resolution/aspect/interpolation must never affect simulation or demo traces; golden 320x200 hashes stay pinned.
- Regenerate generated Rust tables after changing C reference data (requires `cc`):
  `python3 tools/codegen/gen_tables.py && python3 tools/codegen/gen_game_data.py && cargo fmt --all`.
  Do not hand-edit `tables.rs`, `info.rs`, or `sounds.rs`; edit the generators instead.

## Test assets

- Put original WADs in `testdata/wads/` (gitignored, never commit WADs/demos). Tests accept `DOOM_TEST_WADS=/path/to/wads`; WAD filename matching is case-insensitive (a `DOOM.WAD` works), but the original C probes lowercase names (`doom1.wad`, `doom.wad`, etc.). Files in `testdata/demos/` and `testdata/generated/` are also gitignored.

## Rust port conventions

- Faithfulness first: 35 Hz simulation (`TICRATE = 35`), exact fixed-point/BAM and trig LUTs, RNG call order, and little-endian WAD/map parsing. Use explicit `from_le_bytes`, never `transmute`.
- Keep `doom-core`/`doom-engine` free of OS APIs; platform details stay in `doom-platform`/`doom`. No `unsafe` (`unsafe_code = "forbid"` in workspace lints).
- Avoid float math in simulation; use wrapping arithmetic where C relies on two's-complement overflow. Rust debug builds panic on overflow.
- New generated files/arrays should be `static` (not `const`) for large tables, and must pass clippy with `-D warnings`.
- `P_LoadThings` uses `break` (not `continue`) when skipping non-commercial Doom 2 things; keep that quirk. `P_GroupLines` block boxes can legitimately have negative `BOXTOP`/`BOXRIGHT` for out-of-blockmap sectors (e.g. E3M2 sector 21).
- `tests/golden/` is reserved for small deterministic trace/hash fixtures; do not put WAD bytes there. The demo golden hashes are Rust regression hashes; canonical gameplay parity against C uses `hash_sim` in `tools/oracle/out/*.trace`.
- When completing a milestone or major slice, update the Implementation status table at the top of `doc/rust-port-plan.md` (and the todo notes above).

## Reference C code and stale docs

- Original C code is legacy C (late-1980s/90s style). `doomdef.h` constants/types, `doomstat.h` globals, module prefixes (`d_`, `g_`, `p_`, `r_`, `m_`, `w_`, `i_`, `s_`, `st_`/`hu_`/`am_`, `f_`, `v_`) map directly to porting areas.
- Gameplay/savegame code assumes 32-bit C behavior (pointer-as-offset in `p_saveg.c`, string pointers cast to `int` in `m_misc.c`). Pin the C oracle to a 32-bit Linux toolchain if/when building it.
- Savegames in C are raw struct `memcpy`s; the Rust port will use a new versioned format. Keep zone allocator (`Z_Malloc`/`PU_*`) semantics out of Rust unless a test requires it — use owned Rust data/lump cache.
- Sound: `README.sound` says `SND_SERV`, but the actual macro is `SNDSERV` (enabled in `doomdef.h`). Mixer logic is duplicated between `linuxdoom-1.10/` and `sndserv/`. Rust will use in-process audio (`cpal`) later, not `/dev/dsp`.
- `FILES`, `FILES2`, `ChangeLog`, `README.asm`, and `README.gl` describe older/larger DOS/Windows/SGI trees; `FILES*` list files that do not exist here. Trust source and Makefiles over those docs.
- `CVS/` dirs and `.idea/` are historical/untracked local metadata; leave alone. `README.b` has Linux release notes; `README.sound` and `TODO` list known limitations.

## Original C runtime facts (for behavior parity)

- C game entry: `i_main.c` -> `D_DoomMain` (`d_main.c`) -> `D_DoomLoop` -> `G_Ticker`/`TryRunTics` and `R_RenderPlayerView`.
- IWADs are probed in `$DOOMWADDIR` (default `.`): `doom2f.wad`, `doom2.wad`, `plutonia.wad`, `tnt.wad`, `doomu.wad`, `doom.wad`, `doom1.wad` (`d_main.c:IdentifyVersion`). `-file` only appends PWADs.
- Runtime files in C: config `$HOME/.doomrc` (`-config` override), saves `doomsavN.dsg` in cwd.
- Useful flags: `-warp <map>`/`-warp <ep> <map>`, `-skill 1-5`, `-file`, `-playdemo`, `-timedemo`, `-2`/`-3`/`-4`, `-nomonsters`, `-fast`, `-respawn`, `@responsefile`.
- Rendering is 8-bit indexed 320x200 (`v_video.c` screens, `r_data.c` textures/colormaps). Keep the renderer palette-indexed and convert at presentation; optional interpolation must never affect simulation.
