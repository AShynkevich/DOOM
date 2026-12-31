#!/usr/bin/env bash
# Run the headless C oracle over DEMO1..DEMO3 (or selected demos).
# Container layout:
#   /wads/DOOM.WAD (bind-mounted read-only host testdata/wads)
#   /out           (bind-mounted host tools/oracle/out)
set -u

if [ -z "${WAD:-}" ]; then
    if [ -f /wads/DOOM.WAD ]; then
        WAD=/wads/DOOM.WAD
    else
        WAD=/wads/doom.wad
    fi
fi
if [ ! -f "$WAD" ]; then
    echo "oracle: WAD not found: $WAD (expected /wads/DOOM.WAD or /wads/doom.wad; set WAD=...)" >&2
    exit 2
fi
OUT_DIR="${OUT_DIR:-/out}"
WORK_DIR="${WORK_DIR:-/work}"
DEMOS=("$@")
if [ ${#DEMOS[@]} -eq 0 ]; then
    DEMOS=(demo1 demo2 demo3)
fi

mkdir -p "$WORK_DIR" "$WORK_DIR/home" "$OUT_DIR"
cp -f "$WAD" "$WORK_DIR/doom.wad"
python3 /oracle/extract_demos.py "$WAD" "$WORK_DIR" DEMO1 DEMO2 DEMO3

status=0
for demo in "${DEMOS[@]}"; do
    demo_lc="$(printf '%s' "$demo" | tr 'A-Z' 'a-z')"
    lmp="$WORK_DIR/$demo_lc.lmp"
    trace="$OUT_DIR/$demo_lc.trace"
    log="$OUT_DIR/$demo_lc.log"
    if [ ! -f "$lmp" ]; then
        echo "oracle $demo_lc: missing $lmp" >&2
        status=1
        continue
    fi
    rm -f "$trace" "$log"
    (
        cd "$WORK_DIR" || exit 99
        HOME="$WORK_DIR/home" ORACLE_TRACE_FILE="$trace" \
            qemu-i386 /oracle/build/doom-oracle -timedemo "$demo_lc" -nodraw \
            >"$log" 2>&1
    )
    rc=$?
    tics=0
    if [ -f "$trace" ]; then
        tics=$(grep -c '^tic=' "$trace" || true)
    fi
    if grep -q 'timed [0-9]* gametics' "$log" && [ "$tics" -gt 0 ]; then
        last="$(tail -n 1 "$trace")"
        echo "oracle $demo_lc: OK exit=$rc trace_tics=$tics"
        echo "  $last"
    else
        echo "oracle $demo_lc: FAILED exit=$rc trace_tics=$tics (see $log)" >&2
        if [ -f "$log" ]; then
            tail -n 30 "$log" >&2
        fi
        status=1
    fi
done
exit "$status"
