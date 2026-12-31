# Known differences and limitations

This page documents intentional differences between the Rust port and the
original Linux Doom 1.10 C release, plus remaining limitations of the M7
release. For the verification procedure see `doc/manual-checks.md`; for the
C-oracle harness see `tools/oracle/README.md`.

## Parity fixes present in this release

These are **not** missing and are covered by tests/parity checks:

- Raw C Linux Doom 1.10 `.dsg` saves can be imported (`-loadgame <path>` and
  save slots; read-only import into the Rust engine).
- Exact C `M_Random` wipe behavior, the C `buttonlist[0].soundorg` switch
  sound-origin quirk, the cast attack-sound table, and repeated `-fast`
  load-history persistence (including save files) are implemented.
- Network save broadcast and network text chat are implemented over the
  Rust-Rust UDP protocol.
- `--render-bench` headless renderer benchmark and the CI matrix
  (Linux/macOS/Windows + Rust 1.88 MSRV job) are present.

## Multiplayer

- **Rust-Rust UDP only.** Game packets use the original C `NORMALUNIX`
  `doomdata_t` layout/flags and lockstep rules (`BACKUPTICS=12`, retransmit,
  `ticdup`, `-extratic`, consistency probes), but setup uses a Rust-specific
  `RDSU` Announce/Ack/Confirm handshake carrying skill/map/mode/timer/ticdup
  options. Original C Linux Doom clients cannot join a Rust game, and the Rust
  port cannot join a C game. There is no IPX, serial, or modem driver
  (`ipx/`, `sersrc/` are reference-only).
- **IPv4 UDP, up to 4 players.** Sockets bind `0.0.0.0:<port>` (default 5029)
  and resolve IPv4 remote addresses; IPv6-only hosts are not supported. There
  is no NAT traversal, encryption, authentication, reconnect, or late join.
  Peak hub/spoke traffic is plain UDP like C.
- **No netdemo playback.** A demo whose header marks multiple players
  (`playeringame` beyond player 1) is rejected by `-playdemo`/`--play-demo`.
  `-record` and `-loadgame`/`-playdemo`/`-timedemo` are rejected together with
  `-net`, matching C's prohibition on recording or loading during netplay.
- **No `.dsg` file transfer over the network.** Saving in a netgame broadcasts
  the save slot command in the tic stream (C `BTS_SAVEGAME`); every peer writes
  its own local `doomsavN.dsg` file. Savegame bytes never cross the network.
  The save description is not transmitted: the saving peer uses its local
  description, and other peers fall back to the C `"NET GAME"` description
  semantics.
- **Chat is text-only.** Chat characters travel in `TicCmd.chat_char` like C
  (broadcast and destination keys in 3–4 player games, `Enter` to send,
  `Esc` to cancel). There is no voice chat or persistent chat log.
- **Disconnect behavior.** Clean quits send EXIT packets (best effort, so UDP
  loss can leave peers waiting until retransmit timeout like C); remote leaves
  show "Player N left the game". Unfocused/occluded network windows keep
  running background frames (capped at 60 Hz) so lockstep continues.

## Saves and demos

- **Native save format differs.** The port writes `RDOOMSV2` (description,
  metadata, CRC32, full state) and reads `RDOOMSV2` and older `RDOOMSV1`. The
  original C Linux Doom cannot load `RDOOMSV2` saves, and the port does not
  write C `.dsg` files.
- **C `.dsg` import is read-only and follows C semantics.** C saves are raw
  32-bit Linux Doom 1.10 struct dumps. On import, fields the C format does not
  store (RNG index, level totals, button state, `validcount`s, and similar)
  cannot be recovered and use C-equivalent defaults. C save/load omissions are
  mirrored rather than fixed: fireflicker light state and stasis platforms
  lose state across a C `.dsg` save/load, and the importer reproduces that
  behavior.
- **Game mode comes from the running IWAD.** A C `.dsg` stores skill,
  episode, map, and player flags, not which IWAD/game mode produced it. Load
  C saves with the matching IWAD (for example, do not load a DOOM 2 save while
  running `DOOM.WAD`). The running IWAD determines the mode.
- **Import compatibility is limited to Linux Doom 1.10 32-bit `.dsg` layout.**
  DOS/other source-port save formats and malformed/truncated saves are
  rejected with an error (exit 255 at startup, or an in-game error), never a
  panic.
- **Descriptions are not byte-limited like C.** `RDOOMSV2` stores a
  UTF-8/string description with validation; the logical save-menu text entry
  keeps the classic uppercase style. C save descriptions are fixed 24-byte
  fields.
- **Demo support is single-player only.** DEMO1–3 (formats 109/110) match the
  C oracle tic-for-tic and frame-for-frame at 320×200, and `-record` emits
  version-110 demos with C quantization/read-back and `maxdemo` reserve.
  Multi-player/netgame demos are not playable (`-playdemo` rejects them).
  `-record` writes `<name>.lmp` in the current working directory. `-timedemo`
  goes through the same synchronous benchmark path and terminates with C's
  `Error: timed N gametics in M realtics` and exit code 255; realticks are
  host-dependent.

