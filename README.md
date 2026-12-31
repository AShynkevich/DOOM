# Rust DOOM — a faithful Linux Doom 1.10 port

This repository contains a from-scratch Rust port of **Linux Doom 1.10** for
Linux, macOS, and Windows. Gameplay, the 8-bit palette-indexed software
renderer, demo playback/recording, saves, sound effects, and WAD handling are
ported to match the original C release tic-for-tic and frame-for-frame. The
original C sources remain untouched in [`linuxdoom-1.10/`](linuxdoom-1.10/) as
the reference oracle; `README.TXT` is the original 1997 release note.

The port adds a cross-platform window/audio/network layer (winit, softbuffer,
cpal, UDP), true high-resolution and widescreen software rendering, 35 Hz
simulation with presentation up to 120 Hz, and Rust-Rust UDP multiplayer.
Optional M8 opt-in features add a wgpu presentation backend, presentation
filters, and mouselook; the default release path remains the software
renderer with nearest-neighbor presentation and vanilla input.
The code is licensed under GPL-2.0-only; see [`LICENSE.TXT`](LICENSE.TXT).

Further reading:

- [`doc/known-differences.md`](doc/known-differences.md) — release known
  differences and limits versus the C original.
- [`doc/manual-checks.md`](doc/manual-checks.md) — manual release verification
  checklist for Linux, macOS, and Windows.
- [`tools/oracle/README.md`](tools/oracle/README.md) — Docker C-oracle parity
  harness and trace comparison.
- [`testdata/README.md`](testdata/README.md) — local WAD/demo asset layout.
- [`doc/rust-port-plan.md`](doc/rust-port-plan.md) — architecture, milestones,
  and parity notes.

## Repository layout

| Path | Contents |
|---|---|
| `crates/doom-core/` | Platform-independent core: Q16.16 fixed point, BAM/trig tables, RNG, WAD/map parsing, generated state/mobj/sound tables |
| `crates/doom-engine/` | Simulation, renderer, UI, saves/demos, specials/AI, sound mixer, multiplayer protocol/scheduler |
| `crates/doom-platform/` | Window/input/pacing, softbuffer presenter, cpal audio, UDP transport, per-OS paths/config |
| `crates/doom/` | The `doom` binary: CLI, app loop, net runtime, headless render/preview commands |
| `tools/oracle/` | Docker-based C oracle harness, trace comparator, and sound-mixer golden generator |
| `tools/codegen/` | Generators for the large C-derived Rust tables |
| `linuxdoom-1.10/` | Original C reference sources (unmodified) |
| `tests/golden/` | Small deterministic trace/hash and synthetic PCM fixtures |
| `testdata/` | Local IWAD/demo/generated folders (gitignored game data) |

## Prerequisites

