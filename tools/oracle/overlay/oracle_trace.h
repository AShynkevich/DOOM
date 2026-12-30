/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Headless deterministic trace hooks for the Linux Doom 1.10 C oracle.
 *
 * This file is part of the Docker-only oracle overlay in tools/oracle/.
 * It is never compiled into the Rust port and the original
 * linuxdoom-1.10/ tree is not modified.
 */
#ifndef ORACLE_TRACE_H
#define ORACLE_TRACE_H

struct mobj_s;

void oracle_reset_mobjs(void);
void oracle_note_spawn(struct mobj_s* mo);
void oracle_note_remove(struct mobj_s* mo);
void oracle_trace_init(void);
void oracle_trace_tick(void);

#endif
