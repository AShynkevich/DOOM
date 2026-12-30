#!/usr/bin/env bash
# Build the headless 32-bit i386 C oracle inside the Docker image.
set -euo pipefail

ORACLE_ROOT="${ORACLE_ROOT:-/oracle}"
cd "$ORACLE_ROOT"

rm -rf build
cp -a linuxdoom-1.10 build
cd build

patch -p1 --batch < "$ORACLE_ROOT/patches/oracle.patch"

cp "$ORACLE_ROOT/overlay/i_video_headless.c" i_video.c
cp "$ORACLE_ROOT/overlay/i_sound_headless.c" i_sound.c
cp "$ORACLE_ROOT/overlay/oracle_trace.c" oracle_trace.c
cp "$ORACLE_ROOT/overlay/oracle_trace.h" oracle_trace.h

CC="${CC:-i686-linux-gnu-gcc}"
# -fno-strict-aliasing / -fcommon / -fwrapv preserve legacy 1990s C semantics
# that the original engine relies on (struct/byte casts, tentative globals,
# two's-complement fixed-point overflow).
CFLAGS="-O2 -g -DNORMALUNIX -DLINUX -fno-strict-aliasing -fcommon -fwrapv"

objs=()
for src in *.c; do
    obj="${src%.c}.o"
    "$CC" $CFLAGS -c "$src" -o "$obj"
    objs+=("$obj")
done

"$CC" $CFLAGS "${objs[@]}" -static -lm -o doom-oracle

echo "Built $(pwd)/doom-oracle"

# Deterministic sndserv mixer golden-buffer harness (synthetic SFX data).
"$CC" $CFLAGS -I"$ORACLE_ROOT/sndserv" \
    "$ORACLE_ROOT/audio_harness.c" \
    "$ORACLE_ROOT/sndserv/sounds.c" \
    "$ORACLE_ROOT/sndserv/wadread.c" \
    -static -lm -o "$ORACLE_ROOT/build/audio-harness"

echo "Built $(pwd)/audio-harness"
