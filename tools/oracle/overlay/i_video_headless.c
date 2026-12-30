/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Headless replacement for i_video.c used only by the Docker oracle build.
 * No X11, XShm, or display is required; demos run with -timedemo -nodraw.
 */
#include <string.h>

#include "doomdef.h"
#include "doomstat.h"
#include "v_video.h"
#include "i_video.h"

void I_StartFrame(void)
{
}

void I_StartTic(void)
{
}

void I_InitGraphics(void)
{
}

void I_ShutdownGraphics(void)
{
}

void I_SetPalette(byte* palette)
{
    (void)palette;
}

void I_UpdateNoBlit(void)
{
}

void I_FinishUpdate(void)
{
}

void I_ReadScreen(byte* scr)
{
    if (screens[0] && scr)
        memcpy(scr, screens[0], SCREENWIDTH * SCREENHEIGHT);
}
