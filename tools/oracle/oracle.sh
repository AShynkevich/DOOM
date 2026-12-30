#!/usr/bin/env bash
# Convenience host-side wrapper for the Docker C oracle + Rust trace helper.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
IMAGE="${DOOM_ORACLE_IMAGE:-doom-oracle}"
OUT_DIR="$ROOT/tools/oracle/out"
WAD="$ROOT/testdata/wads/DOOM.WAD"

usage() {
    cat <<EOF
Usage: tools/oracle/oracle.sh <command> [args]

Commands:
  build                     Build Docker image "$IMAGE"
  run [demo1 demo2 ...]     Run C oracle demos (default: demo1 demo2 demo3)
  rust-trace [DEMO1 ...]    Emit per-tic Rust traces into tools/oracle/out
  compare [DEMO1 ...]       Compare C vs Rust traces for selected demos
  audio-golden              Regenerate tests/golden/audio_mixer.pcm from sndserv
  all                       build + run + rust-trace + compare
EOF
}

cmd_build() {
    docker build -f "$ROOT/tools/oracle/Dockerfile" -t "$IMAGE" "$ROOT"
}

cmd_run() {
    mkdir -p "$OUT_DIR"
    docker run --rm \
        -v "$ROOT/testdata/wads:/wads:ro" \
        -v "$OUT_DIR:/out" \
        "$IMAGE" "$@"
}

cmd_rust_trace() {
    local demos=("$@")
    if [ ${#demos[@]} -eq 0 ]; then
        demos=(DEMO1 DEMO2 DEMO3)
    fi
    mkdir -p "$OUT_DIR"
    if ! command -v cargo >/dev/null 2>&1 && [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        source "$HOME/.cargo/env"
    fi
    for demo in "${demos[@]}"; do
        local lc
        lc="$(printf '%s' "$demo" | tr 'A-Z' 'a-z')"
        cargo run --quiet --release \
            --manifest-path "$ROOT/tools/oracle/rust-trace/Cargo.toml" -- \
            "$WAD" "$demo" > "$OUT_DIR/$lc.rust.trace"
        echo "rust-trace $lc: $(grep -c '^tic=' "$OUT_DIR/$lc.rust.trace") tics -> $OUT_DIR/$lc.rust.trace"
    done
}

cmd_compare() {
    local demos=("$@")
    if [ ${#demos[@]} -eq 0 ]; then
        demos=(DEMO1 DEMO2 DEMO3)
    fi
    local rc=0
    for demo in "${demos[@]}"; do
        local lc
        lc="$(printf '%s' "$demo" | tr 'A-Z' 'a-z')"
        python3 "$ROOT/tools/oracle/compare_traces.py" \
            "$OUT_DIR/$lc.trace" "$OUT_DIR/$lc.rust.trace" || rc=1
    done
    return "$rc"
}

cmd_audio_golden() {
    mkdir -p "$ROOT/tests/golden"
    docker run --rm --entrypoint qemu-i386 "$IMAGE" /oracle/build/audio-harness \
        > "$ROOT/tests/golden/audio_mixer.pcm"
    echo "Wrote $ROOT/tests/golden/audio_mixer.pcm ($(wc -c < "$ROOT/tests/golden/audio_mixer.pcm" | tr -d ' ') bytes)"
}

case "${1:-}" in
    build)      shift; cmd_build "$@" ;;
    run)        shift; cmd_run "$@" ;;
    rust-trace) shift; cmd_rust_trace "$@" ;;
    compare)    shift; cmd_compare "$@" ;;
    audio-golden) shift; cmd_audio_golden "$@" ;;
    all)        shift; cmd_build; cmd_run; cmd_rust_trace; cmd_compare ;;
    -h|--help|"") usage ;;
    *) echo "unknown command: $1" >&2; usage; exit 2 ;;
esac