Rust **stable** with edition 2024 support; the minimum supported Rust version
(MSRV) is **1.88**. Install via [rustup](https://rustup.rs) if needed.

| OS | Build prerequisites | Runtime notes |
|---|---|---|
| **Linux** | `pkg-config` and ALSA development headers (`libasound2-dev` on Debian/Ubuntu, `alsa-lib-devel` on Fedora, `alsa-lib` on Arch) plus a C linker (`build-essential`/`gcc`) | ALSA, PipeWire, or PulseAudio for sound. X11 or Wayland client libraries are loaded dynamically by `winit`; no X11/OSS development headers or `sndserver` are required |
| **macOS** | Xcode Command Line Tools (`xcode-select --install`) | CoreAudio is provided by the OS |
| **Windows** | Visual Studio Build Tools with the **Desktop development with C++** workload (MSVC compiler and Windows SDK) | WASAPI audio is provided by the OS |

Linux examples:

```sh
# Debian / Ubuntu
sudo apt-get update && sudo apt-get install -y build-essential pkg-config libasound2-dev
# Fedora
sudo dnf install -y gcc pkgconf-pkg-config alsa-lib-devel
# Arch
sudo pacman -S --needed base-devel pkgconf alsa-lib
```

## Build, run, and verify

### Build and launch on each platform

The binary name is `doom` (`doom.exe` on Windows); release output is
`target/release/doom`. All commands below assume the repository root is the
current directory and the Rust toolchain (`cargo`) is on `PATH` (run
`source "$HOME/.cargo/env"` in a fresh shell after installing rustup on
macOS/Linux).

**macOS (Apple Silicon or Intel):**

```sh
xcode-select --install                  # once, if Xcode Command Line Tools are missing
source "$HOME/.cargo/env"               # if cargo is not on PATH
cargo build --release -p doom --locked
./target/release/doom --help
./target/release/doom -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 \
  -res 1280x720 -aspect widescreen
```

**Linux (Debian/Ubuntu example):**

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libasound2-dev
source "$HOME/.cargo/env"               # if cargo is not on PATH
cargo build --release -p doom --locked
./target/release/doom --help
./target/release/doom -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 \
  -res 1280x720 -aspect widescreen
```

On Fedora use `sudo dnf install -y gcc pkgconf-pkg-config alsa-lib-devel`; on
Arch use `sudo pacman -S --needed base-devel pkgconf alsa-lib`. Build and launch
commands are otherwise identical.

**Windows (PowerShell, after Visual Studio Build Tools + Rust MSVC toolchain):**

```powershell
cargo build --release -p doom --locked
.\target\release\doom.exe --help
.\target\release\doom.exe -iwad testdata\wads\DOOM.WAD -warp E1M1 -skill 3 `
  -res 1280x720 -aspect widescreen
```

To produce the release archive with `main_wads/` and `custom_wads/` folders, run
`cargo package-doom` (see [Release package](#release-package-build--archive)).

The universal development command (no manual `cd target` needed) is:

```sh
cargo run --release -p doom -- --help
cargo run --release -p doom -- -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -res 800x600
```

The workspace dev profile uses `opt-level = 2`, so `cargo run -p doom --` (with
debug assertions) is also smooth for the software renderer. On Windows the
built executable is `target\release\doom.exe`.

### Launch examples

```sh
# Title screen + demo loop (normal launch)
./target/release/doom -iwad testdata/wads/DOOM.WAD

# Start a level directly; high-res widescreen / pillarbox / fullscreen
./target/release/doom -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -res 1920x1080 -aspect widescreen
./target/release/doom -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -res 1024x768 -aspect pillarbox
./target/release/doom -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -fullscreen

# Convenience flags: silent / free the mouse cursor for multi-window play
./target/release/doom -nosound
./target/release/doom -nosound -nocapture

# Load a save slot or explicit .dsg file; play/record/benchmark a demo
./target/release/doom -loadgame 1
./target/release/doom -loadgame ./doomsav1.dsg
./target/release/doom -playdemo DEMO1
./target/release/doom -record run1 -warp E1M1
./target/release/doom -timedemo DEMO1 -nodraw

# Two local windows (Rust-Rust UDP; loopback ports)
./target/release/doom -nosound -nocapture -port 5028 -net 1 127.0.0.1:5029 -warp E1M1 -deathmatch -timer 1
./target/release/doom -nosound -nocapture -port 5029 -net 2 127.0.0.1:5028 -warp E1M1 -deathmatch -timer 1
```

On Windows use `.\target\release\doom.exe` (and `testdata\wads\DOOM.WAD`);
on macOS/Linux use `./target/release/doom` (or put the target directory on
`PATH`).

### In-game settings

Press `Esc` for the main menu, then choose **Options**. The original Doom
options (End Game, Messages, Detail, Screen Size, Mouse Sensitivity, Sound
Volumes) remain in place, and the port adds:

- **VIDEO** — Resolution (`320x200` through `7680x4320`, including 16:9,
  16:10, ultrawide, common Retina panel modes such as `2880x1800`,
  `3024x1964`, `3456x2234`, 5K/6K/8K, plus the current monitor's exact
  physical resolution inserted automatically for HiDPI/Retina displays),
  Aspect (Widescreen / Classic 4:3 pillarbox), Fit (Fit / Integer / Stretch),
  Fullscreen, Max FPS (30–240 or Uncapped), Interpolation, Gamma, Renderer
  (Software / GPU), and Filter (Nearest / Sharp / CRT / Scanlines / Green /
  Amber). Change values with `Left`/`Right` (or `Enter`). The two added
  rows on the first-tier Options page (`VIDEO`, `CONTROLS`) reuse the
  original Doom `M_*` menu lettering (13 px capitals + 10 px small capitals
  with STTNUM digits); the second-tier Video/Controls/Remap/Sound pages and
  their hints use the original red STCFN font, keeping all rows above the
  normal status-bar backdrop.
- **CONTROLS** — Mouse Sensitivity, Mouse Capture (same toggle as `Alt+M`),
  Mouselook (off by default; toggle with `Enter` or `Left`/`Right`), Invert Y,
  Look Sensitivity, Control Layout (Arrows / WASD / Custom), and Remap
  Controls. The WASD preset maps `W`/`S` to forward/backward, `A`/`D` to
  strafe left/right, and keeps the arrow keys turning; selecting it is
  persisted through the normal `key_*` config entries. Remap Controls opens
  the 10 gameplay actions (move, turn, strafe, fire, use, strafe modifier,
  run); select an action, press the new key (conflicts swap bindings), or
  `Esc` to cancel. Menu/HUD keys (`Esc`, `Enter`, `Tab`, `Backspace`,
  `-`/`=`, `Pause`, `F1`–`F12`) are reserved and cannot be bound.
- **SOUND** (`F4` or Options → Sound) — SFX Volume, Music Volume, and Sound
  Channels (1–8 logical channels).

All menu settings are applied immediately and saved to `.doomrc` on clean
exit. On HiDPI/Retina monitors the initial window is sized to fit the current
monitor's logical bounds and the render target can match the panel's physical
pixels in fullscreen for crisp 1:1 output. Network-specific settings will live
in a separate menu later; chat macros remain configurable via
`chatmacro0`–`chatmacro9` in `.doomrc`.

### Optional M8 features (GPU presentation, filters, mouselook)

Everything in M8 is **opt-in and off by default**; the software renderer,
nearest-neighbor softbuffer presentation, and vanilla controls remain the
canonical parity path. Default demo traces and 320x200 frame hashes are
unchanged.

- **GPU presentation backend** — `-renderer gpu` (or Video → Renderer, config
  `renderer gpu`). The software renderer still produces the palette-indexed
  frame; wgpu uploads that indexed texture and a 256-entry palette texture and
  performs palette lookup, fit/aspect scaling, and optional filters in a WGSL
  shader. It supports every internal resolution/aspect/fit mode and
  resize/fullscreen/HiDPI. If no usable GPU adapter/surface is available it
  logs a warning and falls back to software; switch back with `-renderer
  software` or the in-game Video toggle.
- **Presentation filters** — `-filter nearest|sharp|crt|scanlines|green|amber`
  (or Video → Filter, config `filter ...`). Filters run only after the
  indexed frame is complete (CPU path for the software backend, WGSL shader
  for GPU): `sharp` is sharp-bilinear, `crt` adds scanlines + an RGB aperture
  mask, `scanlines` darkens odd rows, and `green`/`amber` are monochrome
  palette effects. They never change game/UI frames, golden hashes, headless
  renders, or `-timedemo`.
- **Mouselook** — `-mouselook` (config `mouselook 1`), `-mouselook_invert`
  (`mouselook_invert`), and `-mouselook_sensitivity 0-9`
  (`mouselook_sensitivity`), also in Options → Controls. Mouse Y controls
  camera pitch (+/-22.5°, rendered with y-shear) and direct vertical aim slope
  instead of vanilla autoaim; **this changes gameplay and is not a
  vanilla-parity mode**. Autoaim is untouched when off. Mouselook is
  automatically disabled for demo playback/recording, `-timedemo`, and
  network games, and pitch resets on toggle-off/new game/load.

### Release package (build + archive)

```sh
# Builds release and writes dist/doom-<version>-<platform>.zip
cargo package-doom
# or use an existing target/release binary:
cargo package-doom --no-build
# custom output directory:
cargo package-doom --output-dir dist
```

`cargo package-doom` is a workspace Cargo alias (defined in
`.cargo/config.toml`) that runs the `doom-package` tool crate in `tools/package/`.
It is pure Rust (no Python or external zip utility required) and creates a valid
ZIP with the directory entries. The archive is named
`doom-<version>-<platform>.zip` (for example
`doom-0.1.0-macos-aarch64.zip`) and contains:

```text
doom-<version>-<platform>/
  doom(.exe)
  main_wads/      # empty: put main IWADs here (DOOM.WAD, DOOM2.WAD, ...)
  custom_wads/    # empty: put PWAD mods/extensions here (*.wad)
  README.md
  README.TXT
  LICENSE.TXT
```

Extract the archive anywhere and place your WADs into `main_wads/` and
`custom_wads/` beside the executable. The archive never bundles WAD files.

### GitHub Releases (automated)

`.github/workflows/release.yml` builds release archives for every supported
platform and publishes them as a GitHub Release:

- `doom-<version>-linux-x86_64.zip`
- `doom-<version>-windows-x86_64.zip`
- `doom-<version>-macos-x86_64.zip` (Intel)
- `doom-<version>-macos-aarch64.zip` (Apple Silicon, cross-compiled on the
  reliable Intel macOS runner)
- `SHA256SUMS.txt`

Create a release either by pushing a version tag matching `Cargo.toml`
(`[workspace.package] version`):

```sh
git tag v0.1.0
git push origin v0.1.0
```

or manually from GitHub Actions → **Release** → **Run workflow** with
`tag = v0.1.0`. The workflow builds each archive with
`cargo package-doom --target <triple>`, verifies the tag matches the workspace
version, and creates or updates the GitHub Release with all archives and
checksums. WADs are never uploaded.

### Verification commands

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

# Sound-mixer golden check (synthetic PCM, no WAD needed)
cargo test -p doom-engine --lib sound::

# C-oracle demo parity (Docker required; registered DOOM.WAD required)
./tools/oracle/oracle.sh all
# optional explicit WAD path (uppercase or lowercase filename)
WAD=/path/to/DOOM.WAD ./tools/oracle/oracle.sh all

# Regenerate the sndserv mixer fixture (writes atomically, prints sha256)
./tools/oracle/oracle.sh audio-golden
```

Expected oracle output is `MATCH` for DEMO1–DEMO3 on every compared trace field
(see `tools/oracle/README.md`). WAD-dependent cargo tests skip cleanly when no
IWAD is present.

## IWADs and test assets

You must supply your own legally obtained Doom IWAD; no WAD or demo files are
included or committed.

- Place a registered **`DOOM.WAD`** in `testdata/wads/` for local tests and the
  C oracle. Optional IWADs (`DOOM1.WAD` shareware, `DOOMU.WAD`, `DOOM2.WAD`,
  `DOOM2F.WAD`, `PLUTONIA.WAD`, `TNT.WAD`) may sit alongside it.
- `DOOM_TEST_WADS=/path/to/wads` overrides `testdata/wads/` for cargo tests.
- `DOOMWADDIR=/path/to/wads` overrides the interactive IWAD search path.
- `-iwad <file|dir>` selects a specific IWAD file or directory to search before
  the standard locations (a bare `.wad` argument is also accepted).
- **Runtime folders:** the executable looks for IWADs in `main_wads/` (next
  to the executable, in the current directory, and in the per-OS data dir) and
  auto-loads every `*.wad` from `custom_wads/` in sorted filename order as
  `-file`-style mods/extensions. Put main IWADs in `main_wads/`, mods/PWADs in
  `custom_wads/`. Explicit `-file` PWADs are loaded after the `custom_wads/`
  files. Per-OS data directories are searched too; see
  [Platform paths and search order](#platform-paths-and-search-order).

Asset discovery details:

- **Tests** scan `testdata/wads/` (or `$DOOM_TEST_WADS`) case-insensitively for
  `.wad`/`.WAD` files, sort paths, and use the first one. `DOOM.WAD` sorts first;
  the demo/render golden fixtures in `tests/golden/` target the registered
  `DOOM.WAD` DEMO1–DEMO3 (E1M5 / E2M2 / E3M5). Use registered `DOOM.WAD` for
  the full golden suite; WAD-independent tests still run without it.
- **Interactive IWAD probing** follows the original C `IdentifyVersion` order
  using the probe names `doom2f.wad`, `doom2.wad`, `plutonia.wad`, `tnt.wad`,
  `doomu.wad`, `doom.wad`, `doom1.wad`, matched case-insensitively on all
  platforms (so `DOOM.WAD` is found on Linux too).
- **Headless convenience commands** (`--wad-info`, previews, `--render-frame`,
  etc.) with no WAD argument use the same runtime search order (`$DOOMWADDIR`,
  `main_wads/` folders, current/executable directory, per-OS data dir); they
  do not scan `testdata/wads/` implicitly. Pass an explicit path if your IWAD
  lives elsewhere. Cargo tests and the oracle still use `testdata/wads/` /
  `DOOM_TEST_WADS` and are unaffected.
- **Oracle scripts** require a registered WAD. `tools/oracle/oracle.sh`
  prefers `testdata/wads/DOOM.WAD` and falls back to lowercase
  `testdata/wads/doom.wad`; override with `WAD=/path/to/DOOM.WAD`. The wrapper
  bind-mounts the selected file as `/wads/DOOM.WAD` and the container copies it
  to lowercase `doom.wad` because the C probe is case-sensitive.
- **Never commit WADs or demos.** `.gitignore` excludes `testdata/wads/*.wad`,
  `testdata/wads/*.WAD`, `testdata/demos/*.lmp`, `testdata/generated/`,
  `main_wads/`, `custom_wads/`, `dist/`, and root-level `*.lmp` / `*.dsg`
  recordings and saves.

## Controls

Default bindings follow the original Linux Doom `.doomrc` defaults and can be
changed in the config file or Options menu.

| Action | Default |
|---|---|
| Move forward / back, turn left / right | Arrow keys |
| Strafe modifier | Right Alt (hold + arrows) |
| Strafe left / right | `,` / `.` |
| Run | Right Shift |
| Fire | Right Ctrl or left mouse button |
| Use / open | Space |
| Mouse | Relative X turns; left button fires, middle button strafes, right button moves forward (C defaults) |
| Pause | `Pause` key (toggles pause; broadcast to peers in a netgame) |
| Menu | `Esc` opens/closes the main menu; arrows navigate, `Enter` activates, `Backspace`/`Esc` backs out |
| Screen size | `-` / `=` (in level view) |

Function keys and modern shortcuts:

| Key | Action |
|---|---|
| `F1` | Help / Read This |
| `F2` | Save game menu (6 slots) |
| `F3` | Load game menu (6 slots) |
| `F4` | Sound options menu |
| `F5` | Toggle low-detail rendering |
| `F6` | QuickSave immediately to the dedicated quick slot (`doomsav6.dsg`) |
| `F7` | End game (confirm) |
| `F8` | Toggle on-screen messages |
| `F9` | QuickLoad immediately from the quick slot |
| `F10` | Quit confirmation |
| `F11` | Cycle gamma correction (C parity) |
| `F12` | Spy mode: cycles the viewed player in multiplayer co-op; single-player shows a message; disabled in deathmatch |
| `Tab` | Toggle automap in a level |
| `Alt+Enter` | Toggle windowed / borderless fullscreen |
| `Alt+M` | Toggle relative mouse capture (also `-nocapture` at startup) |

On macOS, while gameplay owns the focused, mouse-captured window (including
fullscreen), the port temporarily applies AppKit presentation options that
suppress `Cmd+Tab`, Mission Control/Spaces (`Ctrl+Left`/`Ctrl+Right`),
Mission Control (`Ctrl+Up`), App Exposé (`Ctrl+Down`), Spotlight, and
`Cmd+H`; the Dock auto-hides in windowed play.
Opening the menu or pause, releasing mouse capture (`Alt+M`), or losing focus
restores normal macOS shortcuts immediately. Force Quit and logout/restart
remain available.

While the automap is open: `F` toggles follow mode (when off, arrow keys pan),
`G` toggles grid, `0` toggles big-map zoom, `M` places a mark, `C` clears
marks, `-`/`=` zoom, and typing `IDDT` cycles line/thing reveal. In follow mode
the movement keys still drive the player.

Save-description entry accepts uppercase text, spaces, `-`, and `=`; `Enter`
confirms and `Esc` cancels.

## Command-line reference

Run `doom --help` (or `-?`/`-h`) for the built-in summary. Options are
case-insensitive, accept one or two leading dashes, and accept `-flag=value`
form as well as `-flag value`. A bare `.wad` positional argument is treated as
the IWAD. `@file` response files are expanded recursively before any command
runs (whitespace-separated tokens, double quotes for paths with spaces, nesting
depth limit 8).

### Interactive / startup flags

| Flag | Description |
|---|---|
| `-iwad <file\|dir>` | Explicit IWAD file or directory to search first |
| `-file <pwad>...` | Load PWADs after the IWAD (C parity: shareware rejects `-file`; registered IWAD must pass C's 23-lump check; a missing PWAD warns and continues) |
| `-warp <map>` / `-warp <ep> [map]` | Start map: label (`E1M1`, `MAP07`) or numeric (`-warp 2 3` = E2M3, `-warp 7` = MAP07 on commercial). Clamped like C `G_InitNew` |
| `-episode <N>` | Start episode 1-based (retail 1–4, registered 1–3, shareware 1); clamped |
| `-skill <1-5>` | 1 = baby, 2 = easy, 3 = medium, 4 = hard, 5 = nightmare |
| `-nomonsters` | No monsters (`-nomonsters` C parity) |
| `-fast` | Fast monsters (C parity) |
| `-respawn` | Respawning monsters (C parity) |
| `-turbo [scale]` | Turbo movement percentage; no argument = 200, clamped to 10–400, C `atoi` parsing |
| `-config <path>` | Use a specific `.doomrc`-format config file |
| `-loadgame <slot\|path>` | Load a save at startup: a path (existing file, contains a path separator, or ends in `.dsg`) or a slot digit resolved via the save search order |
| `-record <name>` | Record a demo to `<name>.lmp` in the current directory |
| `-maxdemo <N>` | Demo recording buffer size in KiB (default 128 KiB = C `0x20000`) |
| `-playdemo <name>` | Play a demo lump (e.g. `DEMO1`) or `.lmp` file; single-player demos only |
| `-timedemo <name>` | Run a demo synchronously, bypassing rendering/vsync; prints C-style `Error: timed N gametics in M realtics` and exits 255 |
| `-res <WxH>` / `-resolution <WxH>` | Internal render resolution |
| `-width <W>` / `-w <W>`, `-height <H>` | Internal render width/height (clamped 64–7680 × 48–4320; supports Retina/5K/6K/8K panels) |
| `-preset <name>` | Named resolution preset (see below) |
| `-2` / `-3` / `-4` | Legacy C screen multipliers, mapped to internal resolutions 640×400 / 960×600 / 1280×800 |
| `-aspect <widescreen\|pillarbox>` | Widescreen extends horizontal FOV; pillarbox keeps 4:3 framing (aliases: `wide`/`fov`/`extend`, `4:3`/`43`/`classic`/`pillarbox43`) |
| `-fit <fit\|integer\|stretch>` | Presentation scaling mode (aliases: `aspect`/`letterbox`, `int`/`pixel`, `fill`) |
| `-fullscreen` / `-fs` | Start in borderless fullscreen (accepts `=1`/`=0`); `-windowed` forces windowed |
| `-screenblocks <3-11>` | Status-bar/screen-size blocks (default 9; 11 hides the status bar) |
| `-detail <0-2>` | Detail level (0 normal, 1/2 low-detail; F5 toggles) |
| `-maxfps <0-1000>` | Presentation rate cap (default 120, capped by monitor refresh; 0 = uncapped) |
| `-interpolate[=bool]` / `-nointerpolate` | Enable/disable presentation-only camera and sector-height interpolation (enabled by default) |
| `-renderer <software\|gpu>` | M8 presentation backend (default `software`; `gpu` uses wgpu palette/filter shader presentation, falls back to software if unavailable) |
| `-filter <nearest\|sharp\|crt\|scanlines\|green\|amber>` | M8 presentation-only post-process filter (default `nearest`; aliases: `sharp-bilinear`, `gameboy`, `palette-green`, `palette-amber`) |
| `-mouselook[=bool]` / `-nomouselook` | M8 opt-in free-look/pitch mouse control (default off; auto-disabled for demos/recording/netplay and `-timedemo`) |
| `-mouselook_invert[=bool]` / `-nomouselook_invert` | Invert mouselook Y (alias `-invert_y`; default off) |
| `-mouselook_sensitivity <0-9>` | Mouselook vertical sensitivity (default 5, clamped; alias `-look_sensitivity`) |
| `-show_messages <bool>` | Show pickup/status messages |
| `-mouse_sensitivity <0-9>` | Mouse sensitivity (clamped) |
| `-sfx_volume <0-15>` / `-music_volume <0-15>` | Sound/music volume (clamped; music is a dummy backend as in C) |
| `-nosound` | Disable audio output (simulation sound/RNG behavior is unchanged) |
| `-nocapture` | Start with relative mouse capture off |

Resolution presets (`-preset`, case-insensitive; `16:10-` prefix accepted):
`320x200` (parity baseline), `640x400`, `800x600`, `1024x768`, `1280x800`,
`1280x720`, `1440x900`, `1600x1200`, `1920x1080`, `1920x1200`, `2560x1080`,
`2560x1440`, `2560x1600`, `2880x1800`, `3024x1964`, `3456x2234`, `3840x2160`,
`3840x2400`, `5120x2880`, `6016x3384`, `7680x4320`, plus aliases such as
`720p`, `1080p`, `1440p`, `4k`, `5k`, `6k`, `8k`, `16:10`, `wxga`, `wxga+`,
`uxga`, `wuxga`, `wqxga`, `qhd`, `uhd`, `ultrawide`, `classic`, `svga`, `xga`,
`hd`, `fhd`. Unknown presets are an error; arbitrary `-res WxH` values are
also accepted within the 64–7680 × 48–4320 clamp.

### Multiplayer flags

| Flag | Description |
|---|---|
| `-net <player 1-4> <host>...` | Start a network game. Player number is 1-based console player; remote hosts (excluding self) are `host` or `host:port`, at least one and at most 4 total nodes |
| `-port <N>` | Local UDP port (non-zero; default 5029). Also the default port for bare host names |
| `-dup <1-9>` | Tic duplication factor (clamped 1–9) |
| `-extratic` | Send an extra tic per packet (C parity) |
| `-deathmatch` / `-altdeath` | Deathmatch / altdeath (otherwise co-op) |
| `-timer <minutes>` | Deathmatch level time limit in minutes |
| `-avg` | Use the classic 20-minute deathmatch timer when `-timer` is absent |

`-net` cannot be combined with `-playdemo`, `-timedemo`, `-loadgame`, or
`-record`. Player 1 is the setup leader: its skill/map/mode/timer/ticdup
settings are negotiated during the `RDSU` setup handshake (30 s timeout) and
applied by all peers. Example for two local windows:

```sh
cargo run --release -p doom -- -nosound -nocapture -port 5028 -net 1 127.0.0.1:5029 -warp E1M1 -deathmatch -timer 1
cargo run --release -p doom -- -nosound -nocapture -port 5029 -net 2 127.0.0.1:5028 -warp E1M1 -deathmatch -timer 1
```

This is a Rust-Rust protocol only (see `doc/known-differences.md`).

### Accepted legacy / no-op flags

`-devparm`, `-nodraw`, `-noblit`, `-debugfile`, `-cdrom`, `-shdev`, `-regdev`,
`-comdev` are parsed and ignored. `-statcopy [value]` and `-wart [a b]` consume
their optional/expected arguments and are ignored. Unknown options fail with
`Error: unknown option -...` and exit code 255.

## Headless commands

These commands never open a window or audio device. Fatal errors print
`Error: ...` to stderr and exit with code **255** (matching C `I_Error`);
success exits 0.

| Command | Description |
|---|---|
| `--wad-info [<wad>]` | Print WAD source/lump summary and map labels (`status` is a legacy alias that also prints a status line) |
| `--validate-maps [<wad>]` | Parse and validate every map lump |
| `--spawn-preview <map> [<wad>]` | Load a map, spawn things, run 35 tics, print summary |
| `--map-preview <map> [<wad>] [<out.bmp>]` | Write a 1000×1000 top-down BMP (default `testdata/generated/<map>.bmp`) |
| `--walk-preview <map> [<wad>] [<out.bmp>]` | Simulate forward movement and write a map/trail BMP |
| `--shoot-preview <map> [<wad>] [<out.bmp>]` | Spawn a target, fire the pistol, write a BMP |
| `--monster-preview <map> [<wad>] [<out.bmp>]` | Spawn a possessed, simulate 250 tics, write a BMP |
| `--play-demo <DEMO1\|file.lmp> [<wad>]` | Play a single-player demo and print tic count and final trace hash |
| `--render-frame <map> [options]` | Render one first-person frame (world only, or `--ui` composited HUD/UI) to BMP |
| `--render-demo-frame <DEMO1\|file.lmp> [options]` | Render one frame at `--tic N` during demo playback to BMP |
| `--render-bench <map> [options]` | Headless software-renderer benchmark; prints timing/throughput summary (no window/audio) |

Options for `--render-frame` / `--render-demo-frame`:
`--wad <wad>` (`--iwad`), `--preset <name>`, `--width W` (`--w`),
`--height H` (`--h`), `--aspect widescreen|pillarbox`, `--screenblocks N`
(`--blocks`, 3–11), `--detail 0|1|2`, `--tic N`, `--out <out.bmp>` (`--output`),
`--ui` (`--hud`; `--render-frame` only). The legacy `-res=WxH`, `-preset=NAME`,
`-preset NAME`, and `-2`/`-3`/`-4` spellings are also accepted by these two
commands. Without `--out`, output goes to `testdata/generated/`. Each render
prints `view_hash` and `frame_hash`.

`--render-bench` options (release M7):
`--render-bench <map> [--wad <wad>] [--preset <name>] [--width W --height H]
[--aspect widescreen|pillarbox] [--screenblocks N] [--frames N] [--warmup N]
[--mode world|ui]`. Use `--frames`/`--warmup` to measure steady-state frame
time at a chosen resolution and `--mode ui` to include HUD/UI compositing.

Examples:

```sh
cargo run --release -p doom -- --wad-info testdata/wads/DOOM.WAD
cargo run --release -p doom -- --play-demo DEMO1 testdata/wads/DOOM.WAD
cargo run --release -p doom -- --render-frame E1M1 --ui --preset 1280x720 --screenblocks 9 --out testdata/generated/E1M1-hud.bmp
cargo run --release -p doom -- --render-demo-frame DEMO1 --tic 60 --preset 800x600 --out testdata/generated/demo1-60.bmp
cargo run --release -p doom -- --render-bench E1M1 --preset 1920x1080 --frames 300 --warmup 30 --mode world
cargo run --release -p doom -- -timedemo DEMO1 -nodraw   # expect "Error: timed N gametics in M realtics", exit 255
```

## Configuration, saves, and demos

### Config file

The config uses the original `.doomrc` `key value` text format (tabs or
spaces, LF or CRLF, `#`/`;` comments, C-style decimal/hex/octal integers).
CLI flags override config values; on clean quit the resolved settings are
written back. Unknown keys (for example `sndserver`, `mousedev`) are preserved
verbatim when the file is rewritten. `chatmacro0` … `chatmacro9` additionally
configure the Alt+digit chat macros (stock C defaults are used when absent).

Recognized keys: `mouse_sensitivity`, `sfx_volume`, `music_volume`,
`show_messages`, `key_right`, `key_left`, `key_up`, `key_down`,
`key_strafeleft`, `key_straferight`, `key_fire`, `key_use`, `key_strafe`,
`key_speed`, `use_mouse`, `mouseb_fire`, `mouseb_strafe`, `mouseb_forward`,
`screenblocks`, `detaillevel`, `snd_channels`, `usegamma` (0–4), and the
port's `screen_width`, `screen_height`, `fullscreen`, `fit`, `aspect`,
`widen`, `max_fps`, `interpolate`, `capture_mouse`, `renderer` (default
`software`), `filter` (default `nearest`), `mouselook` (default off),
`mouselook_invert` (default off), and `mouselook_sensitivity` (default 5).

Defaults: 320×200, `fit`, `widescreen`, windowed, `max_fps` 120,
`interpolate` on, `capture_mouse` on, `renderer` software, `filter` nearest,
mouselook off, `screenblocks` 9, `detaillevel` 0, mouse sensitivity 5,
SFX/music volume 8, `snd_channels` 3, gamma 0, arrows + C key/mouse bindings.

### Saves

- Six menu slots: `doomsav0.dsg` … `doomsav5.dsg` (F2 Save / F3 Load).
- Dedicated quick slot 6: `doomsav6.dsg` (F6 QuickSave / F9 QuickLoad; hidden
  from the normal slot lists). Save from a netgame broadcasts the slot to peers.
- Native format is `RDOOMSV2` (description, metadata, CRC32, full state);
  `RDOOMSV1` saves remain loadable. Raw C Linux Doom 1.10 `.dsg` saves are
  imported read-only (C format quirks/omissions are mirrored; see
  `doc/known-differences.md`). Loading is validated and non-panicking; bad
  saves produce `Error:` and exit 255 on startup or show an error in-game.
- Loading checks the current directory for legacy `doomsavN.dsg` first, then
  the native save directory. If a legacy cwd save exists, new saves update
  that same file (keeping load/save resolution consistent); otherwise saves
  go to the native save directory. Slot paths and `-loadgame` behavior follow
  the table below.

### Demo recording/playback

- `-playdemo <DEMO1|file.lmp>` plays a single-player demo lump or `.lmp` file;
  multi-player/netgame demos are rejected.
- `-record <name>` writes a version-110 demo (C tic-command quantization and
  read-back, `-maxdemo` buffer reserve) to `<name>.lmp` in the current
  directory.
- `-timedemo <name>` runs synchronously for benchmarking and terminates with
  C's `Error: timed N gametics in M realtics` message and exit code 255.
- `-playdemo`/`-record`/`-timedemo` cannot be used with `-net`.

## Platform paths and search order

| Item | Linux | macOS | Windows |
|---|---|---|---|
| Config dir | `$XDG_CONFIG_HOME/doom/` (else `~/.config/doom/`); if `~/.doomrc` exists it takes precedence for read/write | `~/Library/Application Support/DOOM/` | `%APPDATA%\DOOM\` |
| Config file | `doomrc` in config dir, or legacy `~/.doomrc` (or `-config <path>`) | `.../DOOM/doomrc` | `%APPDATA%\DOOM\doomrc` |
| Data dir (WADs) | `$XDG_DATA_HOME/doom/` (else `~/.local/share/doom/`) | `~/Library/Application Support/DOOM/` | `%LOCALAPPDATA%\DOOM\` (falls back to `%APPDATA%\DOOM\`) |
| Save dir | data dir (flat `doomsavN.dsg`) | `~/Library/Application Support/DOOM/saves/` | `%LOCALAPPDATA%\DOOM\saves\` |
| Legacy saves | `$PWD/doomsavN.dsg` (preferred on load/save if present) | same cwd fallback | same cwd fallback |

Resolution rules:

- **Config**: explicit `-config <path>`, otherwise on Linux an existing
  `~/.doomrc`, otherwise the native config path. Parent directories are created
  on save.
- **Saves**: if `$PWD/doomsavN.dsg` exists it wins over the native save path;
  new saves update that legacy file when present, otherwise the native save
  directory is used (atomic temp-file + rename).
- **IWAD search**: explicit `-iwad <file>` (any filename) or `-iwad <dir>`
  (searched first); otherwise directories in order `$DOOMWADDIR`,
  `main_wads/` next to the executable / current directory / per-OS data dir,
  then current directory, executable directory, per-OS data directory. Each
  directory is probed in the C `IdentifyVersion` order `doom2f.wad`,
  `doom2.wad`, `plutonia.wad`, `tnt.wad`, `doomu.wad`, `doom.wad`, `doom1.wad`
  matched case-insensitively on all platforms (see
  [IWADs and test assets](#iwads-and-test-assets)). There is no implicit
  `testdata/wads/` fallback.
- **Custom mods**: `custom_wads/` directories (next to the executable, current
  directory, per-OS data dir) are scanned for regular `*.wad` files, sorted
  case-insensitively by filename, and appended to the IWAD in that order
  (followed by explicit `-file` PWADs). This applies to interactive launches
  and `-timedemo`; headless preview/render commands remain deterministic and
  only load the explicitly selected IWAD/PWADs.

## Exit codes and errors

- `0`: success (including normal window close/quit).
- `255`: fatal CLI/engine/save/WAD error, or the expected `-timedemo`
  completion message. Fatal panics are routed through the same path.
- All fatal messages start with `Error: ` on stderr.
- Audio device failure is non-fatal: a warning is printed and the game
  continues silently.
