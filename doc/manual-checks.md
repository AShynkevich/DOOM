# Manual release verification checklist

Use this checklist for a release candidate on real **Linux**, **macOS**, and
**Windows** desktops. Automated gates (CI) cover formatting, clippy, tests,
and release builds; this page covers interactive, audio, display, and
multiplayer behavior that automated tests cannot fully exercise.

Conventions:

- Run commands from the repository root. Build once:
  `cargo build --release -p doom --locked`.
- `doom` below means `./target/release/doom` on Linux/macOS and
  `target\release\doom.exe` on Windows (PowerShell examples use
  `.\target\release\doom.exe`).
- Replace `testdata/wads/DOOM.WAD` with your registered IWAD path if different.
  The oracle/golden demo hashes below assume registered `DOOM.WAD`.
- Record each row as **Pass** or **Fail** (`[x]`). File a bug with OS, GPU/audio
  stack, display refresh/scale, command line, and steps for any failure.
- Use `-nosound` for display/multiplayer/window checks when audio is not the
  subject, so missing audio hardware does not mask other results.

## 0. Automated and build gates

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 0.1 | `cargo fmt --all -- --check` exits 0 | [ ] | [ ] |
| 0.2 | `cargo clippy --workspace --all-targets --locked -- -D warnings` exits 0 | [ ] | [ ] |
| 0.3 | `cargo test --workspace --locked` passes (no WAD: WAD tests skip; with registered `DOOM.WAD` in `testdata/wads/`: full golden suite passes) | [ ] | [ ] |
| 0.4 | `cargo build --release -p doom --locked` succeeds and produces `target/release/doom` (`doom.exe` on Windows) | [ ] | [ ] |
| 0.5 | `doom --play-demo DEMO1 testdata/wads/DOOM.WAD` prints `1710 tics` and `0x4b3424fda1ec42ae` | [ ] | [ ] |
| 0.6 | `doom -timedemo DEMO1 -nodraw` prints `Error: timed 1710 gametics in ... realtics` and exits with code 255 (check `echo $?` / `echo $LASTEXITCODE`) | [ ] | [ ] |
| 0.7 | `cargo test -p doom-engine --lib sound::` passes (sndserv golden PCM; no WAD needed) | [ ] | [ ] |
| 0.8 | `shasum -a 256 tests/golden/audio_mixer.pcm` (macOS) or `sha256sum tests/golden/audio_mixer.pcm` (Linux) equals `570ece2d3978831dec26ca5831325b672e523c1ebd79b74f2a05454ed7626cde` | [ ] | [ ] |
| 0.9 | `doom --wad-info testdata/wads/DOOM.WAD` and `doom --validate-maps testdata/wads/DOOM.WAD` succeed | [ ] | [ ] |
| 0.10 | `cargo package-doom` produces `dist/doom-<version>-<platform>.zip`; extracting it yields `doom(.exe)` plus empty `main_wads/` and `custom_wads/` folders and README/LICENSE files (no WAD binaries inside) | [ ] | [ ] |
| 0.11 | Put `DOOM.WAD` in extracted `main_wads/`, launch `doom(.exe)` with no `-iwad`/`DOOMWADDIR`; it starts (no `testdata/wads/` fallback). Put a PWAD mod as `*.wad` in `custom_wads/`; launch logs/loads it like `-file` in filename order | [ ] | [ ] |

## 1. Interactive smoke and controls