## Audio and music

- **Music remains a dummy/no-output backend**, exactly like Linux Doom 1.10 in
  this source tree: MUS/IMF playback is not synthesized. Music state, volume
  settings, and transitions are tracked for C behavior/demo RNG parity, but no
  music is audible. Sound effects are mixed in-process at 11,025 Hz stereo
  16-bit in 512-frame blocks with the original 8-channel `sndserv` math and
  resampled to the device rate.
- **No external `sndserver`, OSS, GUS, or MIDI support.** Audio uses `cpal`
  (ALSA/PipeWire/PulseAudio, CoreAudio, WASAPI).
- **Audio failures are non-fatal.** If no output device is available at
  startup, a warning is printed and the game runs silently. If the device is
  lost mid-session, an error is logged and the game continues without sound;
  the stream is not reopened automatically. `-nosound` disables audio output
  while still draining simulation sound commands so RNG/demo behavior is
  identical with and without sound.
- **`snd_channels`** is clamped to 1–8 logical channels (default 3), matching
  the mixer limit.

## Rendering and presentation

- **M8 GPU/filter/mouselook features are opt-in and off by default.** The
  default path is the 8-bit palette-indexed software renderer + softbuffer +
  nearest scaling + vanilla input, and keeps the M7 demo traces/320x200 frame
  hashes bit-identical. `renderer gpu` (wgpu 27) is a GPU **presentation**
  backend: the software renderer still produces the indexed frame; the GPU
  performs palette lookup, fit/aspect scaling, and filters in WGSL. It is not
  a GPU world rasterizer; each frame's indexed buffer is uploaded, and large
  internal resolutions/filters can cost more CPU/GPU bandwidth than the
  nearest softbuffer path. If adapter/surface creation fails, the app logs a
  warning and falls back to software automatically.
- **Presentation filters are presentation-only.** `filter=nearest|sharp|crt|scanlines|green|amber`
  (CPU for the software backend, shader for GPU) runs after the indexed frame
  is complete and is not applied to golden frame hashes, headless
  `--render-frame` BMP output, or `-timedemo`. Default `nearest` matches the
  M7 presentation exactly; non-nearest filters intentionally change only what
  is shown on screen.
- **Mouselook is a non-vanilla gameplay option.** When enabled, mouse Y drives
  a clamped +/-22.5-degree pitch (y-shear rendering) and direct vertical aim
  slope for player hitscan/missiles instead of autoaim, so weapon aim and
  gameplay differ from C parity. It is automatically disabled for demo
  playback/recording, `-timedemo`, and network games; the pitch is client-local
  and not stored in saves. With mouselook off, vanilla autoaim/aim behavior is
  unchanged.
- **No vsync on the software backend; GPU uses AutoVsync when available.**
  Software presentation uses `softbuffer` with timed frame pacing capped by
  `-maxfps` (default 120, clamped to the current monitor refresh rate when
  known; `-maxfps 0` is uncapped), so tearing is possible depending on the
  compositor/GPU driver. The optional GPU backend requests `AutoVsync`.
  Neither backend switches display modes or uses exclusive fullscreen.
  `Alt+Enter` toggles borderless fullscreen on the current monitor.
- **C-oracle frame parity is only 320×200 world frames.** The Docker C oracle
  compares `R_RenderPlayerView` output (walls, flats, sky, masked textures,
  sprites, psprites) at 320×200. Status bar/HUD, menus, automap, melt wipes,
  intermission/finale, and palette tinting are not drawn by the oracle; they
  are verified by Rust golden/unit tests and manual checks. High-resolution
  and widescreen modes are likewise verified in Rust tests/manual checks, not
  against C frame hashes.
- **High-resolution and widescreen are presentation-only.** Internal
  resolutions up to 7680×4320 and aspect policies (`widescreen` horizontal FOV
  extension or `pillarbox` 4:3 framing), fit modes (`fit`, `integer`,
  `stretch`), interpolation, camera/sector-height smoothing, and native
  automap rasterization never alter simulation tics, RNG, saves, or demo
  traces. Logical UI stays 320×200 and is composited/scaled over the target
  (status bar anchored bottom and centered in widescreen with its side flanks
  filled by the tiled `FLOOR7_2`/`GRNROCK` border flat, tiled border for
  reduced views). Pixel layout at high resolution/widescreen is a port design
  choice, not C-identical output. On HiDPI/Retina monitors the Video menu also
  merges the current monitor's physical resolution (`MonitorHandle::size`)
  into the resolution cycle for exact native fullscreen output, the initial
  window is clamped proportionally to 90% of the monitor's logical bounds,
  the added `VIDEO`/`CONTROLS` rows on the first-tier Options page are
  composed at runtime from original `M_*` menu patches (caps + small caps,
  1 px outline, `STTNUM` digits) with the status bar hidden behind that
  extended page; second-tier Video/Controls/Remap/Sound pages and their
  hints use the original red STCFN font and stay above the status bar.
