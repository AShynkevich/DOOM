/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Headless replacement for i_sound.c used only by the Docker oracle build.
 *
 * It preserves the observable SNDSERV-mode behavior needed by simulation and
 * RNG streams (s_sound.c still performs its M_Random pitch perturbation), but
 * does not spawn sndserver or touch /dev/dsp.
 */
#include <stdio.h>
#include <stdlib.h>

#include "doomdef.h"
#include "doomstat.h"
#include "i_sound.h"
#include "w_wad.h"

/* Referenced by m_misc.c defaults and i_sound.h under SNDSERV. */
FILE* sndserver = NULL;
char* sndserver_filename = "./sndserver ";

static int music_looping = 0;
static int music_dies = -1;

void I_InitSound(void)
{
}

void I_UpdateSound(void)
{
}

void I_SubmitSound(void)
{
}

void I_ShutdownSound(void)
{
}

void I_SetChannels(void)
{
}

int I_GetSfxLumpNum(sfxinfo_t* sfxinfo)
{
    char namebuf[9];

    sprintf(namebuf, "ds%s", sfxinfo->name);
    return W_GetNumForName(namebuf);
}

int I_StartSound(int id, int vol, int sep, int pitch, int priority)
{
    (void)vol;
    (void)sep;
    (void)pitch;
    (void)priority;
    return id;
}

void I_StopSound(int handle)
{
    (void)handle;
}

int I_SoundIsPlaying(int handle)
{
    return gametic < handle;
}

void I_UpdateSoundParams(int handle, int vol, int sep, int pitch)
{
    (void)handle;
    (void)vol;
    (void)sep;
    (void)pitch;
}

void I_InitMusic(void)
{
}

void I_ShutdownMusic(void)
{
}

void I_SetMusicVolume(int volume)
{
    snd_MusicVolume = volume;
}

void I_PauseSong(int handle)
{
    (void)handle;
}

void I_ResumeSong(int handle)
{
    (void)handle;
}

int I_RegisterSong(void* data)
{
    (void)data;
    return 1;
}

void I_PlaySong(int handle, int looping)
{
    (void)handle;
    music_looping = looping;
    music_dies = gametic + TICRATE * 30;
}

void I_StopSong(int handle)
{
    (void)handle;
    music_looping = 0;
    music_dies = 0;
}

void I_UnRegisterSong(int handle)
{
    (void)handle;
}

int I_QrySongPlaying(int handle)
{
    (void)handle;
    return music_looping || music_dies > gametic;
}
