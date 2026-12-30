/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Deterministic per-tic trace for the Linux Doom 1.10 C oracle.
 *
 * Trace hashes (all FNV-1a 64-bit with the same byte-mixing as Rust's
 * GameState::trace_hash() in crates/doom-engine/src/save.rs):
 *   hash         exact Rust trace_hash() field list (includes rnd_index and
 *                inactive-player cold fields)
 *   hash_sim     canonical gameplay hash: same fields except rnd_index is
 *                omitted and inactive player slots are skipped
 *   hash_players active players only (player_t fields + player mobj fields)
 *   hash_mobjs   all spawned mobjs in spawn order (removed snapshots included)
 *   hash_world   sectors, lines, sides
 *
 * Renderer fields (M3):
 *   view          active view window as WxH+X+Y (scaledviewwidth x viewheight
 *                 at viewwindowx,viewwindowy)
 *   view_hash     FNV-1a 64-bit over the view-window pixels of screens[0],
 *                 row-major top-to-bottom, left-to-right, 1 palette-index byte
 *                 per pixel (scaledviewwidth x viewheight bytes)
 *   frame_hash    FNV-1a 64-bit over the full 320x200 screens[0] buffer,
 *                 row-major (64000 bytes)
 *
 * The renderer is initialized on the oracle side with screenblocks=11
 * (320x200 fullscreen world view, no status bar) by default; override with
 * ORACLE_SCREENBLOCKS=10 (320x168 world view at 0,0) or 11.  Rendering never
 * feeds back into simulation fields/hashes (gameplay hashes are computed
 * before R_RenderPlayerView and verified unchanged).
 *
 * Debug dumps (do not affect hashes/traces):
 *   ORACLE_DUMP_FRAME_TIC=<tic[,tic...]>  write full 320x200 raw + PPM
 *   ORACLE_DUMP_VIEW_TIC=<tic[,tic...]>   write view-window raw + PPM
 *   ORACLE_FRAME_DIR=<dir>                output directory (default /out)
 * Files are named frame_<tag>_<tic>.raw/.ppm and view_<tag>_<tic>.raw/.ppm
 * where <tag> comes from defdemoname (e.g. demo1).  PPMs use PLAYPAL palette 0
 * (base, gamma 0, no damage/bonus tint).
 *
 * Output path comes from ORACLE_TRACE_FILE (default: oracle_trace.txt).
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "doomdef.h"
#include "doomstat.h"
#include "m_random.h"
#include "p_local.h"
#include "r_main.h"
#include "r_state.h"
#include "v_video.h"
#include "w_wad.h"
#include "z_zone.h"
#include "info.h"
#include "oracle_trace.h"

extern int prndindex;
extern int screenblocks;
extern int detailLevel;
extern char* defdemoname;
void R_ExecuteSetViewSize(void);

#define FNV_OFFSET UINT64_C(0xcbf29ce484222325)
#define FNV_PRIME UINT64_C(0x100000001b3)

typedef struct
{
    mobj_t* mo;
    int removed;

    /* Snapshot of the fields covered by the trace hash. */
    int type;
    fixed_t x, y, z;
    angle_t angle;
    int state_id;
    int tics;
    int health;
    int flags;
    fixed_t momx, momy, momz;
} oracle_mobj_t;

static oracle_mobj_t* mobjs;
static int mobj_count;
static int mobj_cap;

static int trace_tic;
static FILE* trace_file;

static int state_index(const mobj_t* mo)
{
    if (!mo->state)
        return 0;
    return (int)(mo->state - states);
}

static void snapshot_mobj(oracle_mobj_t* dst, const mobj_t* mo)
{
    dst->type = (int)mo->type;
    dst->x = mo->x;
    dst->y = mo->y;
    dst->z = mo->z;
    dst->angle = mo->angle;
    dst->state_id = state_index(mo);
    dst->tics = mo->tics;
    dst->health = mo->health;
    dst->flags = mo->flags;
    dst->momx = mo->momx;
    dst->momy = mo->momy;
    dst->momz = mo->momz;
}

void oracle_reset_mobjs(void)
{
    mobj_count = 0;
    trace_tic = 0;
}

