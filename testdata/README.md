# Local test assets

Put original DOOM WAD files here for local testing. **Do not commit them.**

```text
testdata/
  wads/
    doom1.wad      # required for smoke/golden tests (shareware)
    doom.wad       # optional (registered)
    doomu.wad      # optional (Ultimate DOOM / retail)
    doom2.wad      # optional (DOOM 2)
    doom2f.wad     # optional (French DOOM 2)
    plutonia.wad   # optional
    tnt.wad        # optional
  demos/           # extracted/recorded .lmp files
  generated/       # scratch output
```

Use the lowercase filenames exactly as shown; the original game probes these
names in `d_main.c:IdentifyVersion` (case-sensitive on Linux). Set
`DOOM_TEST_WADS=/path/to/wads` to override the default `testdata/wads/`
location. See `doc/rust-port-plan.md` for how these assets are used.
