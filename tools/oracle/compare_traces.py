#!/usr/bin/env python3
"""Compare C-oracle and Rust per-tic trace files line by line.

Usage: compare_traces.py <c.trace> <rust.trace> [--ignore field,field]

Reads `key=value` tokens from each non-comment line. Reports tic counts,
per-field mismatch counts and the first mismatching tic, and exits 0 when
all compared fields match.
"""

import sys


def read_trace(path):
    rows = []
    keys = []
    with open(path, "r", encoding="utf-8") as f:
        for raw in f:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            row = {}
            for token in line.split():
                if "=" not in token:
                    continue
                k, v = token.split("=", 1)
                row[k] = v
                if k not in keys:
                    keys.append(k)
            rows.append(row)
    return rows, keys


def main(argv):
    if len(argv) < 3:
        raise SystemExit(__doc__)
    c_path, rust_path = argv[1], argv[2]
    # `hash` includes rnd; `rnd` is C's M_Random stream driven by status-bar and
    # sound code that M2 intentionally does not simulate yet (canonical gameplay
    # parity is checked via hash_sim and the explicit simulation fields).
    ignore = {"hash", "rnd"}
    for arg in argv[3:]:
        if arg.startswith("--ignore="):
            ignore.update(arg.split("=", 1)[1].split(","))

    c_rows, c_keys = read_trace(c_path)
    r_rows, r_keys = read_trace(rust_path)
    name = c_path.rsplit("/", 1)[-1]
    print(f"== {name}: C tics={len(c_rows)}, Rust tics={len(r_rows)}")
    if len(c_rows) != len(r_rows):
        print(f"   TIC COUNT MISMATCH (C={len(c_rows)} Rust={len(r_rows)})")

    keys = [k for k in c_keys if k not in ignore]
    mismatches = {}
    first_bad = None
    for i in range(min(len(c_rows), len(r_rows))):
        diffs = []
        for k in keys:
            cv = c_rows[i].get(k)
            rv = r_rows[i].get(k)
            if cv != rv:
                diffs.append((k, cv, rv))
                mismatches.setdefault(k, [0, i + 1])
                mismatches[k][0] += 1
        if diffs and first_bad is None:
            first_bad = (i + 1, diffs)

    if first_bad:
        tic, diffs = first_bad
        print(f"   first divergence at tic {tic}:")
        for k, cv, rv in diffs:
            print(f"     {k}: C={cv} Rust={rv}")
    print("   per-field mismatches (compared fields):")
    for k in keys:
        if k in mismatches:
            count, first = mismatches[k]
            cv = c_rows[first - 1].get(k)
            rv = r_rows[first - 1].get(k)
            print(f"     {k}: {count} tics (first tic {first}: C={cv} Rust={rv})")
    clean = [k for k in keys if k not in mismatches]
    if clean:
        print(f"   matching fields: {', '.join(clean)}")
    if "rnd" in c_keys and "rnd" in r_keys:
        rnd_diff = sum(
            1
            for i in range(min(len(c_rows), len(r_rows)))
            if c_rows[i].get("rnd") != r_rows[i].get("rnd")
        )
        print(f"   rnd (M_Random, informational) mismatch tics: {rnd_diff}")
    if "hash" in c_keys and "hash" in r_keys:
        hash_diff = sum(
            1
            for i in range(min(len(c_rows), len(r_rows)))
            if c_rows[i].get("hash") != r_rows[i].get("hash")
        )
        print(f"   full trace_hash (includes rnd) mismatch tics: {hash_diff}")
    verdict = (
        len(c_rows) == len(r_rows)
        and not mismatches
        and all(k in c_keys and k in r_keys for k in keys)
    )
    print(f"   verdict: {'MATCH' if verdict else 'MISMATCH'}")
    return 0 if verdict else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