void oracle_note_spawn(struct mobj_s* mo)
{
    oracle_mobj_t* entry;

    if (mobj_count == mobj_cap)
    {
        int new_cap = mobj_cap ? mobj_cap * 2 : 256;
        oracle_mobj_t* grown =
            (oracle_mobj_t*)realloc(mobjs, (size_t)new_cap * sizeof(*mobjs));
        if (!grown)
        {
            fprintf(stderr, "oracle_trace: out of memory for mobj table\n");
            exit(2);
        }
        mobjs = grown;
        mobj_cap = new_cap;
    }

    entry = &mobjs[mobj_count++];
    memset(entry, 0, sizeof(*entry));
    entry->mo = (mobj_t*)mo;
    entry->removed = 0;
    snapshot_mobj(entry, (const mobj_t*)mo);
}

void oracle_note_remove(struct mobj_s* mo)
{
    int i;

    for (i = mobj_count - 1; i >= 0; i--)
    {
        if (mobjs[i].mo == (mobj_t*)mo && !mobjs[i].removed)
        {
            snapshot_mobj(&mobjs[i], (const mobj_t*)mo);
            mobjs[i].removed = 1;
            return;
        }
    }
}

static void mix_u64(uint64_t* h, uint64_t v)
{
    int i;

    for (i = 0; i < 8; i++)
    {
        *h ^= (v >> (i * 8)) & 0xffu;
        *h *= UINT64_C(0x100000001b3);
    }
}

static uint64_t u32v(int32_t v)
{
    return (uint64_t)(uint32_t)v;
}

static uint64_t u16v(int v)
{
    return (uint64_t)(uint16_t)v;
}

static void mix_player(uint64_t* h, const player_t* p)
{
    int j;

    mix_u64(h, u32v(p->health));
    mix_u64(h, u32v(p->armorpoints));
    mix_u64(h, u32v(p->armortype));
    for (j = 0; j < NUMAMMO; j++)
        mix_u64(h, u32v(p->ammo[j]));
    for (j = 0; j < NUMWEAPONS; j++)
        mix_u64(h, p->weaponowned[j] ? 1 : 0);
    mix_u64(h, (uint64_t)(int)p->readyweapon);
    mix_u64(h, (uint64_t)(int)p->pendingweapon);
    mix_u64(h, u32v(p->killcount));
    mix_u64(h, u32v(p->itemcount));
    mix_u64(h, u32v(p->secretcount));
    if (p->mo)
    {
        mix_u64(h, u32v(p->mo->x));
        mix_u64(h, u32v(p->mo->y));
        mix_u64(h, u32v(p->mo->z));
        mix_u64(h, (uint64_t)(uint32_t)p->mo->angle);
        mix_u64(h, (uint64_t)state_index(p->mo));
    }
}

static void mix_mobj(uint64_t* h, oracle_mobj_t* e)
{
    if (!e->removed)
        snapshot_mobj(e, e->mo);

    mix_u64(h, e->removed ? 1 : 0);
    mix_u64(h, u32v(e->type));
    mix_u64(h, u32v(e->x));
    mix_u64(h, u32v(e->y));
    mix_u64(h, u32v(e->z));
    mix_u64(h, (uint64_t)(uint32_t)e->angle);
    mix_u64(h, (uint64_t)(uint32_t)e->state_id);
    mix_u64(h, u32v(e->tics));
    mix_u64(h, u32v(e->health));
    mix_u64(h, u32v(e->flags));
    mix_u64(h, u32v(e->momx));
    mix_u64(h, u32v(e->momy));
    mix_u64(h, u32v(e->momz));
}

static void mix_world(uint64_t* h)
{
    int i;

    for (i = 0; i < numsectors; i++)
    {
        sector_t* s = &sectors[i];

        mix_u64(h, u32v(s->floorheight));
        mix_u64(h, u32v(s->ceilingheight));
        mix_u64(h, u16v(s->floorpic));
        mix_u64(h, u16v(s->ceilingpic));
        mix_u64(h, u16v(s->lightlevel));
        mix_u64(h, u16v(s->special));
    }

    for (i = 0; i < numlines; i++)
    {
        line_t* l = &lines[i];

        mix_u64(h, u16v(l->special));
        mix_u64(h, u32v(l->dx));
        mix_u64(h, u32v(l->dy));
    }

    for (i = 0; i < numsides; i++)
    {
        side_t* sd = &sides[i];

        mix_u64(h, u16v(sd->toptexture));
        mix_u64(h, u16v(sd->midtexture));
        mix_u64(h, u16v(sd->bottomtexture));
        mix_u64(h, u32v(sd->textureoffset));
        mix_u64(h, u32v(sd->rowoffset));
    }
}

