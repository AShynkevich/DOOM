#!/usr/bin/env bash
# Convenience host-side wrapper for the Docker C oracle + Rust trace helper.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
IMAGE="${DOOM_ORACLE_IMAGE:-doom-oracle}"
OUT_DIR="$ROOT/tools/oracle/out"

# Host WAD path: explicit WAD env override, otherwise prefer uppercase
# DOOM.WAD then lowercase doom.wad under testdata/wads/.
resolve_wad() {
    local wad
    if [ -n "${WAD:-}" ]; then
        wad="$WAD"
    elif [ -f "$ROOT/testdata/wads/DOOM.WAD" ]; then
        wad="$ROOT/testdata/wads/DOOM.WAD"
    else
        wad="$ROOT/testdata/wads/doom.wad"
    fi
    if [ ! -f "$wad" ]; then
        echo "oracle: WAD not found: $wad" >&2
        echo "Place registered DOOM.WAD (or doom.wad) in testdata/wads/, or set WAD=/path/to/DOOM.WAD." >&2
        return 1
    fi
    # Docker bind mounts need an absolute host path.
    local dir
    dir="$(cd "$(dirname "$wad")" && pwd)"
    printf '%s/%s\n' "$dir" "$(basename "$wad")"
}

sha256_file() {
    local path="$1"
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$path" | awk '{print $1}'
    elif command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$path" | awk '{print $1}'
    else
        echo "oracle: neither shasum nor sha256sum is available" >&2
        return 1
    fi
}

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

Environment:
  WAD=/path/to/DOOM.WAD     Registered IWAD override (default:
                            testdata/wads/DOOM.WAD, then doom.wad)
  DOOM_ORACLE_IMAGE=name    Docker image name (default: doom-oracle)
EOF
}

cmd_build() {
    docker build -f "$ROOT/tools/oracle/Dockerfile" -t "$IMAGE" "$ROOT"
}

cmd_run() {
    local wad
    wad="$(resolve_wad)"
    mkdir -p "$OUT_DIR"
    # Mount the selected file at the container's expected uppercase path so
    # either host filename (DOOM.WAD or doom.wad) works.
    docker run --rm \
        -v "$wad:/wads/DOOM.WAD:ro" \
        -v "$OUT_DIR:/out" \
        "$IMAGE" "$@"
}

cmd_rust_trace() {
    local wad
    wad="$(resolve_wad)"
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
            "$wad" "$demo" > "$OUT_DIR/$lc.rust.trace"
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
    local target="$ROOT/tests/golden/audio_mixer.pcm"
    local tmp
    tmp="$(mktemp "$ROOT/tests/golden/audio_mixer.pcm.tmp.XXXXXX")"
    if ! docker run --rm --entrypoint qemu-i386 "$IMAGE" /oracle/build/audio-harness \
        > "$tmp"; then
        rm -f "$tmp"
        echo "oracle: audio-golden failed; existing fixture was not modified" >&2
        return 1
    fi
    if [ ! -s "$tmp" ]; then
        rm -f "$tmp"
        echo "oracle: audio-golden produced an empty file; existing fixture was not modified" >&2
        return 1
    fi
    mv -f "$tmp" "$target"
    local digest
    digest="$(sha256_file "$target")"
    echo "Wrote $target ($(wc -c < "$target" | tr -d ' ') bytes, sha256 $digest)"
}

case "${1:-}" in
    build)      shift; cmd_build "$@" ;;
    run)        shift; cmd_run "$@" ;;
    rust-trace) shift; cmd_rust_trace "$@" ;;
    compare)    shift; cmd_compare "$@" ;;
    audio-golden) shift; cmd_audio_golden "$@" ;;
    all)        shift; resolve_wad >/dev/null; cmd_build; cmd_run; cmd_rust_trace; cmd_compare ;;
    -h|--help|"") usage ;;
    *) echo "unknown command: $1" >&2; usage; exit 2 ;;
esac
