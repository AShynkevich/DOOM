FROM debian:bookworm-slim

ENV DEBIAN_FRONTEND=noninteractive

# 32-bit i386 cross toolchain + user-mode QEMU. Building the original C with
# -m32/32-bit pointers matches the reference platform expectations (m_misc.c
# stores string pointers through int casts). qemu-i386 lets the resulting
# static i386 binary run on arm64/amd64 Docker hosts alike.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        gcc-i686-linux-gnu \
        libc6-dev-i386-cross \
        qemu-user \
        patch \
        python3 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /oracle

COPY linuxdoom-1.10/ /oracle/linuxdoom-1.10/
COPY sndserv/ /oracle/sndserv/
COPY tools/oracle/overlay/ /oracle/overlay/
COPY tools/oracle/patches/ /oracle/patches/
COPY tools/oracle/build.sh /oracle/build.sh
COPY tools/oracle/run_demo.sh /oracle/run_demo.sh
COPY tools/oracle/extract_demos.py /oracle/extract_demos.py
COPY tools/oracle/audio_harness.c /oracle/audio_harness.c

RUN chmod +x /oracle/build.sh /oracle/run_demo.sh /oracle/extract_demos.py \
    && /oracle/build.sh

ENTRYPOINT ["/oracle/run_demo.sh"]