/* Exact Rust GameState::trace_hash() field list. */
static uint64_t compute_exact_hash(void)
{
    uint64_t h = FNV_OFFSET;
    int i;

    mix_u64(&h, u32v(leveltime));
    mix_u64(&h, (uint64_t)(rndindex & 0xff));
    mix_u64(&h, (uint64_t)(prndindex & 0xff));
    mix_u64(&h, u32v(totalkills));
    mix_u64(&h, u32v(totalitems));
    mix_u64(&h, u32v(totalsecret));
    for (i = 0; i < MAXPLAYERS; i++)
    {
        mix_u64(&h, playeringame[i] ? 1 : 0);
        mix_u64(&h, (uint64_t)(int)players[i].playerstate);
        mix_player(&h, &players[i]);
    }
    for (i = 0; i < mobj_count; i++)
        mix_mobj(&h, &mobjs[i]);
    mix_world(&h);
    return h;
}

static uint64_t compute_players_hash(void)
{
    uint64_t h = FNV_OFFSET;
    int i;

    for (i = 0; i < MAXPLAYERS; i++)
    {
        if (!playeringame[i])
            continue;
        mix_u64(&h, (uint64_t)(int)players[i].playerstate);
        mix_player(&h, &players[i]);
    }
    return h;
}

static uint64_t compute_mobjs_hash(void)
{
    uint64_t h = FNV_OFFSET;
    int i;

    for (i = 0; i < mobj_count; i++)
        mix_mobj(&h, &mobjs[i]);
    return h;
}

static uint64_t compute_world_hash(void)
{
    uint64_t h = FNV_OFFSET;
    mix_world(&h);
    return h;
}

static uint64_t compute_sim_hash(void)
{
    uint64_t h = FNV_OFFSET;
    int i;

    mix_u64(&h, u32v(leveltime));
    /* omitted: rndindex (non-gameplay M_Random stream) */
    mix_u64(&h, (uint64_t)(prndindex & 0xff));
    mix_u64(&h, u32v(totalkills));
    mix_u64(&h, u32v(totalitems));
    mix_u64(&h, u32v(totalsecret));
    for (i = 0; i < MAXPLAYERS; i++)
    {
        if (!playeringame[i])
            continue;
        mix_u64(&h, 1);
        mix_u64(&h, (uint64_t)(int)players[i].playerstate);
        mix_player(&h, &players[i]);
    }
    for (i = 0; i < mobj_count; i++)
        mix_mobj(&h, &mobjs[i]);
    mix_world(&h);
    return h;
}

/* ------------------------------------------------------------------------- */
/* Software renderer frame tracing (M3).                                     */
/* ------------------------------------------------------------------------- */

static int renderer_ready;

static void oracle_setup_renderer(void)
{
    const char* env;
    int blocks = 11;
    char* end = NULL;
    long parsed;

    env = getenv("ORACLE_SCREENBLOCKS");
    if (env && *env)
    {
        parsed = strtol(env, &end, 10);
        if (end != env && parsed >= 3 && parsed <= 11)
            blocks = (int)parsed;
        else
            fprintf(stderr,
                    "oracle_trace: ignoring invalid ORACLE_SCREENBLOCKS=%s "
                    "(expected 3..11, using 11)\n",
                    env);
    }

    /* Force the deterministic high-detail baseline and apply the view size
       exactly as the first D_Display frame would (D_Display is skipped by
       -nodraw, so -nodraw runs never invoked R_ExecuteSetViewSize). */
    screenblocks = blocks;
    detailLevel = 0;
    R_SetViewSize(screenblocks, detailLevel);
    R_ExecuteSetViewSize();
    renderer_ready = 1;

    fprintf(stderr,
            "oracle_trace: renderer ready view=%dx%d+%d+%d "
            "screenblocks=%d detail=%d\n",
            scaledviewwidth,
            viewheight,
            viewwindowx,
            viewwindowy,
            screenblocks,
            detailLevel);
}