Run: `doom -nosound -iwad testdata/wads/DOOM.WAD` (title/demo loop) and
`doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3`.

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 1.1 | Title screen (`TITLEPIC`), CREDIT/HELP2 pages, and DEMO1–3 attract loop display at the correct aspect; any key opens the menu | [ ] | [ ] |
| 1.2 | Menu navigation with arrows/Enter/Esc; New Game → Episode → Skill starts a game; Nightmare shows the confirmation dialog | [ ] | [ ] |
| 1.3 | `-warp E1M1 -skill 3` starts directly in E1M1; `-warp 2 3` starts E2M3 on registered WAD; `-episode 2` starts E2M1 | [ ] | [ ] |
| 1.4 | Arrow keys move/turn; `,`/`.` strafe; Right Alt strafes with arrows; Right Shift runs; Right Ctrl and LMB fire; Space uses/opens doors; Pause toggles pause | [ ] | [ ] |
| 1.5 | HUD/status bar show health, armor, ammo, keys, and face updates; weapons switch (1–7 where available) and muzzle/psprite animations play; status bar layout matches `-screenblocks` | [ ] | [ ] |
| 1.6 | Shoot a barrel/wall/monster: puffs, blood, weapon sounds (when sound is enabled) and damage behave as expected; pickups update ammo/health/armor/messages | [ ] | [ ] |
| 1.7 | `-`/`=` change screen size between blocks 3 and 11; F5 toggles low-detail (blocky) rendering; F8 toggles messages; F1 opens help; F7 End Game returns to title; F10 quit confirmation exits cleanly | [ ] | [ ] |
| 1.8 | Sound effects play on fire/door/pickup/hurt with default audio (see section 4); volumes respond to `-sfx_volume 0..15` and the F4 sound menu | [ ] | [ ] |
| 1.9 | Closing the window exits cleanly and releases the mouse cursor | [ ] | [ ] |
| 1.10 | `Tab` automap: explored lines draw, player arrow moves/rotates; `F` follow, `G` grid, `0` big map, `M` mark, `C` clear marks, `-`/`=` zoom, `IDDT` reveal all work; movement keys still drive the player while following | [ ] | [ ] |
| 1.11 | `F11` cycles gamma through 5 levels with the gamma message and visible palette change; `F12` in single-player shows the spy-mode-only message (multiplayer cycling is checked in section 5) | [ ] | [ ] |
| 1.12 | Save smoke: `F2` → slot 1 → confirm, change state, `F3` → slot 1 restores; `F6` quick-saves and `F9` quick-loads without a dialog (full checks in section 2) | [ ] | [ ] |
| 1.13 | In-game settings: `Esc` → Options → `VIDEO` (or shortcut `V`) shows Resolution/Aspect/Fit/Fullscreen/Max FPS/Interpolation/Gamma; first-tier Options labels (`VIDEO`/`CONTROLS`) match vanilla `M_*` small-caps styling (13 px word-initial capitals + 10 px small capitals, 1 px dark outline; STTNUM numbers), while second-tier Video/Controls/Remap/Sound rows and hints use the compact original red STCFN font with no clipping/overlap and keep the status bar visible; Left/Right changes each value live (render target resizes, aspect/FPS/interpolation/gamma visibly update), no gameplay/demo desync; values survive clean restart in `.doomrc` | [ ] | [ ] |
| 1.14 | In-game settings: Options → `CONTROLS` (shortcut `C`) changes Mouse Sensitivity, toggles Mouse Capture (same behavior as `Alt+M`), toggles Mouselook/Invert Y with `Enter`/`Left`/`Right`, and edits Look Sensitivity; Backspace returns to Options | [ ] | [ ] |
| 1.14a | Controls → `CONTROL LAYOUT`: `Right` selects `WASD` (`W`/`S` forward/back, `A`/`D` strafe, arrows still turn), `Left` restores `ARROWS`; `REMAP CONTROLS` lists all 10 gameplay actions, `Enter` + a key rebinds it (colliding keys swap, reserved menu/F-keys are rejected, `Esc` cancels capture), custom bindings survive restart in `.doomrc`, and gameplay uses the new keys immediately | [ ] | [ ] |
| 1.15 | In-game settings: `F4`/Options → Sound shows SFX Volume, Music Volume, and Sound Channels sliders; changing channels 1–8 applies live without crashes and persists as `snd_channels` | [ ] | [ ] |

