/*
 * Deterministic golden-buffer harness for the original sndserv mixer.
 *
 * It includes sndserv/soundsrv.c directly (renaming its main) and drives the
 * original `addsfx()`/`mix()` code with synthetic padded sound data. The raw
 * little-endian interleaved stereo 16-bit PCM output is written to stdout.
 * This exists only in the Docker oracle image; linuxdoom-1.10/ and sndserv/
 * stay untouched.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define main sndserv_original_main
#include "soundsrv.c"
#undef main

void I_InitSound(int samplerate, int samplesize)
{
    (void)samplerate;
    (void)samplesize;
}

void I_ShutdownSound(void) {}

void I_InitMusic(void) {}

void I_ShutdownMusic(void) {}

void I_SubmitOutputBuffer(void *samples, int samplecount)
{
    (void)samples;
    (void)samplecount;
}

#define SYNTH_MAX 4096
#define SYNTH_BLOCKS 12
#define SYNTH_PADDED 3072

static unsigned char synth_data[NUMSFX][SYNTH_MAX];

static void init_synthetic_bank(void)
{
    int id;
    for (id = 1; id < NUMSFX; id++) {
        int i;
        unsigned int raw_len = 2500u + (unsigned int)(id % 4u) * 170u;
        int padded = (int)(((raw_len + 511u) / 512u) * 512u);
        if (padded > SYNTH_MAX)
            padded = SYNTH_MAX;
        for (i = 0; i < padded; i++) {
            if ((unsigned int)i < raw_len) {
                unsigned int v = ((unsigned int)i * 37u)
                               + ((unsigned int)id * 53u)
                               + (((unsigned int)i >> 2) * 11u)
                               + ((((unsigned int)i * (unsigned int)i) >> 5));
                synth_data[id][i] = (unsigned char)(v & 0xffu);
            } else {
                synth_data[id][i] = 128;
            }
        }
        S_sfx[id].data = synth_data[id];
        lengths[id] = padded;
    }
}

typedef struct {
    int block;
    int id;
    int volume;
    int pitch;
    int separation;
} test_cmd_t;

static const test_cmd_t commands[] = {
    { 1, sfx_pistol, 100, 128, 128 },
    { 1, sfx_shotgn, 80, 160, 64 },
    { 1, sfx_doropn, 120, 96, 200 },
    { 2, sfx_pistol, 90, 128, 128 },
    { 2, sfx_sawidl, 127, 140, 10 },
    { 3, sfx_sgcock, 70, 128, 128 },
    { 3, sfx_dshtgn, 127, 255, 0 },
    { 3, sfx_dbopn, 60, 64, 255 },
    { 3, sfx_dbcls, 100, 192, 128 },
    { 4, sfx_dbload, 90, 128, 128 },
    { 4, sfx_plasma, 110, 80, 40 },
    { 9, sfx_doropn, 127, 128, 128 },
    { 10, sfx_bfg, 100, 128, 128 },
};

int main(int argc, char **argv)
{
    int block;
    size_t i;

    (void)argc;
    (void)argv;

    initdata();
    init_synthetic_bank();
    mytime = 0;

    for (block = 1; block <= SYNTH_BLOCKS; block++) {
        mytime++;
        for (i = 0; i < sizeof(commands) / sizeof(commands[0]); i++) {
            if (commands[i].block == block) {
                addsfx(commands[i].id,
                       commands[i].volume,
                       steptable[commands[i].pitch],
                       commands[i].separation);
            }
        }
        mix();
        if (fwrite(mixbuffer, sizeof(short), SAMPLECOUNT * 2, stdout)
            != (size_t)SAMPLECOUNT * 2) {
            return 1;
        }
    }
    return 0;
}