static uint64_t fnv1a_bytes(const byte* data, size_t count)
{
    uint64_t h = FNV_OFFSET;
    size_t i;

    for (i = 0; i < count; i++)
    {
        h ^= (uint64_t)data[i];
        h *= FNV_PRIME;
    }
    return h;
}

static uint64_t compute_frame_hash(void)
{
    if (!screens[0])
        return FNV_OFFSET;
    return fnv1a_bytes(screens[0], (size_t)SCREENWIDTH * SCREENHEIGHT);
}

static uint64_t compute_view_hash(void)
{
    uint64_t h = FNV_OFFSET;
    int x, y;

    if (!screens[0] || scaledviewwidth <= 0 || viewheight <= 0)
        return h;

    for (y = 0; y < viewheight; y++)
    {
        const byte* row =
            screens[0] + (viewwindowy + y) * SCREENWIDTH + viewwindowx;
        for (x = 0; x < scaledviewwidth; x++)
        {
            h ^= (uint64_t)row[x];
            h *= FNV_PRIME;
        }
    }
    return h;
}

static int env_lists_tic(const char* name, int tic)
{
    const char* p = getenv(name);
    char* end;

    if (!p || !*p)
        return 0;

    while (*p)
    {
        while (*p == ',' || *p == ' ' || *p == '\t')
            p++;
        if (!*p)
            break;
        end = NULL;
        if (strtol(p, &end, 10) == tic && end != p)
            return 1;
        if (end == p)
            break;
        p = end;
    }
    return 0;
}

static void frame_tag(char* out, size_t out_size)
{
    const char* name = defdemoname;
    size_t n = 0;

    if (!name || !*name)
        name = "demo";
    while (*name && *name != '.' && n + 1 < out_size)
    {
        unsigned char c = (unsigned char)*name++;
        if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
            (c >= '0' && c <= '9') || c == '_' || c == '-')
            out[n++] = (char)c;
        else
            out[n++] = '_';
    }
    if (n == 0)
    {
        const char* fallback = "demo";
        while (*fallback && n + 1 < out_size)
            out[n++] = *fallback++;
    }
    out[n] = '\0';
}

static void write_ppm(FILE* f, const byte* pixels, int width, int height,
                      int stride, const byte* palette)
{
    int x, y;

    fprintf(f, "P6\n%d %d\n255\n", width, height);
    for (y = 0; y < height; y++)
    {
        const byte* row = pixels + (size_t)y * stride;
        for (x = 0; x < width; x++)
        {
            int idx = row[x];
            byte rgb[3];
            rgb[0] = palette[idx * 3 + 0];
            rgb[1] = palette[idx * 3 + 1];
            rgb[2] = palette[idx * 3 + 2];
            fwrite(rgb, 1, 3, f);
        }
    }
}

static void dump_view_pixels(int tic, int view_only)
{
    const char* dir = getenv("ORACLE_FRAME_DIR");
    char tag[64];
    char path[1024];
    const byte* pixels;
    const byte* palette;
    int width, height, stride;
    FILE* f;

    if (!dir || !*dir)
        dir = "/out";
    frame_tag(tag, sizeof(tag));
    width = view_only ? scaledviewwidth : SCREENWIDTH;
    height = view_only ? viewheight : SCREENHEIGHT;
    if (view_only)
    {
        pixels = screens[0] + viewwindowy * SCREENWIDTH + viewwindowx;
        stride = SCREENWIDTH;
    }
    else
    {
        pixels = screens[0];
        stride = SCREENWIDTH;
    }

    snprintf(path, sizeof(path), "%s/%s_%s_%d.raw",
             dir, view_only ? "view" : "frame", tag, tic);
    f = fopen(path, "wb");
    if (!f)
    {
        fprintf(stderr, "oracle_trace: cannot write %s\n", path);
    }
    else
    {
        int y;
        for (y = 0; y < height; y++)
            fwrite(pixels + (size_t)y * stride, 1, (size_t)width, f);
        fclose(f);
        fprintf(stderr, "oracle_trace: wrote %s (%dx%d raw)\n",
                path, width, height);
    }

    palette = (const byte*)W_CacheLumpName("PLAYPAL", PU_CACHE);
    if (!palette)
        return;
    snprintf(path, sizeof(path), "%s/%s_%s_%d.ppm",
             dir, view_only ? "view" : "frame", tag, tic);
    f = fopen(path, "wb");
    if (!f)
    {
        fprintf(stderr, "oracle_trace: cannot write %s\n", path);
        return;
    }
    write_ppm(f, pixels, width, height, stride, palette);
    fclose(f);
    fprintf(stderr, "oracle_trace: wrote %s (%dx%d PPM)\n",
            path, width, height);
}