## 2. Saves, demos, and `.dsg` import

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 2.1 | F2 opens Save menu with 6 slots; enter a description (uppercase, spaces, `-`, `=`, Backspace, Esc cancel), select slot 1; `doomsav1.dsg` is written in the platform save directory; "Game Saved" message appears | [ ] | [ ] |
| 2.2 | Change position/health/ammo/weapon/doors, then F3 Load slot 1: state, level, inventory, weapon, open doors/floors, and monsters restore correctly (melt wipe plays) | [ ] | [ ] |
| 2.3 | F6 QuickSave writes `doomsav6.dsg` in the save directory without a dialog; after changing state, F9 QuickLoad restores immediately; F6/F9 do not appear as normal slots 0–5 in F2/F3 | [ ] | [ ] |
| 2.4 | Quick slot list: with no quick save, F9 shows "no quick save" message instead of crashing; F6 in title/demo shows the unavailable sound/message | [ ] | [ ] |
| 2.5 | Restart with `-loadgame 1`: loads slot 1 at startup; `-loadgame <path-to-dsg>` loads a file path directly | [ ] | [ ] |
| 2.6 | C `.dsg` import: place a raw Linux Doom 1.10 C save as `./doomsav3.dsg` (or pass it as `-loadgame ./doomsav3.dsg`) with the matching IWAD and run `doom -iwad testdata/wads/DOOM.WAD -loadgame ./doomsav3.dsg`; state loads correctly (map/player/monsters/doors), mirroring C save omissions (fireflicker lights / stasis plats) | [ ] | [ ] |
| 2.7 | Corrupt/truncated `.dsg`: `doom -iwad testdata/wads/DOOM.WAD -loadgame ./bad.dsg` prints `Error: ...` and exits 255 (no panic/backtrace) | [ ] | [ ] |
| 2.8 | `-record run1` from `-warp E1M1 -skill 3`: record a short demo, exit cleanly, verify `run1.lmp` exists; `doom -iwad testdata/wads/DOOM.WAD -playdemo run1` replays the same movement and ends cleanly; `-maxdemo 256` limits buffer size | [ ] | [ ] |
| 2.9 | `doom -iwad testdata/wads/DOOM.WAD -playdemo DEMO1` plays the attract demo single-shot and exits; multiplayer demo header or `-playdemo` of a netdemo is rejected with an error | [ ] | [ ] |
| 2.10 | `-record` in a netgame and `-net` with `-playdemo`/`-timedemo`/`-loadgame`/`-record` are rejected with `Error:` and exit 255 | [ ] | [ ] |

