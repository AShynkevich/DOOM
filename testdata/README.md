# Local test assets

Put original DOOM WAD files here for local testing and the C oracle.
**Do not commit them.** WADs and demos are copyrighted game data, and
`.gitignore` excludes `testdata/wads/*.wad`, `testdata/wads/*.WAD`,
`testdata/demos/*.lmp`, `testdata/generated/`, and root-level `*.lmp` /
`*.dsg` recordings and saves.

Recommended layout (uppercase filenames match common distribution names):

```text
testdata/
  wads/
    DOOM.WAD       # registered — required for oracle + full demo/render goldens
    DOOM1.WAD      # optional (shareware)
    DOOMU.WAD      # optional (Ultimate DOOM / retail)
    DOOM2.WAD      # optional (DOOM 2 / commercial)
    DOOM2F.WAD     # optional (French DOOM 2)
    PLUTONIA.WAD   # optional
    TNT.WAD        # optional
  demos/           # extracted/recorded .lmp files
  generated/       # scratch output (previews, rendered frames)
```

## Asset discovery

- **Cargo tests** scan `testdata/wads/` (or `$DOOM_TEST_WADS`) case-insensitively
  for files with `.wad`/`.WAD` extension, sort the paths, and use the first
  one. Uppercase `DOOM.WAD` sorts before lowercase names, so keep registered
  `DOOM.WAD` there when running the full suite. Tests skip cleanly when the
  directory has no WAD; `DOOM_TEST_WADS=/path/to/wads` overrides the default
  location.
- **Golden fixtures** in `tests/golden/doom_demos.txt` and
  `tests/golden/render_frames.txt` were captured from registered `DOOM.WAD`
  (DEMO1–3: E1M5 / E2M2 / E3M5). Registered `DOOM.WAD` is required for the C
  oracle and for the demo/render golden expectations; other IWADs can have
  different DEMO lumps/maps. See `tools/oracle/README.md`.
- **Interactive/headless runtime**: use `-iwad` explicitly or place IWADs in
  `main_wads/` folders (next to the executable, current directory, or per-OS
  data dir). The original C `IdentifyVersion` probe order is used inside each
  search directory (`doom2f.wad`, `doom2.wad`, `plutonia.wad`, `tnt.wad`,
  `doomu.wad`, `doom.wad`, `doom1.wad`), matched case-insensitively on all
  platforms. Runtime no longer falls back to `testdata/wads/`; that folder is
  for Cargo tests/the oracle. Put PWAD mods/extensions as `*.wad` in
  `custom_wads/` folders (same search bases) and they are auto-loaded in
  sorted filename order like `-file` entries.
- **Oracle scripts**: the oracle wrapper `tools/oracle/oracle.sh` prefers
  `testdata/wads/DOOM.WAD`, then `testdata/wads/doom.wad`, or takes a host
  `WAD=/path/to/DOOM.WAD` override. The container copies the selected file to
  lowercase `doom.wad` because the C oracle probe is lowercase/case-sensitive.
  Demo `.lmp` files extracted or recorded under `testdata/demos/` are
  gitignored.
- **No binaries in git.** `testdata/wads/`, `testdata/demos/`, and
  `testdata/generated/` are for local assets/scratch output only. Golden
  fixtures under `tests/golden/` contain only small derived hashes and
  synthetic PCM (no WAD bytes).

See `doc/rust-port-plan.md` for how these assets are used and `README.md` for
the full IWAD setup and CLI reference.