void oracle_trace_init(void)
{
    uint64_t hash_players, hash_mobjs, hash_world, hash_sim;
    int active = 0;
    int i;

    oracle_setup_renderer();

    if (!getenv("ORACLE_TRACE_DUMP"))
        return;

    for (i = 0; i < mobj_count; i++)
    {
        if (!mobjs[i].removed)
        {
            snapshot_mobj(&mobjs[i], mobjs[i].mo);
            active++;
        }
    }
    hash_players = compute_players_hash();
    hash_mobjs = compute_mobjs_hash();
    hash_world = compute_world_hash();
    hash_sim = compute_sim_hash();
    fprintf(stderr,
            "DUMP init prnd=%d rnd=%d mobjs=%d active=%d hash_sim=0x%016llx "
            "hash_players=0x%016llx hash_mobjs=0x%016llx hash_world=0x%016llx\n",
            prndindex & 0xff,
            rndindex & 0xff,
            mobj_count,
            active,
            (unsigned long long)hash_sim,
            (unsigned long long)hash_players,
            (unsigned long long)hash_mobjs,
            (unsigned long long)hash_world);
}

static void dump_world(void)
{
    int i;

    for (i = 0; i < numsectors; i++)
    {
        sector_t* s = &sectors[i];
        fprintf(stderr,
                "DUMP sector %d %d %d %d %d %d %d\n",
                i, s->floorheight, s->ceilingheight,
                (int)(uint16_t)s->floorpic, (int)(uint16_t)s->ceilingpic,
                (int)(uint16_t)s->lightlevel, (int)(uint16_t)s->special);
    }
    for (i = 0; i < numlines; i++)
    {
        line_t* l = &lines[i];
        fprintf(stderr,
                "DUMP line %d %d %d %d\n",
                i, (int)(uint16_t)l->special, l->dx, l->dy);
    }
    for (i = 0; i < numsides; i++)
    {
        side_t* sd = &sides[i];
        fprintf(stderr,
                "DUMP side %d %d %d %d %d %d\n",
                i, (int)(uint16_t)sd->toptexture,
                (int)(uint16_t)sd->midtexture,
                (int)(uint16_t)sd->bottomtexture,
                sd->textureoffset, sd->rowoffset);
    }
}

