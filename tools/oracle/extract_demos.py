#!/usr/bin/env python3
"""Extract DEMO1..DEMO3 (or other named lumps) from an IWAD as raw .lmp files.

Usage: extract_demos.py <wad> <outdir> [--uppercase] [names...]

Default names are DEMO1 DEMO2 DEMO3. Output filenames are lowercase
(demo1.lmp ...) by default because the original C `-timedemo demo1` path
opens `demo1.lmp` in the current working directory; pass --uppercase for
DEMO1.lmp-style names.
"""

import os
import struct
import sys


def read_wad_directory(path):
    with open(path, "rb") as f:
        data = f.read()
    if len(data) < 12:
        raise SystemExit(f"{path}: too short for WAD header")
    ident, count, table_ofs = struct.unpack_from("<4sII", data, 0)
    if ident not in (b"IWAD", b"PWAD"):
        raise SystemExit(f"{path}: not a WAD (ident={ident!r})")
    if table_ofs + count * 16 > len(data):
        raise SystemExit(f"{path}: truncated WAD directory")
    lumps = {}
    for i in range(count):
        pos, size, name_raw = struct.unpack_from("<II8s", data, table_ofs + i * 16)
        name = name_raw.split(b"\0", 1)[0].decode("ascii", "replace").upper()
        lumps[name] = data[pos : pos + size]
    return lumps


def main(argv):
    if len(argv) < 3:
        raise SystemExit(__doc__)
    wad_path = argv[1]
    outdir = argv[2]
    rest = argv[3:]
    uppercase = False
    names = []
    for arg in rest:
        if arg == "--uppercase":
            uppercase = True
        else:
            names.append(arg.upper())
    if not names:
        names = ["DEMO1", "DEMO2", "DEMO3"]
    lumps = read_wad_directory(wad_path)
    os.makedirs(outdir, exist_ok=True)
    for name in names:
        if name not in lumps:
            raise SystemExit(f"{wad_path}: missing lump {name}")
        payload = lumps[name]
        if len(payload) < 14 or payload[0] != 109 or payload[-1] != 0x80:
            raise SystemExit(
                f"{name}: unexpected demo payload (len={len(payload)}, "
                f"first={payload[:1]!r}, last={payload[-1:]!r})"
            )
        out_name = f"{name}.lmp" if uppercase else f"{name.lower()}.lmp"
        out_path = os.path.join(outdir, out_name)
        with open(out_path, "wb") as f:
            f.write(payload)
        tics = (len(payload) - 13 - 1) // 4
        print(
            f"{name}: {len(payload)} bytes, header={list(payload[:13])}, "
            f"tics={tics} -> {out_path}"
        )


if __name__ == "__main__":
    main(sys.argv)