- **`-2`/`-3`/`-4` semantics differ.** C used these to size the X11 window
  while rendering internally at 320×200; the port maps them to true internal
  render resolutions 640×400 / 960×600 / 1280×800. 320×200 remains the
  byte-exact parity baseline.
- **Interpolation is enabled by default** for 60/120 Hz presentation
  (`-nointerpolate` / `interpolate 0` disables it). It blends camera pose and
  sector floor/ceiling heights between 35 Hz tics and is never written to
  saves or demo data.
- **Renderer performance differs.** Software-renderer frame times depend on
  CPU and target resolution; `-timedemo` is a throughput benchmark, not a
  cycle-accurate timing match.

## Input, window, and platform

- **Keyboard auto-repeat is dropped.** No synthetic key-down repeats are
  generated while a key is held. Continuous gameplay actions use held key
  state, but text entry (save descriptions, chat) and menu key-repeat do not
  auto-repeat.
- **Modern control presets/remapping are additions.** Options → Controls
  offers an optional `WASD` layout and an in-game keyboard remapping editor
  (`REMAP CONTROLS`) that reuses the original `key_*` config fields; the
  default remains the exact C arrow-key layout. Menu/HUD keys (`Esc`, `Enter`,
  `Tab`, `Backspace`, `-`/`=`, `Pause`, `F1`–`F12`) cannot be rebound.
- **No joystick/gamepad support.** Legacy `joyb_*`/`use_joystick` keys in an
  existing `.doomrc` are preserved as unknown config entries but have no
  effect.
- **Modern shortcuts and controls are additions.** `Alt+Enter`
  (fullscreen), `Alt+M` (mouse capture), `-nocapture`, `-iwad`, `-preset`,
  `-width`/`-height`, `-aspect`, `-fit`, `-maxfps`, `-interpolate`,
  and the `--...` headless commands do not exist in the C original. `F11`
  stays gamma and `F12` stays spy mode (C parity). Mouse capture is relative
  and may behave differently across compositors/Wayland. On macOS, active
  gameplay temporarily applies AppKit presentation options to suppress
  process switching/Mission Control/Spaces (`Cmd+Tab`,
  `Ctrl+Left`/`Ctrl+Right`, `Ctrl+Up`/`Ctrl+Down`), Spotlight, App Exposé,
  and `Cmd+H`; menu/pause,
  `Alt+M`, or focus loss restores normal shortcuts (Force Quit/logout remain
  available).
- **Legacy flags are parsed as no-ops.** `-statcopy` (C raw pointer argument)
  and its value, `-cdrom` (C Windows path hack; it does not change save
  paths), `-nodraw`, `-noblit`, `-devparm`, `-debugfile`, `-shdev`, `-regdev`,
  `-comdev`, and `-wart` with its two arguments are accepted and ignored.
  Unknown flags are rejected with `Error:` and exit 255.
- **`-file` restrictions follow C.** Shareware rejects `-file` with
  "You cannot -file with the shareware version. Register!". Registered IWADs
  must contain C's 23-lump authenticity list (including C's duplicate `e3m3` /
  missing `e3m2` typo) or fail with "This is not the registered version.".
  Retail/commercial IWADs have no such check. A missing PWAD prints the C
  warning and continues. As in C, `-file` appends PWADs after the IWAD.
- **IWAD probing is case-insensitive on all platforms.** Interactive,
  headless, and test discovery match the original probe names
  (`doom2f.wad`, `doom2.wad`, `plutonia.wad`, `tnt.wad`, `doomu.wad`,
  `doom.wad`, `doom1.wad`) in C priority order but ignore filename case, so
  an uppercase `DOOM.WAD` is found on Linux as well. The release layout uses
  `main_wads/` for IWADs and `custom_wads/` for auto-loaded PWAD mods
  (sorted `*.wad` files); `testdata/wads/` is test/oracle-only, not a runtime
  fallback.
- **Unsupported C runtime files.** `sndserver`, `mousedev`, `mousetype`, and
  other legacy `.doomrc` keys are preserved as unknown entries but unused.
  Config paths use native per-OS directories (with Linux `~/.doomrc` and cwd
  `doomsavN.dsg` legacy fallbacks) rather than always `$HOME/.doomrc` and cwd.
  See the platform paths table in `README.md`.
- **No packaging artifacts.** The build produces plain Cargo binaries
  (`target/release/doom`, `doom.exe`). There are no installers, macOS `.app`
  bundles, code-signed/notarized binaries, desktop entries, icons, or release
  archives.

## Scope notes

- Networked lockstep is tested with 2- and 3-player local UDP sessions; users
  are responsible for matching binaries/versions across peers. Save files and
  demo recordings are version-specific (`RDOOMSV2` is self-describing and
  validated; `RDOOMSV1` is read-only compatibility).
- `doc/rust-port-plan.md` lists the full milestone scope; M8 GPU
  presentation, filters, and mouselook are available as opt-in features (off
  by default, documented above).