## 3. Display, pacing, HiDPI, and window behavior

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 3.1 | On a 60 Hz display: `-maxfps 60`, `-maxfps 120`, `-maxfps 0` — motion is smooth, game speed is 35 Hz normal (doors/lifts/weapon timing unchanged), no speed-up | [ ] | [ ] |
| 3.2 | On a 120 Hz (or 90/144 Hz) display: `-maxfps 120` renders smoothly above 35 Hz without speeding up simulation; `-nointerpolate` shows repeated 35 Hz poses, default interpolation smooths camera/doors | [ ] | [ ] |
| 3.3 | Monitor refresh cap: on a 60 Hz monitor `-maxfps 120` presents at ≤60 Hz (no busy-spin/CPU burn); `-maxfps 0` is uncapped | [ ] | [ ] |
| 3.4 | HiDPI/Retina scaling: macOS 2× Retina, Windows 125%/150%/200% display scaling, Linux 2× — initial window fits inside monitor logical bounds (e.g. 1920x1080 target on a 14" 3024x1964/2× Retina), image is sharp nearest-neighbor with no blur, correct aspect, cursor coordinates match mouse aim; Video → Resolution contains the monitor's physical native mode (e.g. 3024x1964) and fullscreen at that mode renders 1:1 | [ ] | [ ] |
| 3.5 | Window resize: drag-resize while switching between 4:3, 16:9, and tall/narrow aspect; image stays aspect-correct (`-fit fit`), integer scaling (`-fit integer`), or fills (`-fit stretch`) with black bars where expected | [ ] | [ ] |
| 3.6 | Minimize/restore and focus loss (Alt+Tab): single-player rendering pauses, no runaway catch-up or time jump on resume, held keys are dropped, mouse capture releases and re-grabs correctly | [ ] | [ ] |
| 3.7 | Multi-monitor: move window to a 60 Hz secondary monitor and restart (or toggle fullscreen there); refresh cap follows the current monitor; fullscreen starts on the current monitor without distorting aspect | [ ] | [ ] |
| 3.8 | `Alt+Enter` toggles borderless fullscreen and windowed at runtime; `-fullscreen` starts fullscreen; `-windowed` forces windowed; state persists in config after clean quit | [ ] | [ ] |
| 3.9 | `Alt+M` toggles mouse capture with on-screen message; `-nocapture` starts with capture off and gameplay still accepts movement/fire; opening menus/pause releases the cursor | [ ] | [ ] |
| 3.10 | No vsync expectation documented: look for tearing at uncapped/high frame rates; note compositor behavior in the result | [ ] | [ ] |
| 3.11 | macOS gameplay shortcut guard: while actively playing (mouse captured/focused, windowed or fullscreen), `Ctrl+Left`/`Ctrl+Right`, `Ctrl+Up`/`Ctrl+Down`, `Cmd+Tab`, Spotlight, and `Cmd+H` do not leave or hide the game (no Mission Control/App Exposé/Spaces switch); opening `Esc`/pause, `Alt+M`, or losing focus immediately restores them and the Dock; Force Quit remains available; other OSes unaffected | [ ] | [ ] |

## 4. Audio

Commands: `doom -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3` (present
device), `doom -nosound ...` (disabled), `doom -sfx_volume 0 ...` / `-sfx_volume 15 ...`.

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 4.1 | With a working output device: fire, doors, switches, pickups, monster sight/pain/death, player hurt/death all play; no crackle/underflow stalls in gameplay | [ ] | [ ] |
| 4.2 | `-sfx_volume 0` mutes SFX, `-sfx_volume 15` is loud; F4 Sound menu changes SFX/music volume and Sound Channels 1–8; `snd_channels` in config/menu changes concurrent sound limit behavior (no crash at bounds) | [ ] | [ ] |
| 4.3 | `-nosound`: no audio device is opened, game behaves identically (DEMO1 `--play-demo` hash unchanged; gameplay RNG/pickups identical) | [ ] | [ ] |
| 4.4 | Missing device (e.g., Linux container/VM without `/dev/snd`, or `ALSA_CONFIG_PATH` pointing to a missing config): stderr shows `DOOM: audio unavailable (...); continuing without sound` and the game runs interactively without crashing | [ ] | [ ] |
| 4.5 | Device loss during play (unplug USB audio / switch output device): stderr logs `DOOM: audio stream error: ...`, gameplay continues without hang/crash; restarting restores sound | [ ] | [ ] |
| 4.6 | Music expectation: no music output by design (dummy backend as in Linux Doom 1.10); music volume/menu rows do not crash | [ ] | [ ] |

## 5. Multiplayer (Rust-Rust UDP)

All windows are Rust binaries on loopback or LAN; use `-nosound -nocapture` so
windows stay easy to control. Player 1 is the setup leader (its map/skill/mode/
timer/ticdup are negotiated by the setup handshake; keep flags identical for
clarity). Default port is 5029; use distinct `-port` values on one machine.

Two-player deathmatch commands (separate terminals):

```sh
doom -nosound -nocapture -port 5028 -net 1 127.0.0.1:5029 -warp E1M1 -deathmatch -timer 1
doom -nosound -nocapture -port 5029 -net 2 127.0.0.1:5028 -warp E1M1 -deathmatch -timer 1
```

Three-player commands:

```sh
doom -nosound -nocapture -port 5030 -net 1 127.0.0.1:5031 127.0.0.1:5032 -warp E1M1 -deathmatch -timer 1
doom -nosound -nocapture -port 5031 -net 2 127.0.0.1:5030 127.0.0.1:5032 -warp E1M1 -deathmatch -timer 1
doom -nosound -nocapture -port 5032 -net 3 127.0.0.1:5030 127.0.0.1:5031 -warp E1M1 -deathmatch -timer 1
```

PowerShell equivalents use `Start-Process .\target\release\doom.exe "<args>"`.

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 5.1 | 2-player and 3-player sessions complete setup (<30 s) and start on the same map/mode; moving/firing/shooting in one window is seen identically in the others | [ ] | [ ] |
| 5.2 | Deathmatch spawns are distinct; frags/HUD totals and respawns work; `-altdeath` and cooperative respawn (use on death) work; `-dup`/`-extratic` show no desync/consistency failure | [ ] | [ ] |
| 5.3 | `-timer 1` deathmatch: timer counts down in all windows, level ends at zero, deathmatch intermission stats screen appears consistently and advances to the next map together | [ ] | [ ] |
| 5.4 | Co-op or deathmatch intermission/finale: input/use-button skip is synchronized via broadcast commands (not local-only) | [ ] | [ ] |
| 5.5 | Save broadcast: in a netgame press F2, choose slot, enter description, confirm; every peer writes its own local `doomsavN.dsg` in its save directory (saving peer keeps its description; other peers use `NET GAME` fallback); no network file transfer occurs; loading is disabled in netgame (F3 shows the network load message) | [ ] | [ ] |
| 5.6 | Chat: press `T`, type `HELLO`, press Enter — message appears in all windows without moving the player; Esc cancels chat; in a 3-player game test destination keys `G`/`I`/`B`/`R` and Alt+`0`–`9` macros if configured | [ ] | [ ] |
| 5.7 | Disconnect: close one window cleanly (or F10 quit confirm); remaining peers show "Player N left the game" and keep running; closing all windows exits cleanly; if a peer is killed, remaining peers time out/continue like C lockstep (no hang beyond retransmit timeout) | [ ] | [ ] |
| 5.8 | Pause key in netgame pauses all peers together via the broadcast special button | [ ] | [ ] |
| 5.9 | Background operation: unfocus/minimize one network window while another stays active; lockstep continues (background window runs ≤60 Hz) and gameplay completes | [ ] | [ ] |
| 5.10 | Compatibility: attempting to connect a C Linux Doom client fails (Rust-Rust only); documented in `doc/known-differences.md` | [ ] | [ ] |

## 6. High-resolution and widescreen matrix

Run interactive checks with `-nosound` and the listed options, e.g.:

```sh
doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -preset 800x600
doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -preset 1280x720 -aspect widescreen
doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -res 1440x900 -aspect pillarbox
doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -width 2560 -height 1080
doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -width 3440 -height 1440
doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -width 1080 -height 1920
doom -nosound -iwad testdata/wads/DOOM.WAD -warp E1M1 -skill 3 -res 641x479
```

Headless spot checks (also exercise `--render-frame` output files):

```sh
doom --render-frame E1M1 --ui --preset 1280x720 --aspect widescreen --screenblocks 9 --out testdata/generated/check-1280x720.bmp
doom --render-frame E1M1 --ui --preset 1440x900 --aspect pillarbox --screenblocks 9 --out testdata/generated/check-1440x900.bmp
doom --render-frame E1M1 --ui --width 2560 --height 1080 --aspect widescreen --screenblocks 9 --out testdata/generated/check-2560x1080.bmp
doom --render-bench E1M1 --preset 1920x1080 --frames 300 --warmup 30 --mode world
doom --render-bench E1M1 --preset 1920x1080 --frames 300 --warmup 30 --mode ui
doom --play-demo DEMO1 testdata/wads/DOOM.WAD
```

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 6.1 | `320x200` (default) matches classic 4:3 look; 200% (`640x400`), `800x600`, `1024x768` are sharp 4:3; no blur, crop, or stretched geometry | [ ] | [ ] |
| 6.2 | `1280x720`, `1920x1080` 16:9 widescreen: extra horizontal view is real level geometry (not stretched 4:3); sky tiles seamlessly; flats/walls/sprites align; psprites/weapon stay anchored correctly; no fisheye/distortion | [ ] | [ ] |
| 6.3 | `1440x900` (and `1280x800`) 16:10 widescreen: same checks as 16:9; sky/flat/HUD alignment correct | [ ] | [ ] |
| 6.4 | Ultrawide `2560x1080` and `3440x1440` (and `2560x1080` 21:9): widescreen FOV extends without clipping HUD/status bar; status bar anchored bottom and centered; side flanks beside status bar are filled with the tiled border flat (not bare black); tiled border correct when `screenblocks < 11` | [ ] | [ ] |
| 6.5 | Portrait/odd sizes (`1080x1920`, `641x479`): clamped within 64×48…7680×4320; aspect/fit bars correct, no panic/garbage, HUD remains usable | [ ] | [ ] |
| 6.6 | `-aspect widescreen` vs `-aspect pillarbox`: pillarbox keeps 4:3 framing centered with bars on wide targets; widescreen fills; menus/title/intermission/finale centered and readable | [ ] | [ ] |
| 6.7 | `-fit fit`, `-fit integer`, `-fit stretch`: fit preserves aspect with bars; integer prefers whole-pixel multiples (falls back when too small); stretch fills window ignoring aspect; `-windowed` resize works with all three | [ ] | [ ] |
| 6.8 | `screenblocks` 3, 9, 11 and `detail 0/1/2`: reduced viewport bordered with tiled flat (not bare black), status bar anchored bottom with widescreen side flanks also tiled flat; low-detail double-width rendering fills viewport without gaps | [ ] | [ ] |
| 6.9 | Automap at high-res/widescreen/ultrawide: native-resolution lines, centered player arrow, follow/pan/zoom/marks/IDDT readable; melt wipes span the full target on save/load and level transitions | [ ] | [ ] |
| 6.10 | `--render-frame --ui` BMP dimensions match requested presets (including 2560×1080); no cropping/black bars where widescreen world should fill and no bare black flanks beside the status bar in widescreen modes | [ ] | [ ] |
| 6.11 | `--render-bench` completes without a window/audio device and prints timing results for `--mode world` and `--mode ui`; frame time increases with resolution as expected | [ ] | [ ] |
| 6.12 | Simulation invariance: `doom --play-demo DEMO1 testdata/wads/DOOM.WAD` still reports `1710 tics` and `0x4b3424fda1ec42ae`; `-timedemo DEMO1 -nodraw` still reports 1710 gametics; `cargo test -p doom --lib high_resolution_and_aspect_never_change_simulation` and `cargo test -p doom-engine --test render high_res_presets_and_widescreen_fov_match_pillarbox_center` pass | [ ] | [ ] |
| 6.13 | Retina/native modes: `-preset 3024x1964`, `-preset 3456x2234`, `-preset 5k`, `-preset 6k`, `-preset 8k` and `-res 3072x1920` accepted; Video resolution cycle includes built-in Retina modes plus current monitor physical size inserted in ascending area order and deduplicated when already present; `set_target` clamps to 64×48…7680×4320 | [ ] | [ ] |

## 7. Platform paths and configuration

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 7.1 | Linux paths: config at `$XDG_CONFIG_HOME/doom/doomrc` or `~/.config/doom/doomrc`; if `~/.doomrc` exists it is read and updated instead; saves at `$XDG_DATA_HOME/doom/doomsavN.dsg` or `~/.local/share/doom/doomsavN.dsg` | [ ] | [ ] |
| 7.2 | macOS paths: `~/Library/Application Support/DOOM/doomrc` and `~/Library/Application Support/DOOM/saves/doomsavN.dsg`; Finder-hidden paths still work | [ ] | [ ] |
| 7.3 | Windows paths: `%APPDATA%\DOOM\doomrc` and `%LOCALAPPDATA%\DOOM\saves\doomsavN.dsg` (or `%APPDATA%\DOOM\saves` if `LOCALAPPDATA` unset) | [ ] | [ ] |
| 7.4 | Legacy save priority: place a valid `./doomsav1.dsg` in the current directory; F3/Load slot 1 and `-loadgame 1` load the cwd file instead of the native save-dir file; new saves to slot 1 update that same cwd file (no split-brain with native saves) | [ ] | [ ] |
| 7.5 | Clean quit writes config (resolution, aspect, fit, fullscreen, volumes, sensitivity, gamma, screenblocks, detail, interpolation, max_fps, capture_mouse, sound channels, key bindings, renderer, filter, mouselook, mouselook_invert, mouselook_sensitivity); restart restores them; unknown keys (`sndserver`, etc.) are preserved | [ ] | [ ] |
| 7.6 | `-config <path>` uses and writes that file only; missing/corrupt config falls back to defaults with a warning; CRLF `.doomrc` parses | [ ] | [ ] |
| 7.7 | WAD discovery: `DOOMWADDIR=<dir>` finds `doom.wad` or `DOOM.WAD` case-insensitively on all platforms; `-iwad <file>` accepts uppercase/renamed WAD; `-iwad <dir>` searches that dir first; `main_wads/` next to exe/cwd/data dir is searched before cwd/exe/data dir; `testdata/wads/` is NOT searched implicitly; `custom_wads/` `*.wad` files auto-load sorted like `-file`; missing WAD prints `Error: no WAD found...` and exits 255 | [ ] | [ ] |
| 7.8 | `-file <pwad>`: shareware rejects with the C message; registered IWAD passes/fails the 23-lump check as appropriate; missing PWAD warns and continues; retail/commercial accepts PWADs | [ ] | [ ] |
| 7.9 | CLI errors: unknown flag, missing value, `-skill 9`, `-screenblocks 12`, `-width 0`, `-net` conflicts, invalid `-timer`/`-port`/`-dup` print `Error: ...` and exit 255 | [ ] | [ ] |
| 7.10 | Response files: `@args.txt` expands flags with quotes for paths with spaces before both interactive and `--render-frame` dispatch; nested files work up to depth 8, deeper fails with `Error:` | [ ] | [ ] |
| 7.11 | Headless commands (`--wad-info`, `--validate-maps`, `--spawn-preview`, `--map-preview`, `--walk-preview`, `--shoot-preview`, `--monster-preview`, `--play-demo`, `--render-frame`, `--render-demo-frame`, `--render-bench`) never open a window or audio device | [ ] | [ ] |

## 8. Optional M8 GPU, filters, and mouselook

| # | Check | Pass | Fail |
|---|---|:---:|:---:|
| 8.1 | Default launch (no M8 flags) uses software renderer + nearest filter + mouselook off; `--play-demo DEMO1` / golden tests report unchanged trace/frame hashes; config shows `renderer software`, `filter nearest`, `mouselook 0` | [ ] | [ ] |
| 8.2 | `-renderer gpu` (and Video → Renderer toggle) renders the game/title/menus/HUD/wipes/automap correctly across 320x200, 800x600, 1280x720, 1920x1080, 16:10, ultrawide and fullscreen/resize/HiDPI; switching GPU → software at runtime works without crash or stale surface; on a machine with no usable GPU adapter the app logs a fallback warning and continues in software | [ ] | [ ] |
| 8.3 | Filters: `-filter sharp|bilinear`, `crt`, `scanlines`, `green`, `amber` visibly apply at presentation with both `-renderer software` and `-renderer gpu`; black bars stay black, HUD/menu/wipes remain aligned; `nearest` matches default; `--render-frame --ui` BMP output and `-timedemo` are unaffected by `-filter` | [ ] | [ ] |
| 8.4 | GPU + filter performance: GPU/filters remain responsive at 60/120 Hz across supported modes on all three OS backends (Metal/Vulkan/DX12/GLES); note any adapter/API used and frame pacing/tearing observations | [ ] | [ ] |
| 8.5 | Mouselook: Options → Controls `MOUSELOOK` ON, `INVERT Y`, `LOOK SENSITIVITY` (and `-mouselook`, `-mouselook_invert`, `-mouselook_sensitivity`): mouse Y looks up/down with y-shear rendering and direct vertical aim (can shoot high/low without autoaim); `INVERT Y` flips direction; turning OFF resets pitch and restores vanilla autoaim/frame; keyboard still works normally | [ ] | [ ] |
| 8.6 | Mouselook auto-disable: with mouselook enabled, `-playdemo`, `-record`, `-timedemo`, and a `-net` loopback game ignore mouse Y for pitch (pitch stays 0, vanilla demo/network behaviour); recording/playback traces stay parity-clean | [ ] | [ ] |
| 8.7 | M8 config/CLI surface: `renderer=software|gpu`, `filter=nearest|sharp|crt|scanlines|green|amber`, `mouselook`, `mouselook_invert`, `mouselook_sensitivity` round-trip through `.doomrc` and `-renderer`/`-filter`/`-mouselook*` CLI overrides (including switching back to software); invalid values are rejected/safe | [ ] | [ ] |

## 9. Release sign-off

- [ ] Linux desktop (X11 session): all sections pass.
- [ ] Linux desktop (Wayland session): all sections pass; note compositor-specific mouse-capture/fullscreen behavior.
- [ ] macOS (Apple Silicon or Intel; Retina + external 60/120 Hz display if available): all sections pass.
- [ ] Windows 10/11 (100% and ≥150% DPI scaling; 60/120 Hz display): all sections pass.
- [ ] `doc/known-differences.md` reviewed against observed behavior; any new intentional difference documented.
- [ ] No WAD/demo/save artifacts staged or committed; `.gitignore` rules verified (`git status --ignored`).
- [ ] Oracle parity (`./tools/oracle/oracle.sh all`) reports `MATCH` for DEMO1–DEMO3 with registered `DOOM.WAD` (Docker host; optional release gate).