void oracle_trace_tick(void)
{
    player_t* p;
    uint64_t hash_full, hash_sim, hash_players, hash_mobjs, hash_world;
    uint64_t view_hash, frame_hash;
    int active = 0;
    int i;
    int has_mo;
    int mx = 0, my = 0, mz = 0, mstate = 0;
    unsigned int mangle = 0;

    if (!demoplayback || gamestate != GS_LEVEL)
        return;

    if (!renderer_ready)
        oracle_setup_renderer();

    if (!trace_file)
    {
        const char* path = getenv("ORACLE_TRACE_FILE");
        if (!path || !*path)
            path = "oracle_trace.txt";
        trace_file = fopen(path, "w");
        if (!trace_file)
        {
            fprintf(stderr, "oracle_trace: cannot open %s for writing\n", path);
            exit(2);
        }
        fprintf(trace_file,
                "# doom-oracle trace v1 (hash mirrors Rust trace_hash; "
                "hash_sim omits rnd and inactive players; "
                "hash_players/mobjs/world are component hashes; "
                "renderer-only view/view_hash/frame_hash follow)\n");
    }

    trace_tic++;

    for (i = 0; i < mobj_count; i++)
    {
        if (!mobjs[i].removed)
        {
            snapshot_mobj(&mobjs[i], mobjs[i].mo);
            active++;
        }
    }

    hash_full = compute_exact_hash();
    hash_players = compute_players_hash();
    hash_mobjs = compute_mobjs_hash();
    hash_world = compute_world_hash();
    hash_sim = compute_sim_hash();

    if (trace_tic == 1 && getenv("ORACLE_TRACE_DUMP"))
        dump_world();
    p = &players[0];
    has_mo = p->mo != NULL;
    if (has_mo)
    {
        mx = p->mo->x;
        my = p->mo->y;
        mz = p->mo->z;
        mangle = (unsigned int)p->mo->angle;
        mstate = state_index(p->mo);
    }

    /* Gameplay hashes above are computed before rendering so rendering can
       never influence the simulation trace values for this tic. */
    if (has_mo)
        R_RenderPlayerView(p);
    view_hash = compute_view_hash();
    frame_hash = compute_frame_hash();

    if (env_lists_tic("ORACLE_DUMP_FRAME_TIC", trace_tic))
        dump_view_pixels(trace_tic, 0);
    if (env_lists_tic("ORACLE_DUMP_VIEW_TIC", trace_tic))
        dump_view_pixels(trace_tic, 1);

    fprintf(trace_file,
            "tic=%d leveltime=%d rnd=%d prnd=%d kills=%d items=%d secrets=%d "
            "p0_state=%d p0_health=%d p0_armor=%d "
            "p0_ammo=%d,%d,%d,%d p0_ready=%d p0_pending=%d "
            "p0_hasmo=%d p0_mx=%d p0_my=%d p0_mz=%d p0_angle=%u p0_mstate=%d "
            "p0_armortype=%d p0_weapons=%d p0_killcount=%d p0_itemcount=%d p0_secretcount=%d "
            "p0_ps0_state=%d p0_ps0_tics=%d p0_ps1_state=%d p0_ps1_tics=%d p0_powers=%d "
            "mobjs=%d active=%d hash=0x%016llx hash_sim=0x%016llx "
            "hash_players=0x%016llx hash_mobjs=0x%016llx "
            "hash_world=0x%016llx view=%dx%d+%d+%d "
            "view_hash=0x%016llx frame_hash=0x%016llx\n",
            trace_tic,
            leveltime,
            rndindex & 0xff,
            prndindex & 0xff,
            totalkills,
            totalitems,
            totalsecret,
            (int)p->playerstate,
            p->health,
            p->armorpoints,
            p->ammo[0],
            p->ammo[1],
            p->ammo[2],
            p->ammo[3],
            (int)p->readyweapon,
            (int)p->pendingweapon,
            has_mo,
            mx,
            my,
            mz,
            mangle,
            mstate,
            p->armortype,
            (p->weaponowned[0]?1:0)|(p->weaponowned[1]?2:0)|(p->weaponowned[2]?4:0)|(p->weaponowned[3]?8:0)|(p->weaponowned[4]?16:0)|(p->weaponowned[5]?32:0)|(p->weaponowned[6]?64:0)|(p->weaponowned[7]?128:0)|(p->weaponowned[8]?256:0),
            p->killcount,
            p->itemcount,
            p->secretcount,
            p->psprites[0].state ? (int)(p->psprites[0].state - states) : 0,
            p->psprites[0].tics,
            p->psprites[1].state ? (int)(p->psprites[1].state - states) : 0,
            p->psprites[1].tics,
            (p->powers[0]?1:0)|(p->powers[1]?2:0)|(p->powers[2]?4:0)|(p->powers[3]?8:0),
            mobj_count,
            active,
            (unsigned long long)hash_full,
            (unsigned long long)hash_sim,
            (unsigned long long)hash_players,
            (unsigned long long)hash_mobjs,
            (unsigned long long)hash_world,
            scaledviewwidth,
            viewheight,
            viewwindowx,
            viewwindowy,
            (unsigned long long)view_hash,
            (unsigned long long)frame_hash);
    fflush(trace_file);
}
