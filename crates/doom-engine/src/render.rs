// SPDX-License-Identifier: GPL-2.0-only

//! Software renderer (`r_main.c`, `r_bsp.c`, `r_segs.c`, `r_plane.c`,
//! `r_things.c`, `r_draw.c`, `r_sky.c`, `r_data.c`).
//!
//! The renderer produces an 8-bit palette-indexed framebuffer.  The default
//! 320x200 view-size model follows the original C globals (`screenblocks`,
//! `detailshift`, view window offsets) so frame hashes can be compared with
//! the C oracle; higher-resolution/widescreen presentation is layered on top
//! of the same rasterizer.

use std::collections::HashMap;

use doom_core::angle::{ANG45, ANG90, ANG180, fine_cosine, fine_sine};
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_div, fixed_mul};
use doom_core::info::{MF_SHADOW, SPR_NAMES, STATES};
use doom_core::map::NF_SUBSECTOR;
use doom_core::tables::{ANGLETOFINESHIFT, DBITS, FINEANGLES, FINESINE, FINETANGENT, TANTOANGLE};
use doom_core::wad::{LumpName, WadDirectory};

use crate::game::{GameMode, GameState, Mobj};
use crate::gfx::{Framebuffer, Patch, Post, SBARHEIGHT, SCREENHEIGHT, SCREENWIDTH};
use crate::ids::{SectorId, SegId};
use crate::level::{Level, point_on_side};
use crate::maputl::{MAX_LOOK_PITCH, pitch_to_slope, point_to_angle2};
use crate::resources::{
    MAX_TEXTURE_HEIGHT, MAX_TEXTURE_PATCHES, MAX_TEXTURE_PIXELS, MAX_TEXTURE_WIDTH, Resources,
};

const FIELDOFVIEW: usize = 2048;
const LIGHTLEVELS: usize = 16;
const LIGHTSEGSHIFT: u32 = 4;
const MAXLIGHTSCALE: usize = 48;
const LIGHTSCALESHIFT: u32 = 12;
const MAXLIGHTZ: usize = 128;
const LIGHTZSHIFT: u32 = 20;
const NUMCOLORMAPS: usize = 32;
const DISTMAP: i32 = 2;
const HEIGHTBITS: u32 = 12;
const HEIGHTUNIT: i32 = 1 << HEIGHTBITS;

/// Marker for a `VisPlane::top` column that has no span. Must stay outside the
/// valid viewport y range (unlike C's `0xff`, which is a valid high-res row).
const PLANE_UNSET: i16 = i16::MAX;

const SIL_NONE: u8 = 0;
const SIL_BOTTOM: u8 = 1;
const SIL_TOP: u8 = 2;
const SIL_BOTH: u8 = 3;

const MAXDRAWSEGS: usize = 256;
const MAXVISPLANES: usize = 128;
const MAXVISSPRITES: usize = 128;
const MAX_COMPILED_POSTS_PER_COLUMN: usize = 4096;
const MAX_COMPILED_POSTS_PER_TEXTURE: usize = 65_536;

const MINZ: Fixed = 4 * FRACUNIT;
const BASEYCENTER: i32 = 100;
const FUZZTABLE: usize = 50;

const CHECKCOORD: [[usize; 4]; 11] = [
    [3, 0, 2, 1],
    [3, 0, 2, 0],
    [3, 1, 2, 0],
    [0, 0, 0, 0],
    [2, 0, 2, 1],
    [0, 0, 0, 0],
    [3, 1, 3, 0],
    [0, 0, 0, 0],
    [2, 0, 3, 1],
    [2, 1, 3, 1],
    [2, 1, 3, 0],
];

const FUZZOFFSET: [i8; FUZZTABLE] = [
    1, -1, 1, -1, 1, 1, -1, 1, 1, -1, 1, 1, 1, -1, 1, 1, 1, -1, -1, -1, -1, 1, -1, -1, 1, 1, 1, 1,
    -1, 1, -1, 1, 1, -1, -1, 1, 1, -1, -1, -1, -1, 1, 1, 1, 1, -1, 1, 1, -1, 1,
];

const FF_FULLBRIGHT: i32 = 0x8000;
const FF_FRAMEMASK: i32 = 0x7fff;
const MF_TRANSLATION: u32 = 0x0c00_0000;
const MF_TRANSSHIFT: u32 = 26;

/// How a widescreen target treats the extra width beyond a 4:3 frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AspectPolicy {
    /// Extend horizontal field of view to fill wide targets.
    Widescreen,
    /// Keep 4:3 FOV centered with pillarbox bars on wider targets.
    Pillarbox43,
}

/// Internal indexed framebuffer resolution and framing policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderTarget {
    pub width: usize,
    pub height: usize,
    pub aspect: AspectPolicy,
}

impl RenderTarget {
    pub const fn classic() -> Self {
        Self {
            width: 320,
            height: 200,
            aspect: AspectPolicy::Widescreen,
        }
    }

    pub const fn new(width: usize, height: usize, aspect: AspectPolicy) -> Self {
        Self {
            width,
            height,
            aspect,
        }
    }
}

impl Default for RenderTarget {
    fn default() -> Self {
        Self::classic()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewSettings {
    pub screenblocks: i32,
    pub detail: i32,
}

/// Camera pose used for optional render interpolation. All fields come from
/// the player mobj/player view height and never mutate simulation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewPose {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
    pub angle: u32,
}

/// Presentation-only sector floor/ceiling heights used to interpolate moving
/// doors, lifts, floors and ceilings between two 35 Hz tics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectorHeights {
    pub floor: Fixed,
    pub ceiling: Fixed,
}

/// Linearly interpolate sector floor/ceiling heights with `alpha` in
/// `0..=1_000_000`. Never mutates simulation state.
pub fn interpolate_sector_heights(
    prev: &[SectorHeights],
    next: &[SectorHeights],
    alpha: u32,
) -> Vec<SectorHeights> {
    if prev.len() != next.len() {
        return next.to_vec();
    }
    let alpha = i64::from(alpha.min(1_000_000));
    let lerp = |a: Fixed, b: Fixed| -> Fixed {
        let delta = i64::from(b) - i64::from(a);
        (i64::from(a) + (delta * alpha) / 1_000_000) as Fixed
    };
    prev.iter()
        .zip(next.iter())
        .map(|(a, b)| SectorHeights {
            floor: lerp(a.floor, b.floor),
            ceiling: lerp(a.ceiling, b.ceiling),
        })
        .collect()
}

/// Linearly interpolate between two camera poses using `alpha` in
/// `0..=1_000_000`. BAM angle interpolation takes the shortest wrapping path.
pub fn interpolate_view_pose(prev: ViewPose, next: ViewPose, alpha: u32) -> ViewPose {
    let alpha = i64::from(alpha.min(1_000_000));
    let lerp_fixed = |a: Fixed, b: Fixed| -> Fixed {
        let delta = i64::from(b) - i64::from(a);
        (i64::from(a) + (delta * alpha) / 1_000_000) as Fixed
    };
    let angle_delta = next.angle.wrapping_sub(prev.angle) as i32;
    let angle = prev
        .angle
        .wrapping_add(((i64::from(angle_delta) * alpha) / 1_000_000) as u32);
    ViewPose {
        x: lerp_fixed(prev.x, next.x),
        y: lerp_fixed(prev.y, next.y),
        z: lerp_fixed(prev.z, next.z),
        angle,
    }
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            screenblocks: 9,
            detail: 0,
        }
    }
}

#[derive(Debug, Clone)]
struct TextureData {
    /// Per-column pixels, 128 bytes per column (matching C's `& 127`).
    columns: Vec<Vec<u8>>,
    /// Masked post runs per column for sprites and masked midtextures.
    column_posts: Vec<Vec<Post>>,
}

#[derive(Debug, Clone, Default)]
struct SpriteFrame {
    rotate: bool,
    lump: [i32; 8],
    flip: [bool; 8],
}

#[derive(Debug, Clone, Default)]
struct SpriteDef {
    frames: Vec<SpriteFrame>,
}

#[derive(Debug, Clone, Copy, Default)]
struct SpriteMeta {
    width: Fixed,
    left_offset: Fixed,
    top_offset: Fixed,
}

#[derive(Debug, Clone)]
struct ClipRange {
    first: i32,
    last: i32,
}

#[derive(Debug, Clone)]
enum ClipValues {
    None,
    ScreenHeight,
    NegOne,
    Data(Vec<i16>),
}

impl ClipValues {
    fn get(&self, viewheight: i32, x: usize) -> i16 {
        match self {
            ClipValues::None => 0,
            ClipValues::ScreenHeight => viewheight as i16,
            ClipValues::NegOne => -1,
            ClipValues::Data(data) => data.get(x).copied().unwrap_or(-1),
        }
    }
}

#[derive(Debug, Clone)]
struct DrawSeg {
    curline: SegId,
    x1: i32,
    x2: i32,
    scale1: Fixed,
    scale2: Fixed,
    scalestep: Fixed,
    silhouette: u8,
    bsilheight: Fixed,
    tsilheight: Fixed,
    spr_top_clip: ClipValues,
    spr_bottom_clip: ClipValues,
    masked_texture_col: Option<Vec<i16>>,
}

#[derive(Debug, Clone)]
struct VisPlane {
    height: Fixed,
    picnum: usize,
    lightlevel: i32,
    minx: i32,
    maxx: i32,
    top: Vec<i16>,
    bottom: Vec<i16>,
}

#[derive(Debug, Clone)]
struct VisSprite {
    x1: i32,
    x2: i32,
    gx: Fixed,
    gy: Fixed,
    gz: Fixed,
    gzt: Fixed,
    startfrac: Fixed,
    scale: Fixed,
    vscale: Fixed,
    xiscale: Fixed,
    viscale: Fixed,
    texturemid: Fixed,
    patch: usize,
    colormap: Option<usize>, // None = fuzz/shadow
    mobjflags: u32,
}

#[derive(Debug, Clone, Copy)]
struct Anim {
    is_texture: bool,
    basepic: usize,
    numpics: usize,
    speed: i32,
}

#[derive(Debug)]
pub struct Renderer {
    pub screen: Framebuffer,
    /// Lines rendered/seen at least once (automap `ML_MAPPED` equivalent).
    pub mapped_lines: Vec<bool>,
    pub target_width: usize,
    pub target_height: usize,
    pub aspect_policy: AspectPolicy,
    pub content_x: i32,
    pub content_y: i32,
    pub content_width: i32,
    pub content_height: i32,
    pub extra_width: i32,
    pub scale_x: Fixed,
    pub scale_y: Fixed,
    pub vertical_ratio: Fixed,
    pub base_scaledviewwidth: i32,
    pub screenblocks: i32,
    pub detailshift: i32,
    pub scaledviewwidth: i32,
    pub viewwidth: i32,
    pub viewheight: i32,
    pub viewwindowx: i32,
    pub viewwindowy: i32,
    pub centerx: i32,
    pub centery: i32,
    pub centerxfrac: Fixed,
    pub centeryfrac: Fixed,
    /// Unpitched view centre (base value before optional M8 mouselook shear).
    base_centery: i32,
    base_centeryfrac: Fixed,
    /// Vertical focal length in pixels (fixed point), used by pitch y-shear.
    vertical_focal: Fixed,
    /// Optional M8 mouselook camera pitch (signed BAM, positive = up).
    view_pitch: i32,
    /// Screen-space vertical shear in pixels applied for `view_pitch`.
    pitch_shift: i32,
    /// Interpolate trig tables between fine-angle entries for targets above
    /// the 320x200 C reference. The legacy 8192-step tables are fine at 320
    /// pixels but quantize rotation to ~1.5 screen pixels at 3840 wide, which
    /// makes floors/walls visibly ripple while turning.
    precise_trig: bool,
    pub projection: Fixed,
    pub pspritescale: Fixed,
    pub pspritescale_v: Fixed,
    pub pspriteiscale: Fixed,
    pub pspriteiscale_v: Fixed,
    clipangle: u32,
    viewangletox: Vec<i32>,
    xtoviewangle: Vec<u32>,
    yslope: Vec<Fixed>,
    distscale: Vec<Fixed>,
    scalelight: [[usize; MAXLIGHTSCALE]; LIGHTLEVELS],
    zlight: [[usize; MAXLIGHTZ]; LIGHTLEVELS],
    scalelightfixed: [usize; MAXLIGHTSCALE],
    colormaps: Vec<u8>,
    textures: Vec<TextureData>,
    texture_names: HashMap<LumpName, usize>,
    texture_height: Vec<Fixed>,
    texture_width_mask: Vec<usize>,
    flats: Vec<Vec<u8>>,
    first_sprite_lump: usize,
    sprites: Vec<SpriteDef>,
    sprite_meta: Vec<Option<SpriteMeta>>,
    sprite_patches: Vec<Option<Patch>>,
    wad: WadDirectory,
    translation_tables: [[u8; 256]; 3],
    sky_flat: usize,
    sky_texture: usize,
    sky_texturemid: Fixed,
    anims: Vec<Anim>,
    texture_translation: Vec<usize>,
    flat_translation: Vec<usize>,
    // View/frame state.
    sector_heights: Vec<SectorHeights>,
    viewx: Fixed,
    viewy: Fixed,
    viewz: Fixed,
    viewangle: u32,
    viewcos: Fixed,
    viewsin: Fixed,
    extralight: i32,
    fixedcolormap: Option<usize>,
    viewplayer: usize,
    walllights: Option<usize>, // None = fixed colormap, Some(row)
    spritelights: Option<usize>,
    // Clipping/rendering state.
    solidsegs: Vec<ClipRange>,
    drawsegs: Vec<DrawSeg>,
    ceilingclip: Vec<i16>,
    floorclip: Vec<i16>,
    visplanes: Vec<VisPlane>,
    floorplane: Option<usize>,
    ceilingplane: Option<usize>,
    spanstart: Vec<i32>,
    cachedheight: Vec<Fixed>,
    cacheddistance: Vec<Fixed>,
    cachedxstep: Vec<Fixed>,
    cachedystep: Vec<Fixed>,
    planeheight: Fixed,
    basexscale: Fixed,
    baseyscale: Fixed,
    /// High-resolution plane step numerator directions: cos(viewangle-ANG90)
    /// and -sin(viewangle-ANG90), kept at Q16.16 and divided by projection
    /// only after multiplying by distance to avoid catastrophic basexscale
    /// quantization at 10x projections.
    base_x_dir: Fixed,
    base_y_dir: Fixed,
    render_valid_count: i32,
    sectors_seen: HashMap<usize, i32>,
    vissprites: Vec<VisSprite>,
    fuzzpos: usize,
    // Seg loop state.
    curline: SegId,
    frontsector: SectorId,
    rw_x: i32,
    rw_stopx: i32,
    rw_scale: Fixed,
    rw_scalestep: Fixed,
    rw_centerangle: u32,
    rw_offset: Fixed,
    rw_distance: Fixed,
    rw_angle1: u32,
    rw_normalangle: u32,
    rw_midtexturemid: Fixed,
    rw_toptexturemid: Fixed,
    rw_bottomtexturemid: Fixed,
    worldtop: i32,
    worldbottom: i32,
    worldhigh: i32,
    worldlow: i32,
    midtexture: usize,
    toptexture: usize,
    bottomtexture: usize,
    maskedtexture: bool,
    segtextured: bool,
    markfloor: bool,
    markceiling: bool,
    pixhigh: Fixed,
    pixlow: Fixed,
    pixhighstep: Fixed,
    pixlowstep: Fixed,
    topfrac: Fixed,
    topstep: Fixed,
    bottomfrac: Fixed,
    bottomstep: Fixed,
    maskedtexturecol: Option<Vec<i16>>,
    wall_lights_fixed: bool,
}

#[inline]
fn abs_i32(v: i32) -> i32 {
    v.wrapping_abs()
}

const FINE_ANGLE_MASK: u32 = (1 << ANGLETOFINESHIFT) - 1;

/// Sine lookup with optional linear interpolation between fine-angle table
/// entries. With `precise == false` it is bit-identical to the original C
/// `finesine[angle >> ANGLETOFINESHIFT]` lookup used by the 320x200 parity
/// path.
#[inline]
fn sine_bam(angle: u32, precise: bool) -> Fixed {
    let index = ((angle >> ANGLETOFINESHIFT) as usize) & (FINEANGLES - 1);
    let base = FINESINE[index];
    if !precise {
        return base;
    }
    let frac = i64::from(angle & FINE_ANGLE_MASK);
    if frac == 0 {
        return base;
    }
    let next = FINESINE[(index + 1) & (FINEANGLES - 1)];
    (i64::from(base) + (((i64::from(next) - i64::from(base)) * frac) >> ANGLETOFINESHIFT)) as Fixed
}

#[inline]
fn cosine_bam(angle: u32, precise: bool) -> Fixed {
    sine_bam(angle.wrapping_add(ANG90), precise)
}

/// Tangent lookup with optional linear interpolation between fine-angle
/// entries; preserves the original clamp at the last half-circle slot.
#[inline]
fn tangent_bam(angle: u32, precise: bool) -> Fixed {
    let last = FINETANGENT.len() - 1;
    let raw_index = angle >> ANGLETOFINESHIFT;
    if raw_index >= last as u32 {
        return FINETANGENT[last];
    }
    let index = raw_index as usize;
    let base = FINETANGENT[index];
    if !precise {
        return base;
    }
    let frac = i64::from(angle & FINE_ANGLE_MASK);
    if frac == 0 {
        return base;
    }
    let next = FINETANGENT[index + 1];
    (i64::from(base) + (((i64::from(next) - i64::from(base)) * frac) >> ANGLETOFINESHIFT)) as Fixed
}

#[cfg(test)]
#[inline]
fn fixed_scale_from_angle(
    visangle: u32,
    viewangle: u32,
    normalangle: u32,
    rw_distance: Fixed,
    projection: Fixed,
    detailshift: i32,
    render_scale: Fixed,
) -> Fixed {
    fixed_scale_from_angle_precise(
        visangle,
        viewangle,
        normalangle,
        rw_distance,
        projection,
        detailshift,
        render_scale,
        false,
    )
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn fixed_scale_from_angle_precise(
    visangle: u32,
    viewangle: u32,
    normalangle: u32,
    rw_distance: Fixed,
    projection: Fixed,
    detailshift: i32,
    render_scale: Fixed,
    precise_trig: bool,
) -> Fixed {
    let anglea = ANG90.wrapping_add(visangle.wrapping_sub(viewangle));
    let angleb = ANG90.wrapping_add(visangle.wrapping_sub(normalangle));
    let sinea = sine_bam(anglea, precise_trig);
    let sineb = sine_bam(angleb, precise_trig);
    let num = fixed_mul(projection, sineb).wrapping_shl(detailshift as u32);
    let den = fixed_mul(rw_distance, sinea);
    // C clamps wall scale to 256..64*FRACUNIT at the 320-wide reference
    // projection. High-res targets scale projection by `render_scale`, so the
    // bounds must scale too; otherwise close walls hit the 64x cap while the
    // player is still far away and their texture/top/bottom mapping visibly
    // recedes or tears.
    let max_scale = (64i64 * i64::from(render_scale)).min(i64::from(i32::MAX)) as Fixed;
    let min_scale = ((i64::from(render_scale) * 256) >> FRACBITS).max(1) as Fixed;
    if den > (num >> 16) {
        let scale = fixed_div(num, den);
        scale.clamp(min_scale, max_scale)
    } else {
        max_scale
    }
}

#[inline]
fn point_to_dist(viewx: Fixed, viewy: Fixed, x: Fixed, y: Fixed) -> Fixed {
    // `abs_i32(i32::MIN)` stays negative; clamp before the ratio lookup so
    // crafted/extreme coordinates cannot index TANTOANGLE/FINESINE out of
    // bounds. For normal coordinates this is bit-identical to the C code.
    let mut dx = abs_i32(x.wrapping_sub(viewx)).max(0);
    let mut dy = abs_i32(y.wrapping_sub(viewy)).max(0);
    if dy > dx {
        std::mem::swap(&mut dx, &mut dy);
    }
    let ratio = if dx == 0 { 0 } else { fixed_div(dy, dx) };
    let idx = ((ratio.max(0) >> DBITS) as usize).min(TANTOANGLE.len() - 1);
    let angle = (TANTOANGLE[idx].wrapping_add(ANG90)) >> ANGLETOFINESHIFT;
    let sine = FINESINE[(angle as usize).min(FINESINE.len() - 1)];
    fixed_div(dx, sine)
}

fn point_to_angle(viewx: Fixed, viewy: Fixed, x: Fixed, y: Fixed) -> u32 {
    point_to_angle2(viewx, viewy, x, y)
}

fn point_on_seg_side(level: &Level, x: Fixed, y: Fixed, seg_idx: usize) -> bool {
    let seg = &level.segs[seg_idx];
    let v1 = level.vertices[seg.v1.index()];
    let v2 = level.vertices[seg.v2.index()];
    let ldx = v2.x.wrapping_sub(v1.x);
    let ldy = v2.y.wrapping_sub(v1.y);
    if ldx == 0 {
        return if x <= v1.x { ldy > 0 } else { ldy < 0 };
    }
    if ldy == 0 {
        return if y <= v1.y { ldx < 0 } else { ldx > 0 };
    }
    let dx = x.wrapping_sub(v1.x);
    let dy = y.wrapping_sub(v1.y);
    if ((ldy ^ ldx ^ dx ^ dy) as u32) & 0x8000_0000 != 0 {
        return ((ldy ^ dx) as u32) & 0x8000_0000 != 0;
    }
    let left = fixed_mul(ldy >> FRACBITS, dx);
    let right = fixed_mul(dy, ldx >> FRACBITS);
    right >= left
}

fn column_table_fits(data: &[u8], pwidth: i32) -> bool {
    if pwidth <= 0 {
        return false;
    }
    (pwidth as usize)
        .checked_mul(4)
        .and_then(|size| size.checked_add(8))
        .is_some_and(|needed| data.len() >= needed)
}

fn read_patch_col_offset(data: &[u8], x: i32, x1: i32) -> i32 {
    let off = 8 + (x - x1) as usize * 4;
    i32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn build_texture_columns(
    resources: &Resources,
    tex: &crate::resources::Texture,
) -> (Vec<Vec<u8>>, Vec<Vec<Post>>) {
    let width = tex.width.max(0) as usize;
    let height = tex.height.max(0) as usize;
    // Defensive guard for callers constructing `Resources` without the
    // `Resources::load` validation limits: avoid unbounded allocations/work.
    if width > MAX_TEXTURE_WIDTH
        || height > MAX_TEXTURE_HEIGHT
        || tex.patches.len() > MAX_TEXTURE_PATCHES
        || width.saturating_mul(height) > MAX_TEXTURE_PIXELS
    {
        return (Vec::new(), Vec::new());
    }
    let mut counts = vec![0usize; width];
    let mut single: Vec<Option<(usize, usize)>> = vec![None; width]; // (lump, raw col start+3)
    let mut patch_data: Vec<&[u8]> = Vec::new();
    for patch in &tex.patches {
        let data = resources.wad.read_lump(patch.patch).unwrap_or(&[]);
        let pwidth = if data.len() >= 2 {
            i16::from_le_bytes([data[0], data[1]]) as i32
        } else {
            0
        };
        if pwidth <= 0 {
            patch_data.push(&[]);
            continue;
        }
        let x1 = patch.origin_x;
        let x2 = x1.wrapping_add(pwidth);
        let xstart = x1.max(0);
        let xend = x2.min(width as i32);
        patch_data.push(data);
        let table_fits = column_table_fits(data, pwidth);
        for x in xstart..xend {
            let xi = x as usize;
            counts[xi] += 1;
            if table_fits {
                let col_off = read_patch_col_offset(data, x, x1);
                single[xi] = Some((patch.patch, col_off.saturating_add(3).max(0) as usize));
            }
        }
    }
    // Composite columns (count > 1): replicate R_GenerateLookup/R_GenerateComposite.
    let multi: Vec<usize> = (0..width).filter(|&x| counts[x] > 1).collect();
    let mut composite_offsets: Vec<usize> = vec![0; width];
    let mut block: Vec<u8> = Vec::new();
    for &xi in &multi {
        composite_offsets[xi] = block.len();
        block.resize(block.len() + height, 0);
    }
    for (pi, patch) in tex.patches.iter().enumerate() {
        let data = patch_data[pi];
        let pwidth = if data.len() >= 2 {
            i16::from_le_bytes([data[0], data[1]]) as i32
        } else {
            0
        };
        if pwidth <= 0 {
            continue;
        }
        let x1 = patch.origin_x;
        let x2 = x1.wrapping_add(pwidth);
        let xstart = x1.max(0);
        let xend = x2.min(width as i32);
        let table_fits = column_table_fits(data, pwidth);
        if !table_fits {
            continue;
        }
        for x in xstart..xend {
            let xi = x as usize;
            if counts[xi] <= 1 {
                continue;
            }
            let col_off = read_patch_col_offset(data, x, x1);
            if col_off < 0 {
                continue;
            }
            let mut cursor = col_off as usize;
            let base = composite_offsets[xi];
            if cursor >= data.len() {
                continue;
            }
            let mut guard = 0usize;
            let max_guard = data.len() / 4 + 2;
            loop {
                guard += 1;
                if guard > max_guard || cursor >= data.len() {
                    break;
                }
                let topdelta = data[cursor];
                if topdelta == 0xff {
                    break;
                }
                let Some(post_end) = cursor.checked_add(4) else {
                    break;
                };
                if post_end > data.len() {
                    break;
                }
                let length = data[cursor + 1] as usize;
                let mut position = patch.origin_y + i32::from(topdelta);
                let mut count = length as i32;
                let src = cursor + 3;
                if position < 0 {
                    // C's R_DrawColumnInCache does not advance `source` when
                    // clipping a negative origin: keep the same quirk.
                    count += position;
                    position = 0;
                }
                if position + count > height as i32 {
                    count = height as i32 - position;
                }
                if count > 0 {
                    let pos = position as usize;
                    let cnt = count as usize;
                    if base + pos + cnt <= block.len() && src + cnt <= data.len() {
                        block[base + pos..base + pos + cnt].copy_from_slice(&data[src..src + cnt]);
                    }
                }
                let Some(next) = cursor.checked_add(length + 4) else {
                    break;
                };
                if next <= cursor {
                    break;
                }
                cursor = next;
            }
        }
    }
    let mut columns = vec![vec![0u8; 128]; width];
    let mut column_posts: Vec<Vec<Post>> = vec![Vec::new(); width];
    let mut total_posts = 0usize;
    for x in 0..width {
        if counts[x] == 1 {
            if let Some((lump, ofs)) = single[x]
                && let Ok(data) = resources.wad.read_lump(lump)
            {
                for (row, cell) in columns[x].iter_mut().enumerate().take(128) {
                    *cell = data.get(ofs.saturating_add(row)).copied().unwrap_or(0);
                }
                // Recover real patch column posts: `single` stored the
                // offset just after the first post's 3-byte header.
                let col_start = ofs.saturating_sub(3);
                let mut cursor = col_start;
                let mut posts = Vec::new();
                let max_guard = data.len() / 4 + 2;
                let mut guard = 0usize;
                loop {
                    guard += 1;
                    if guard > max_guard
                        || cursor >= data.len()
                        || posts.len() >= MAX_COMPILED_POSTS_PER_COLUMN
                        || total_posts >= MAX_COMPILED_POSTS_PER_TEXTURE
                    {
                        break;
                    }
                    let topdelta = data[cursor];
                    if topdelta == 0xff {
                        break;
                    }
                    let Some(post_end) = cursor.checked_add(4) else {
                        break;
                    };
                    if post_end > data.len() {
                        break;
                    }
                    let length = data[cursor + 1] as usize;
                    let raw_start = cursor + 3;
                    let Some(src_end) = raw_start.checked_add(length) else {
                        break;
                    };
                    let Some(src) = data.get(raw_start..src_end) else {
                        break;
                    };
                    let mut raw = vec![0u8; 128];
                    let avail = data.len().saturating_sub(raw_start).min(128);
                    if avail > 0 {
                        raw[..avail].copy_from_slice(&data[raw_start..raw_start + avail]);
                    }
                    posts.push(Post {
                        top_delta: topdelta as usize,
                        length,
                        pixels: src.to_vec(),
                        raw,
                    });
                    total_posts += 1;
                    let Some(next) = cursor.checked_add(length + 4) else {
                        break;
                    };
                    if next <= cursor {
                        break;
                    }
                    cursor = next;
                }
                column_posts[x] = posts;
            }
        } else if counts[x] > 1 {
            let base = composite_offsets[x];
            for (row, cell) in columns[x].iter_mut().enumerate().take(128) {
                *cell = block.get(base + row).copied().unwrap_or(0);
            }
            // Emulate C's `R_GetColumn(tex,col)-3` on composite columns:
            // the 3 bytes before the block offset supply topdelta/length.
            if base >= 3 && base < block.len() && total_posts < MAX_COMPILED_POSTS_PER_TEXTURE {
                let mut cursor = base - 3;
                let mut posts = Vec::new();
                let mut guard = 0;
                loop {
                    guard += 1;
                    if guard > 64
                        || cursor >= block.len()
                        || posts.len() >= MAX_COMPILED_POSTS_PER_COLUMN
                        || total_posts >= MAX_COMPILED_POSTS_PER_TEXTURE
                    {
                        break;
                    }
                    let topdelta = block[cursor];
                    if topdelta == 0xff {
                        break;
                    }
                    let Some(post_end) = cursor.checked_add(4) else {
                        break;
                    };
                    if post_end > block.len() {
                        break;
                    }
                    let length = block[cursor + 1] as usize;
                    let src_start = cursor + 3;
                    let src_end = src_start.saturating_add(length);
                    if src_end > block.len() {
                        break;
                    }
                    let mut raw = vec![0u8; 128];
                    let avail = block.len().saturating_sub(src_start).min(128);
                    if avail > 0 {
                        raw[..avail].copy_from_slice(&block[src_start..src_start + avail]);
                    }
                    posts.push(Post {
                        top_delta: topdelta as usize,
                        length,
                        pixels: block[src_start..src_end].to_vec(),
                        raw,
                    });
                    total_posts += 1;
                    let Some(next) = cursor.checked_add(length + 4) else {
                        break;
                    };
                    if next <= cursor {
                        break;
                    }
                    cursor = next;
                }
                column_posts[x] = posts;
            }
            if column_posts[x].is_empty() {
                let pixels = columns[x][0..height.min(128)].to_vec();
                let mut raw = vec![0u8; 128];
                let avail = pixels.len().min(128);
                raw[..avail].copy_from_slice(&pixels[..avail]);
                column_posts[x] = vec![Post {
                    top_delta: 0,
                    length: avail,
                    pixels,
                    raw,
                }];
            }
        }
    }
    (columns, column_posts)
}

fn make_translation_tables() -> [[u8; 256]; 3] {
    let mut tables = [[0u8; 256]; 3];
    for i in 0..256usize {
        if (0x70..=0x7f).contains(&i) {
            tables[0][i] = (0x60 + (i & 0xf)) as u8;
            tables[1][i] = (0x40 + (i & 0xf)) as u8;
            tables[2][i] = (0x20 + (i & 0xf)) as u8;
        } else {
            tables[0][i] = i as u8;
            tables[1][i] = i as u8;
            tables[2][i] = i as u8;
        }
    }
    tables
}

impl Renderer {
    pub fn new(resources: &Resources, view: ViewSettings) -> Self {
        Self::new_with_target(resources, view, RenderTarget::classic())
    }

    pub fn new_with_target(
        resources: &Resources,
        view: ViewSettings,
        target: RenderTarget,
    ) -> Self {
        let mut textures = Vec::with_capacity(resources.textures.len());
        let mut texture_height = Vec::with_capacity(resources.textures.len());
        let mut texture_width_mask = Vec::with_capacity(resources.textures.len());
        for tex in &resources.textures {
            let (columns, column_posts) = build_texture_columns(resources, tex);
            let width = tex.width.max(0) as usize;
            let mut j = 1usize;
            while j * 2 <= width {
                j <<= 1;
            }
            texture_height.push(tex.height.max(0) << FRACBITS);
            texture_width_mask.push(j.saturating_sub(1));
            textures.push(TextureData {
                columns,
                column_posts,
            });
        }

        let first_flat_lump = resources.first_flat_lump;
        let mut flats = Vec::with_capacity(resources.flats.len());
        for i in 0..resources.flats.len() {
            let data = resources
                .wad
                .read_lump(first_flat_lump + i)
                .map(|d| d.to_vec())
                .unwrap_or_default();
            flats.push(data);
        }
        let mut texture_names = HashMap::new();
        for (i, tex) in resources.textures.iter().enumerate() {
            texture_names.entry(tex.name).or_insert(i);
        }
        let first_sprite_lump = resources.first_sprite_lump;
        let num_sprite_lumps = resources.num_sprite_lumps;
        let (sprites, sprite_meta) =
            build_sprites(resources.wad.clone(), first_sprite_lump, num_sprite_lumps);
        let colormaps = resources.colormap.clone();
        let translation_tables = make_translation_tables();
        let anims = build_anims(resources);
        let texture_translation: Vec<usize> = (0..textures.len()).collect();
        let flat_translation: Vec<usize> = (0..flats.len()).collect();
        let sky_texture = resources
            .check_texture_num_for_name("SKY1")
            .filter(|&id| id != 0)
            .unwrap_or(0);

        let target = RenderTarget {
            width: target.width.max(64),
            height: target.height.max(48),
            aspect: target.aspect,
        };
        let mut renderer = Self {
            screen: Framebuffer::new(target.width, target.height),
            mapped_lines: Vec::new(),
            target_width: target.width,
            target_height: target.height,
            aspect_policy: target.aspect,
            content_x: 0,
            content_y: 0,
            content_width: target.width as i32,
            content_height: target.height as i32,
            extra_width: 0,
            scale_x: FRACUNIT,
            scale_y: FRACUNIT,
            vertical_ratio: FRACUNIT,
            base_scaledviewwidth: 0,
            screenblocks: 9,
            detailshift: 0,
            scaledviewwidth: 0,
            viewwidth: 0,
            viewheight: 0,
            viewwindowx: 0,
            viewwindowy: 0,
            centerx: 0,
            centery: 0,
            centerxfrac: 0,
            centeryfrac: 0,
            base_centery: 0,
            base_centeryfrac: 0,
            vertical_focal: 0,
            view_pitch: 0,
            pitch_shift: 0,
            precise_trig: false,
            projection: 0,
            pspritescale: 0,
            pspritescale_v: 0,
            pspriteiscale: 0,
            pspriteiscale_v: 0,
            clipangle: 0,
            viewangletox: vec![0; FINEANGLES / 2],
            xtoviewangle: vec![0; SCREENWIDTH + 1],
            yslope: vec![0; SCREENHEIGHT],
            distscale: vec![0; SCREENWIDTH],
            scalelight: [[0; MAXLIGHTSCALE]; LIGHTLEVELS],
            zlight: [[0; MAXLIGHTZ]; LIGHTLEVELS],
            scalelightfixed: [0; MAXLIGHTSCALE],
            colormaps,
            textures,
            texture_names,
            texture_height,
            texture_width_mask,
            flats,
            first_sprite_lump,
            sprites,
            sprite_meta,
            sprite_patches: vec![None; num_sprite_lumps],
            wad: resources.wad.clone(),
            translation_tables,
            sky_flat: resources.sky_flat,
            sky_texture,
            sky_texturemid: 100 * FRACUNIT,
            anims,
            texture_translation,
            flat_translation,
            sector_heights: Vec::new(),
            viewx: 0,
            viewy: 0,
            viewz: 0,
            viewangle: 0,
            viewcos: 0,
            viewsin: 0,
            extralight: 0,
            fixedcolormap: None,
            viewplayer: 0,
            walllights: Some(0),
            spritelights: Some(0),
            solidsegs: Vec::new(),
            drawsegs: Vec::new(),
            ceilingclip: vec![-1; SCREENWIDTH],
            floorclip: vec![SCREENHEIGHT as i16; SCREENWIDTH],
            visplanes: Vec::new(),
            floorplane: None,
            ceilingplane: None,
            spanstart: vec![0; SCREENHEIGHT],
            cachedheight: vec![0; SCREENHEIGHT],
            cacheddistance: vec![0; SCREENHEIGHT],
            cachedxstep: vec![0; SCREENHEIGHT],
            cachedystep: vec![0; SCREENHEIGHT],
            planeheight: 0,
            basexscale: 0,
            baseyscale: 0,
            base_x_dir: 0,
            base_y_dir: 0,
            render_valid_count: 0,
            sectors_seen: HashMap::new(),
            vissprites: Vec::new(),
            fuzzpos: 0,
            curline: SegId(0),
            frontsector: SectorId(0),
            rw_x: 0,
            rw_stopx: 0,
            rw_scale: 0,
            rw_scalestep: 0,
            rw_centerangle: 0,
            rw_offset: 0,
            rw_distance: 0,
            rw_angle1: 0,
            rw_normalangle: 0,
            rw_midtexturemid: 0,
            rw_toptexturemid: 0,
            rw_bottomtexturemid: 0,
            worldtop: 0,
            worldbottom: 0,
            worldhigh: 0,
            worldlow: 0,
            midtexture: 0,
            toptexture: 0,
            bottomtexture: 0,
            maskedtexture: false,
            segtextured: false,
            markfloor: false,
            markceiling: false,
            pixhigh: 0,
            pixlow: 0,
            pixhighstep: 0,
            pixlowstep: 0,
            topfrac: 0,
            topstep: 0,
            bottomfrac: 0,
            bottomstep: 0,
            maskedtexturecol: None,
            wall_lights_fixed: false,
        };
        renderer.init_light_tables();
        renderer.set_view_size(view.screenblocks, view.detail);
        renderer
    }

    fn init_light_tables(&mut self) {
        for (i, row) in self.zlight.iter_mut().enumerate() {
            let startmap =
                ((LIGHTLEVELS - 1 - i) as i32) * 2 * NUMCOLORMAPS as i32 / LIGHTLEVELS as i32;
            for (j, slot) in row.iter_mut().enumerate() {
                let scale = fixed_div(
                    (SCREENWIDTH as i32 / 2) * FRACUNIT,
                    ((j as i32) + 1) << LIGHTZSHIFT,
                ) >> LIGHTSCALESHIFT;
                let mut level = startmap - scale / DISTMAP;
                if level < 0 {
                    level = 0;
                }
                if level >= NUMCOLORMAPS as i32 {
                    level = NUMCOLORMAPS as i32 - 1;
                }
                *slot = level as usize;
            }
        }
    }

    pub fn set_target(&mut self, target: RenderTarget) {
        let target = RenderTarget {
            width: target.width.max(64),
            height: target.height.max(48),
            aspect: target.aspect,
        };
        self.target_width = target.width;
        self.target_height = target.height;
        self.aspect_policy = target.aspect;
        self.screen = Framebuffer::new(target.width, target.height);
        self.set_view_size(self.screenblocks, self.detailshift);
    }

    #[inline]
    fn scale_dim(base: i32, scale: Fixed) -> i32 {
        ((i64::from(base) * i64::from(scale) + i64::from(FRACUNIT) / 2) >> FRACBITS) as i32
    }

    pub fn set_view_size(&mut self, screenblocks: i32, detail: i32) {
        self.screenblocks = screenblocks;
        self.detailshift = detail;
        let base_scaled = if screenblocks == 11 {
            SCREENWIDTH as i32
        } else {
            screenblocks * 32
        };
        let base_height = if screenblocks == 11 {
            SCREENHEIGHT as i32
        } else {
            (screenblocks * 168 / 10) & !7
        };
        self.base_scaledviewwidth = base_scaled;

        let tw = self.target_width as i32;
        let th = self.target_height as i32;
        self.precise_trig = !(tw == SCREENWIDTH as i32 && th == SCREENHEIGHT as i32);
        // Only the two classic low-res presets use the original 320x200
        // pixel grid. Wider 1.6-ratio targets (e.g. 1280x800, 1440x900) are
        // genuine 16:10 widescreen modes with horizontal FOV extension.
        let legacy_pixels = (tw == 320 && th == 200) || (tw == 640 && th == 400);
        let (content_x, content_y, content_w, content_h, scale_x, scale_y, extra_w) =
            if legacy_pixels {
                let sx = ((i64::from(tw) * i64::from(FRACUNIT) + 160) / 320) as Fixed;
                let sy = ((i64::from(th) * i64::from(FRACUNIT) + 100) / 200) as Fixed;
                (0, 0, tw, th, sx, sy, 0)
            } else if i64::from(tw) * 3 >= i64::from(th) * 4 {
                let cw = ((i64::from(th) * 4) / 3) as i32;
                let sx = ((i64::from(cw) * i64::from(FRACUNIT) + 160) / 320) as Fixed;
                let sy = ((i64::from(th) * i64::from(FRACUNIT) + 100) / 200) as Fixed;
                match self.aspect_policy {
                    AspectPolicy::Widescreen => {
                        let extra = (tw - cw).max(0);
                        (0, 0, cw, th, sx, sy, extra)
                    }
                    AspectPolicy::Pillarbox43 => ((tw - cw) / 2, 0, cw, th, sx, sy, 0),
                }
            } else {
                // Narrower than 4:3: letterbox a 4:3 frame fitted to width.
                let ch = ((i64::from(tw) * 3) / 4) as i32;
                let sx = ((i64::from(tw) * i64::from(FRACUNIT) + 160) / 320) as Fixed;
                let sy = ((i64::from(ch) * i64::from(FRACUNIT) + 100) / 200) as Fixed;
                (0, (th - ch) / 2, tw, ch, sx, sy, 0)
            };
        let vertical_ratio = if scale_x == 0 {
            FRACUNIT
        } else {
            fixed_div(scale_y, scale_x)
        };
        self.content_x = content_x;
        self.content_y = content_y;
        self.content_width = content_w;
        self.content_height = content_h;
        self.extra_width = extra_w;
        self.scale_x = scale_x;
        self.scale_y = scale_y;
        self.vertical_ratio = vertical_ratio;

        let base_view_target = Self::scale_dim(base_scaled, scale_x);
        let extra_view = if self.aspect_policy == AspectPolicy::Widescreen && extra_w > 0 {
            ((i64::from(extra_w) * i64::from(base_scaled)) / 320) as i32
        } else {
            0
        };
        self.scaledviewwidth = base_view_target + extra_view;
        self.viewheight = Self::scale_dim(base_height, scale_y);
        self.viewwidth = self.scaledviewwidth >> self.detailshift.max(0);
        self.base_centery = self.viewheight / 2;
        self.base_centeryfrac = self.base_centery << FRACBITS;
        self.centery = self.base_centery;
        self.centerx = self.viewwidth / 2;
        self.centerxfrac = self.centerx << FRACBITS;
        self.centeryfrac = self.base_centeryfrac;

        let base_vw = base_scaled >> self.detailshift.max(0);
        let base_projection = (base_vw.max(1) << FRACBITS) / 2;
        self.projection = fixed_mul(base_projection, scale_x);

        let area_w = content_w + extra_w;
        self.viewwindowx = content_x + (area_w - self.scaledviewwidth) / 2;
        if base_scaled == SCREENWIDTH as i32 {
            self.viewwindowy = content_y;
        } else {
            let sbar_h = Self::scale_dim(SBARHEIGHT as i32, scale_y);
            self.viewwindowy = content_y + (content_h - sbar_h - self.viewheight) / 2;
        }

        self.viewangletox = vec![0; FINEANGLES / 2];
        self.xtoviewangle = vec![0; (self.viewwidth.max(0) as usize) + 1];
        self.init_texture_mapping();

        let vw = self.viewwidth.max(1);
        if self.target_width == SCREENWIDTH && self.target_height == SCREENHEIGHT {
            self.pspritescale = (FRACUNIT * vw) / SCREENWIDTH as i32;
            self.pspritescale_v = self.pspritescale;
            self.pspriteiscale = (FRACUNIT * SCREENWIDTH as i32) / vw;
            self.pspriteiscale_v = self.pspriteiscale;
        } else {
            let base_pspritescale = (FRACUNIT * base_vw.max(1)) / SCREENWIDTH as i32;
            self.pspritescale = fixed_mul(base_pspritescale, scale_x);
            self.pspritescale_v = fixed_mul(self.pspritescale, vertical_ratio);
            self.pspriteiscale = fixed_div(FRACUNIT, self.pspritescale.max(1));
            self.pspriteiscale_v = fixed_div(FRACUNIT, self.pspritescale_v.max(1));
        }

        self.yslope = vec![0; self.viewheight.max(0) as usize];
        self.vertical_focal = fixed_mul(
            self.projection
                .wrapping_shl(self.detailshift.clamp(0, 2) as u32),
            vertical_ratio,
        );
        let vertical_focal = self.vertical_focal;
        for i in 0..self.viewheight as usize {
            let dy = ((i as i32 - self.viewheight / 2) << FRACBITS).wrapping_add(FRACUNIT / 2);
            let dy = abs_i32(dy);
            self.yslope[i] = fixed_div(vertical_focal, dy);
        }
        self.recompute_pitch_shift();
        self.distscale = vec![0; self.viewwidth.max(0) as usize];
        for i in 0..self.viewwidth as usize {
            let angle = (self.xtoviewangle[i] >> ANGLETOFINESHIFT) as usize;
            let cosadj = abs_i32(fine_cosine(angle));
            self.distscale[i] = fixed_div(FRACUNIT, cosadj);
        }
        for (i, row) in self.scalelight.iter_mut().enumerate() {
            let startmap =
                ((LIGHTLEVELS - 1 - i) as i32) * 2 * NUMCOLORMAPS as i32 / LIGHTLEVELS as i32;
            for (j, slot) in row.iter_mut().enumerate() {
                let mut level =
                    startmap - (j as i32) * SCREENWIDTH as i32 / base_scaled.max(1) / DISTMAP;
                if level < 0 {
                    level = 0;
                }
                if level >= NUMCOLORMAPS as i32 {
                    level = NUMCOLORMAPS as i32 - 1;
                }
                *slot = level as usize;
            }
        }
        self.ceilingclip = vec![-1; self.viewwidth.max(0) as usize];
        self.floorclip = vec![self.viewheight as i16; self.viewwidth.max(0) as usize];
        self.spanstart = vec![0; self.viewheight.max(0) as usize];
        self.cachedheight = vec![0; self.viewheight.max(0) as usize];
        self.cacheddistance = vec![0; self.viewheight.max(0) as usize];
        self.cachedxstep = vec![0; self.viewheight.max(0) as usize];
        self.cachedystep = vec![0; self.viewheight.max(0) as usize];
    }

    fn init_texture_mapping(&mut self) {
        let focallength = fixed_div(
            self.projection,
            FINETANGENT[FINEANGLES / 4 + FIELDOFVIEW / 2],
        );
        for i in 0..FINEANGLES / 2 {
            let t = if FINETANGENT[i] > 2 * FRACUNIT {
                -1
            } else if FINETANGENT[i] < -2 * FRACUNIT {
                self.viewwidth + 1
            } else {
                let mut t = fixed_mul(FINETANGENT[i], focallength);
                t = (self.centerxfrac.wrapping_sub(t).wrapping_add(FRACUNIT - 1)) >> FRACBITS;
                if t < -1 {
                    -1
                } else if t > self.viewwidth + 1 {
                    self.viewwidth + 1
                } else {
                    t
                }
            };
            self.viewangletox[i] = t;
        }
        for x in 0..=self.viewwidth as usize {
            let mut i = 0usize;
            while i < FINEANGLES / 2 && self.viewangletox[i] > x as i32 {
                i += 1;
            }
            self.xtoviewangle[x] = ((i as u32) << ANGLETOFINESHIFT).wrapping_sub(ANG90);
        }
        for i in 0..FINEANGLES / 2 {
            let t = fixed_mul(FINETANGENT[i], focallength);
            let _t = self.centerx.wrapping_sub(t);
            if self.viewangletox[i] == -1 {
                self.viewangletox[i] = 0;
            } else if self.viewangletox[i] == self.viewwidth + 1 {
                self.viewangletox[i] = self.viewwidth;
            }
        }
        self.clipangle = self.xtoviewangle[0];
    }

    pub fn prepare_level(&mut self, map_name: &str, game_mode: GameMode) {
        let sky_num = match game_mode {
            GameMode::Commercial => {
                let map: i32 = map_name
                    .chars()
                    .skip_while(|c| !c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .unwrap_or(1);
                if map < 12 {
                    "SKY1"
                } else if map < 21 {
                    "SKY2"
                } else {
                    "SKY3"
                }
            }
            _ => {
                let ep = map_name
                    .chars()
                    .nth(1)
                    .and_then(|c| c.to_digit(10))
                    .unwrap_or(1);
                match ep {
                    1 => "SKY1",
                    2 => "SKY2",
                    3 => "SKY3",
                    _ => "SKY4",
                }
            }
        };
        if let Some(id) = self.lookup_texture(sky_num) {
            self.sky_texture = id;
        }
        self.sky_texturemid = 100 * FRACUNIT;
        self.update_animations(0);
    }

    fn lookup_texture(&self, name: &str) -> Option<usize> {
        let target = LumpName::from_str_lossy(name);
        self.texture_names.get(&target).copied()
    }

    fn update_animations(&mut self, leveltime: i32) {
        for (i, t) in self.texture_translation.iter_mut().enumerate() {
            *t = i;
        }
        for (i, t) in self.flat_translation.iter_mut().enumerate() {
            *t = i;
        }
        let lt = leveltime;
        for anim in &self.anims {
            let target = if anim.is_texture {
                &mut self.texture_translation
            } else {
                &mut self.flat_translation
            };
            for (i, slot) in target
                .iter_mut()
                .enumerate()
                .skip(anim.basepic)
                .take(anim.numpics)
            {
                let pic = anim.basepic
                    + (((lt / anim.speed) as i64 + i as i64).rem_euclid(anim.numpics as i64)
                        as usize);
                *slot = pic;
            }
        }
    }

    pub fn view_hash(&self) -> u64 {
        self.screen.region_hash(
            self.viewwindowx.max(0) as usize,
            self.viewwindowy.max(0) as usize,
            self.viewwidth.max(0) as usize,
            self.viewheight.max(0) as usize,
        )
    }
}

fn build_sprites(
    wad: WadDirectory,
    first_sprite_lump: usize,
    num_sprite_lumps: usize,
) -> (Vec<SpriteDef>, Vec<Option<SpriteMeta>>) {
    let mut sprites = Vec::with_capacity(SPR_NAMES.len());
    let last = first_sprite_lump + num_sprite_lumps;
    let lumps = wad.lumps();
    for &name in &SPR_NAMES {
        let name_bytes = name.as_bytes();
        let mut frames: [Option<SpriteFrame>; 29] = std::array::from_fn(|_| None);
        let mut rotate_state: [i8; 29] = [-1; 29];
        let mut maxframe: i32 = -1;
        let mut install = |lump_idx: usize,
                           frame: usize,
                           rotation: usize,
                           flipped: bool,
                           frames: &mut [Option<SpriteFrame>; 29],
                           rotate_state: &mut [i8; 29]| {
            if frame >= 29 || rotation > 8 {
                return;
            }
            if frame as i32 > maxframe {
                maxframe = frame as i32;
            }
            let frame_entry = frames[frame].get_or_insert_with(SpriteFrame::default);
            if rotation == 0 {
                rotate_state[frame] = 0;
                for r in 0..8 {
                    frame_entry.lump[r] = (lump_idx - first_sprite_lump) as i32;
                    frame_entry.flip[r] = flipped;
                }
            } else {
                rotate_state[frame] = 1;
                frame_entry.rotate = true;
                let r = rotation - 1;
                frame_entry.lump[r] = (lump_idx - first_sprite_lump) as i32;
                frame_entry.flip[r] = flipped;
            }
        };
        for lump_idx in first_sprite_lump..last {
            let Some(lump) = lumps.get(lump_idx) else {
                break;
            };
            let raw = lump.name.as_bytes();
            if &raw[0..4] != name_bytes {
                continue;
            }
            let frame = raw[4].wrapping_sub(b'A') as usize;
            let rotation = raw[5].wrapping_sub(b'0') as usize;
            install(
                lump_idx,
                frame,
                rotation,
                false,
                &mut frames,
                &mut rotate_state,
            );
            if raw[6] != 0 {
                let frame2 = raw[6].wrapping_sub(b'A') as usize;
                let rotation2 = raw[7].wrapping_sub(b'0') as usize;
                install(
                    lump_idx,
                    frame2,
                    rotation2,
                    true,
                    &mut frames,
                    &mut rotate_state,
                );
            }
        }
        let mut sprite = SpriteDef::default();
        if maxframe >= 0 {
            for frame in 0..=maxframe as usize {
                let mut f = frames[frame].clone().unwrap_or_default();
                f.rotate = rotate_state[frame] == 1;
                sprite.frames.push(f);
            }
        }
        sprites.push(sprite);
    }
    let mut meta = vec![None; num_sprite_lumps];
    for (i, slot) in meta.iter_mut().enumerate().take(num_sprite_lumps) {
        if let Ok(data) = wad.read_lump(first_sprite_lump + i)
            && data.len() >= 8
        {
            let width = i16::from_le_bytes([data[0], data[1]]) as i32;
            let left = i16::from_le_bytes([data[4], data[5]]) as i32;
            let top = i16::from_le_bytes([data[6], data[7]]) as i32;
            *slot = Some(SpriteMeta {
                width: width << FRACBITS,
                left_offset: left << FRACBITS,
                top_offset: top << FRACBITS,
            });
        }
    }
    (sprites, meta)
}

fn build_anims(resources: &Resources) -> Vec<Anim> {
    const DEFS: [(&str, &str, bool, i32); 22] = [
        ("NUKAGE1", "NUKAGE3", false, 8),
        ("FWATER1", "FWATER4", false, 8),
        ("SWATER1", "SWATER4", false, 8),
        ("LAVA1", "LAVA4", false, 8),
        ("BLOOD1", "BLOOD3", false, 8),
        ("RROCK05", "RROCK08", false, 8),
        ("SLIME01", "SLIME04", false, 8),
        ("SLIME05", "SLIME08", false, 8),
        ("SLIME09", "SLIME12", false, 8),
        ("BLODGR1", "BLODGR4", true, 8),
        ("SLADRIP1", "SLADRIP3", true, 8),
        ("BLODRIP1", "BLODRIP4", true, 8),
        ("FIREWALA", "FIREWALL", true, 8),
        ("GSTFONT1", "GSTFONT3", true, 8),
        ("FIRELAV3", "FIRELAVA", true, 8),
        ("FIREMAG1", "FIREMAG3", true, 8),
        ("FIREBLU1", "FIREBLU2", true, 8),
        ("ROCKRED1", "ROCKRED3", true, 8),
        ("BFALL1", "BFALL4", true, 8),
        ("SFALL1", "SFALL4", true, 8),
        ("WFALL1", "WFALL4", true, 8),
        ("DBRAIN1", "DBRAIN4", true, 8),
    ];
    let mut out = Vec::new();
    for (start, end, is_texture, speed) in DEFS {
        let (basepic, picnum) = if is_texture {
            let Some(a) = resources.check_texture_num_for_name(start) else {
                continue;
            };
            let Some(b) = resources.check_texture_num_for_name(end) else {
                continue;
            };
            (a, b)
        } else {
            let Ok(a) = resources.flat_num_for_name(start) else {
                continue;
            };
            let Ok(b) = resources.flat_num_for_name(end) else {
                continue;
            };
            (a, b)
        };
        if picnum < basepic {
            continue;
        }
        let numpics = picnum - basepic + 1;
        if numpics < 2 {
            continue;
        }
        out.push(Anim {
            is_texture,
            basepic,
            numpics,
            speed,
        });
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_column(
    screen: &mut Framebuffer,
    vx: i32,
    vy: i32,
    x: i32,
    x_scale: i32,
    yl: i32,
    yh: i32,
    iscale: Fixed,
    texturemid: Fixed,
    centery: i32,
    colormap: &[u8],
    source: &[u8],
) {
    let count = yh.wrapping_sub(yl);
    if count < 0 {
        return;
    }
    let x_scale = x_scale.max(1);
    let sx0 = vx + x * x_scale;
    let mut frac = texturemid.wrapping_add(yl.wrapping_sub(centery).wrapping_mul(iscale));
    for i in 0..=count {
        let y = vy + yl + i;
        if y >= 0 && (y as usize) < screen.height {
            let idx = ((frac >> FRACBITS) & 127) as usize;
            let pixel = source.get(idx).copied().unwrap_or(0);
            let color = colormap.get(pixel as usize).copied().unwrap_or(pixel);
            let row = y as usize * screen.width;
            for dx in 0..x_scale {
                let sx = sx0 + dx;
                if sx >= 0 && (sx as usize) < screen.width {
                    screen.pixels[row + sx as usize] = color;
                }
            }
        }
        frac = frac.wrapping_add(iscale);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_fuzz_column(
    screen: &mut Framebuffer,
    vx: i32,
    vy: i32,
    x: i32,
    x_scale: i32,
    yl: i32,
    yh: i32,
    iscale: Fixed,
    texturemid: Fixed,
    centery: i32,
    colormaps: &[u8],
    viewheight: i32,
    fuzzpos: &mut usize,
) {
    let mut yl = yl;
    let mut yh = yh;
    if yl == 0 {
        yl = 1;
    }
    if yh == viewheight - 1 {
        yh = viewheight - 2;
    }
    let count = yh - yl;
    if count < 0 {
        return;
    }
    let x_scale = x_scale.max(1);
    let sx0 = vx + x * x_scale;
    let mut frac = texturemid.wrapping_add(yl.wrapping_sub(centery).wrapping_mul(iscale));
    let row_width = screen.width as isize;
    for i in 0..=count {
        let y = vy + yl + i;
        if y >= 0 && (y as usize) < screen.height {
            let cmap = 6 * 256;
            for dx in 0..x_scale {
                let sx = sx0 + dx;
                if sx < 0 || sx as usize >= screen.width {
                    continue;
                }
                let base = y as usize * screen.width + sx as usize;
                let sample = base as isize + FUZZOFFSET[*fuzzpos] as isize * row_width;
                let sample_px = if sample >= 0 && (sample as usize) < screen.pixels.len() {
                    screen.pixels[sample as usize]
                } else {
                    0
                };
                screen.pixels[base] = colormaps
                    .get(cmap + sample_px as usize)
                    .copied()
                    .unwrap_or(sample_px);
            }
        }
        *fuzzpos += 1;
        if *fuzzpos == FUZZTABLE {
            *fuzzpos = 0;
        }
        frac = frac.wrapping_add(iscale);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_translated_column(
    screen: &mut Framebuffer,
    vx: i32,
    vy: i32,
    x: i32,
    x_scale: i32,
    yl: i32,
    yh: i32,
    iscale: Fixed,
    texturemid: Fixed,
    centery: i32,
    colormap: &[u8],
    source: &[u8],
    translation: &[u8; 256],
) {
    let count = yh.wrapping_sub(yl);
    if count < 0 {
        return;
    }
    let x_scale = x_scale.max(1);
    let sx0 = vx + x * x_scale;
    let mut frac = texturemid.wrapping_add(yl.wrapping_sub(centery).wrapping_mul(iscale));
    for i in 0..=count {
        let y = vy + yl + i;
        if y >= 0 && (y as usize) < screen.height {
            let idx = (frac >> FRACBITS) as usize;
            let pixel = source.get(idx).copied().unwrap_or(0);
            let mapped = translation[pixel as usize];
            let color = colormap.get(mapped as usize).copied().unwrap_or(mapped);
            let row = y as usize * screen.width;
            for dx in 0..x_scale {
                let sx = sx0 + dx;
                if sx >= 0 && (sx as usize) < screen.width {
                    screen.pixels[row + sx as usize] = color;
                }
            }
        }
        frac = frac.wrapping_add(iscale);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_span(
    screen: &mut Framebuffer,
    vx: i32,
    vy: i32,
    x1: i32,
    x2: i32,
    y: i32,
    xfrac: Fixed,
    yfrac: Fixed,
    xstep: Fixed,
    ystep: Fixed,
    colormap: &[u8],
    flat: &[u8],
) {
    if x2 < x1 {
        return;
    }
    let sy = vy + y;
    if sy < 0 || sy as usize >= screen.height {
        return;
    }
    let mut xf = xfrac;
    let mut yf = yfrac;
    let row = sy as usize * screen.width;
    let count = x2 - x1;
    for i in 0..=count {
        let sx = vx + x1 + i;
        if sx >= 0 && (sx as usize) < screen.width {
            let spot = (((yf >> 10) & 4032) + ((xf >> 16) & 63)) as usize;
            let pixel = flat.get(spot).copied().unwrap_or(0);
            let color = colormap.get(pixel as usize).copied().unwrap_or(pixel);
            screen.pixels[row + sx as usize] = color;
        }
        xf = xf.wrapping_add(xstep);
        yf = yf.wrapping_add(ystep);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_span_low(
    screen: &mut Framebuffer,
    vx: i32,
    vy: i32,
    x1: i32,
    x2: i32,
    y: i32,
    x_scale: i32,
    xfrac: Fixed,
    yfrac: Fixed,
    xstep: Fixed,
    ystep: Fixed,
    colormap: &[u8],
    flat: &[u8],
) {
    if x2 < x1 {
        return;
    }
    let sy = vy + y;
    if sy < 0 || sy as usize >= screen.height {
        return;
    }
    let x_scale = x_scale.max(1);
    let mut xf = xfrac;
    let mut yf = yfrac;
    let row = sy as usize * screen.width;
    let count = x2 - x1;
    for i in 0..=count {
        let spot = (((yf >> 10) & 4032) + ((xf >> 16) & 63)) as usize;
        let pixel = flat.get(spot).copied().unwrap_or(0);
        let color = colormap.get(pixel as usize).copied().unwrap_or(pixel);
        for dx in 0..x_scale {
            let sx = vx + x1 * x_scale + i * x_scale + dx;
            if sx >= 0 && (sx as usize) < screen.width {
                screen.pixels[row + sx as usize] = color;
            }
        }
        xf = xf.wrapping_add(xstep);
        yf = yf.wrapping_add(ystep);
    }
}

impl Renderer {
    fn detail_x_scale(&self) -> i32 {
        1i32 << self.detailshift.clamp(0, 2) as u32
    }

    fn sector_floor_height(&self, level: &Level, sector: SectorId) -> Fixed {
        self.sector_heights
            .get(sector.index())
            .map_or(level.sectors[sector.index()].floor_height, |h| h.floor)
    }

    fn sector_ceiling_height(&self, level: &Level, sector: SectorId) -> Fixed {
        self.sector_heights
            .get(sector.index())
            .map_or(level.sectors[sector.index()].ceiling_height, |h| h.ceiling)
    }

    /// Set optional M8 mouselook camera pitch (signed BAM, positive = up).
    /// Pitch 0 reproduces the exact vanilla view centre.
    pub fn set_view_pitch(&mut self, pitch_angle: i32) {
        let clamped = pitch_angle.clamp(-MAX_LOOK_PITCH, MAX_LOOK_PITCH);
        if clamped != self.view_pitch {
            self.view_pitch = clamped;
            self.recompute_pitch_shift();
        }
    }

    pub fn view_pitch(&self) -> i32 {
        self.view_pitch
    }

    /// Per-screen-pixel flat texture step for a plane at `distance`.
    /// High-res targets keep the projection division after multiplying by
    /// distance: forming a Q16.16 basexscale first leaves only ~5 effective
    /// bits at 3840-wide projection, making the whole floor jump every couple
    /// of degrees while turning. Classic 320x200 keeps the exact C rounding.
    fn plane_steps(&self, distance: Fixed) -> (Fixed, Fixed) {
        if self.precise_trig {
            let projection = i64::from(self.projection.max(1));
            let step = |dir: Fixed| -> Fixed {
                let num = i64::from(distance) * i64::from(dir);
                (num / projection).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as Fixed
            };
            (step(self.base_x_dir), step(self.base_y_dir))
        } else {
            (
                fixed_mul(distance, self.basexscale),
                fixed_mul(distance, self.baseyscale),
            )
        }
    }

    fn recompute_pitch_shift(&mut self) {
        let slope = pitch_to_slope(self.view_pitch);
        let shift = if slope == 0 {
            0
        } else {
            fixed_mul(self.vertical_focal, slope) >> FRACBITS
        };
        self.pitch_shift = shift;
        self.centery = self.base_centery.wrapping_add(shift);
        self.centeryfrac = self.base_centeryfrac.wrapping_add(shift << FRACBITS);
    }

    fn setup_frame(
        &mut self,
        state: &GameState,
        player_index: usize,
        override_pose: Option<ViewPose>,
    ) {
        self.recompute_pitch_shift();
        let player = &state.players[player_index];
        self.viewplayer = player_index;
        if let Some(pose) = override_pose {
            self.viewx = pose.x;
            self.viewy = pose.y;
            self.viewangle = pose.angle;
            self.viewz = pose.z;
            if self.precise_trig {
                self.viewsin = sine_bam(self.viewangle, true);
                self.viewcos = cosine_bam(self.viewangle, true);
            } else {
                self.viewsin = fine_sine((self.viewangle >> ANGLETOFINESHIFT) as usize);
                self.viewcos = fine_cosine((self.viewangle >> ANGLETOFINESHIFT) as usize);
            }
        } else if let Some(mo_id) = player.mo {
            let mo = &state.mobjs[mo_id.index()];
            self.viewx = mo.x;
            self.viewy = mo.y;
            self.viewangle = mo.angle;
            self.viewz = player.view_z;
            if self.precise_trig {
                self.viewsin = sine_bam(self.viewangle, true);
                self.viewcos = cosine_bam(self.viewangle, true);
            } else {
                self.viewsin = fine_sine((self.viewangle >> ANGLETOFINESHIFT) as usize);
                self.viewcos = fine_cosine((self.viewangle >> ANGLETOFINESHIFT) as usize);
            }
        } else {
            self.viewx = 0;
            self.viewy = 0;
            self.viewangle = 0;
            self.viewz = 0;
            self.viewsin = 0;
            self.viewcos = 0;
        }
        self.extralight = player.extra_light;
        if player.fixed_colormap != 0 {
            self.fixedcolormap = Some(player.fixed_colormap as usize);
            self.scalelightfixed = [player.fixed_colormap as usize; MAXLIGHTSCALE];
            self.walllights = None;
            self.wall_lights_fixed = true;
        } else {
            self.fixedcolormap = None;
            self.wall_lights_fixed = false;
        }
        self.render_valid_count = self.render_valid_count.wrapping_add(1);
    }

    fn clear_clip_segs(&mut self) {
        self.solidsegs.clear();
    }

    fn clear_planes(&mut self) {
        for i in 0..self.viewwidth as usize {
            self.floorclip[i] = self.viewheight as i16;
            self.ceilingclip[i] = -1;
        }
        self.visplanes.clear();
        self.floorplane = None;
        self.ceilingplane = None;
        self.cachedheight.fill(0);
        let angle_bam = self.viewangle.wrapping_sub(ANG90);
        if self.precise_trig {
            self.base_x_dir = cosine_bam(angle_bam, true);
            self.base_y_dir = -sine_bam(angle_bam, true);
        } else {
            let angle = (angle_bam >> ANGLETOFINESHIFT) as usize;
            let cosine = fine_cosine(angle);
            let sine = fine_sine(angle);
            self.base_x_dir = cosine;
            self.base_y_dir = -sine;
            self.basexscale = fixed_div(cosine, self.projection.max(1));
            self.baseyscale = -fixed_div(sine, self.projection.max(1));
        }
    }

    fn clear_sprites(&mut self) {
        self.vissprites.clear();
    }

    fn render_bsp_node(&mut self, state: &GameState, level: &Level, bspnum: i32) {
        enum BspTask {
            Visit(i32),
            CheckOther(usize, usize),
        }
        let mut stack = vec![BspTask::Visit(bspnum)];
        let mut node_visits = 0usize;
        let max_node_visits = level.nodes.len();
        while let Some(task) = stack.pop() {
            match task {
                BspTask::Visit(num) => {
                    if num & (NF_SUBSECTOR as i32) != 0 {
                        let sub = if num == -1 {
                            0
                        } else {
                            (num & !(NF_SUBSECTOR as i32)) as usize
                        };
                        self.subsector(state, level, sub);
                        continue;
                    }
                    if num < 0 || node_visits >= max_node_visits {
                        continue;
                    }
                    let idx = num as usize;
                    if idx >= level.nodes.len() {
                        continue;
                    }
                    node_visits += 1;
                    let node = &level.nodes[idx];
                    let side = point_on_side(node, self.viewx, self.viewy);
                    let child = node.children[side] as i32;
                    let other = side ^ 1;
                    // Match the recursive C visit order: child[side] first,
                    // then child[other] only if its bounding box is visible
                    // after the first subtree updated the clip ranges.
                    stack.push(BspTask::CheckOther(idx, other));
                    stack.push(BspTask::Visit(child));
                }
                BspTask::CheckOther(idx, other) => {
                    if idx < level.nodes.len() && self.check_bbox(&level.nodes[idx].bbox[other]) {
                        let child = level.nodes[idx].children[other] as i32;
                        stack.push(BspTask::Visit(child));
                    }
                }
            }
        }
    }

    fn check_bbox(&self, bspcoord: &[Fixed; 4]) -> bool {
        let boxx = if self.viewx <= bspcoord[2] {
            0
        } else if self.viewx < bspcoord[3] {
            1
        } else {
            2
        };
        let boxy = if self.viewy >= bspcoord[0] {
            0
        } else if self.viewy > bspcoord[1] {
            1
        } else {
            2
        };
        let boxpos = (boxy << 2) + boxx;
        if boxpos == 5 {
            return true;
        }
        if boxpos >= CHECKCOORD.len() {
            return true;
        }
        let cc = CHECKCOORD[boxpos];
        if cc[0] == 0 && cc[1] == 0 && cc[2] == 0 && cc[3] == 0 {
            return true;
        }
        let x1 = bspcoord[cc[0]];
        let y1 = bspcoord[cc[1]];
        let x2 = bspcoord[cc[2]];
        let y2 = bspcoord[cc[3]];
        let angle1 = point_to_angle(self.viewx, self.viewy, x1, y1).wrapping_sub(self.viewangle);
        let angle2 = point_to_angle(self.viewx, self.viewy, x2, y2).wrapping_sub(self.viewangle);
        let span = angle1.wrapping_sub(angle2);
        if span >= ANG180 {
            return true;
        }
        let mut angle1 = angle1;
        let mut angle2 = angle2;
        let mut right_clipped = false;
        let mut tspan = angle1.wrapping_add(self.clipangle);
        if tspan > 2u32.wrapping_mul(self.clipangle) {
            tspan = tspan.wrapping_sub(2u32.wrapping_mul(self.clipangle));
            if tspan >= span {
                return false;
            }
            angle1 = self.clipangle;
        }
        tspan = self.clipangle.wrapping_sub(angle2);
        if tspan > 2u32.wrapping_mul(self.clipangle) {
            tspan = tspan.wrapping_sub(2u32.wrapping_mul(self.clipangle));
            if tspan >= span {
                return false;
            }
            angle2 = 0u32.wrapping_sub(self.clipangle);
            right_clipped = true;
        }
        let i1 = ((angle1.wrapping_add(ANG90)) >> ANGLETOFINESHIFT) as usize;
        let i2 = ((angle2.wrapping_add(ANG90)) >> ANGLETOFINESHIFT) as usize;
        let sx1 = self.viewangletox[i1.min(self.viewangletox.len() - 1)];
        let mut sx2 = self.viewangletox[i2.min(self.viewangletox.len() - 1)];
        if right_clipped {
            // At clipped right edges `viewangletox` rounding can land one
            // pixel short of `viewwidth` (especially at >320px view widths),
            // which left the rightmost column(s) black.
            sx2 = self.viewwidth;
        }
        if sx1 == sx2 {
            return false;
        }
        let sx2 = sx2 - 1;
        // Check whether [sx1, sx2] is entirely inside a solid clip range.
        for seg in &self.solidsegs {
            if sx2 < seg.first {
                break;
            }
            if sx1 >= seg.first && sx2 <= seg.last {
                return false;
            }
            if sx1 <= seg.last && sx2 >= seg.first {
                // Partially visible unless clipped after split; perform full check.
            }
        }
        let visible = self.visible_parts(sx1, sx2);
        !visible.is_empty()
    }

    fn visible_parts(&self, first: i32, last: i32) -> Vec<(i32, i32)> {
        let mut out = Vec::new();
        if first > last {
            return out;
        }
        let mut cur = first;
        for seg in &self.solidsegs {
            if seg.last < cur {
                continue;
            }
            if seg.first > last {
                break;
            }
            if seg.first > cur {
                out.push((cur, (seg.first - 1).min(last)));
            }
            if seg.last >= cur {
                cur = seg.last.wrapping_add(1);
            }
            if cur > last {
                break;
            }
        }
        if cur <= last {
            out.push((cur, last));
        }
        out
    }

    fn add_solid_range(&mut self, first: i32, last: i32) {
        let mut merged = ClipRange { first, last };
        let mut out = Vec::with_capacity(self.solidsegs.len() + 1);
        let mut inserted = false;
        for seg in &self.solidsegs {
            if seg.last < merged.first.wrapping_sub(1) {
                out.push(seg.clone());
            } else if merged.last < seg.first.wrapping_sub(1) {
                if !inserted {
                    out.push(merged.clone());
                    inserted = true;
                }
                out.push(seg.clone());
            } else {
                merged.first = merged.first.min(seg.first);
                merged.last = merged.last.max(seg.last);
            }
        }
        if !inserted {
            out.push(merged);
        }
        self.solidsegs = out;
    }

    fn clip_solid_wall_segment(&mut self, state: &GameState, level: &Level, first: i32, last: i32) {
        let parts = self.visible_parts(first, last);
        for (a, b) in parts {
            self.store_wall_range(state, level, a, b);
        }
        self.add_solid_range(first, last);
    }

    fn clip_pass_wall_segment(&mut self, state: &GameState, level: &Level, first: i32, last: i32) {
        let parts = self.visible_parts(first, last);
        for (a, b) in parts {
            self.store_wall_range(state, level, a, b);
        }
    }

    fn subsector(&mut self, state: &GameState, level: &Level, num: usize) {
        let Some(sub) = level.subsectors.get(num) else {
            return;
        };
        self.frontsector = sub.sector;
        let front = &level.sectors[sub.sector.index()];
        let floor_height = self.sector_floor_height(level, sub.sector);
        let ceiling_height = self.sector_ceiling_height(level, sub.sector);
        if floor_height < self.viewz {
            self.floorplane =
                self.find_plane(floor_height, front.floor_pic, front.light_level as i32);
        } else {
            self.floorplane = None;
        }
        if ceiling_height > self.viewz || front.ceiling_pic == self.sky_flat {
            self.ceilingplane =
                self.find_plane(ceiling_height, front.ceiling_pic, front.light_level as i32);
        } else {
            self.ceilingplane = None;
        }
        self.add_sprites(state, level, sub.sector);
        let count = sub.num_lines as i32;
        let first = sub.first_line as usize;
        for i in 0..count as usize {
            let seg_idx = first + i;
            if seg_idx < level.segs.len() {
                self.add_line(state, level, SegId(seg_idx));
            }
        }
    }

    fn add_line(&mut self, state: &GameState, level: &Level, line_id: SegId) {
        let line = &level.segs[line_id.index()];
        self.curline = line_id;
        let v1 = level.vertices[line.v1.index()];
        let v2 = level.vertices[line.v2.index()];
        let mut angle1 = point_to_angle(self.viewx, self.viewy, v1.x, v1.y);
        let mut angle2 = point_to_angle(self.viewx, self.viewy, v2.x, v2.y);
        let span = angle1.wrapping_sub(angle2);
        if span >= ANG180 {
            return;
        }
        self.rw_angle1 = angle1;
        angle1 = angle1.wrapping_sub(self.viewangle);
        angle2 = angle2.wrapping_sub(self.viewangle);
        let mut right_clipped = false;
        let mut tspan = angle1.wrapping_add(self.clipangle);
        if tspan > 2u32.wrapping_mul(self.clipangle) {
            tspan = tspan.wrapping_sub(2u32.wrapping_mul(self.clipangle));
            if tspan >= span {
                return;
            }
            angle1 = self.clipangle;
        }
        tspan = self.clipangle.wrapping_sub(angle2);
        if tspan > 2u32.wrapping_mul(self.clipangle) {
            tspan = tspan.wrapping_sub(2u32.wrapping_mul(self.clipangle));
            if tspan >= span {
                return;
            }
            angle2 = 0u32.wrapping_sub(self.clipangle);
            right_clipped = true;
        }
        let i1 = ((angle1.wrapping_add(ANG90)) >> ANGLETOFINESHIFT) as usize;
        let i2 = ((angle2.wrapping_add(ANG90)) >> ANGLETOFINESHIFT) as usize;
        let x1 = self.viewangletox[i1.min(self.viewangletox.len() - 1)];
        let mut x2 = self.viewangletox[i2.min(self.viewangletox.len() - 1)];
        if right_clipped {
            x2 = self.viewwidth;
        }
        if x1 == x2 {
            return;
        }
        let front_id = line.front_sector;
        let front = &level.sectors[front_id.index()];
        let front_floor = self.sector_floor_height(level, front_id);
        let front_ceiling = self.sector_ceiling_height(level, front_id);
        let Some(back_id) = line.back_sector else {
            self.clip_solid_wall_segment(state, level, x1, x2 - 1);
            return;
        };
        let back = &level.sectors[back_id.index()];
        let back_floor = self.sector_floor_height(level, back_id);
        let back_ceiling = self.sector_ceiling_height(level, back_id);
        if back_ceiling <= front_floor || back_floor >= front_ceiling {
            self.clip_solid_wall_segment(state, level, x1, x2 - 1);
            return;
        }
        if back_ceiling != front_ceiling || back_floor != front_floor {
            self.clip_pass_wall_segment(state, level, x1, x2 - 1);
            return;
        }
        let side = &level.sides[line.side_def.index()];
        if back.ceiling_pic == front.ceiling_pic
            && back.floor_pic == front.floor_pic
            && back.light_level == front.light_level
            && side.mid_texture == 0
        {
            return;
        }
        self.clip_pass_wall_segment(state, level, x1, x2 - 1);
    }
}

impl Renderer {
    fn find_plane(
        &mut self,
        mut height: Fixed,
        picnum: usize,
        mut lightlevel: i32,
    ) -> Option<usize> {
        if picnum == self.sky_flat {
            height = 0;
            lightlevel = 0;
        }
        for (i, pl) in self.visplanes.iter().enumerate() {
            if pl.height == height && pl.picnum == picnum && pl.lightlevel == lightlevel {
                return Some(i);
            }
        }
        if self.visplanes.len() >= MAXVISPLANES {
            return None;
        }
        let len = self.viewwidth.max(0) as usize + 2;
        let mut top = vec![PLANE_UNSET; len];
        top[0] = PLANE_UNSET;
        let pl = VisPlane {
            height,
            picnum,
            lightlevel,
            minx: self.viewwidth.max(0),
            maxx: -1,
            top,
            bottom: vec![0; len],
        };
        self.visplanes.push(pl);
        Some(self.visplanes.len() - 1)
    }

    fn check_plane(&mut self, pl_idx: usize, start: i32, stop: i32) -> Option<usize> {
        let (minx, maxx) = {
            let pl = self.visplanes.get(pl_idx)?;
            (pl.minx, pl.maxx)
        };
        let (intrl, unionl) = if start < minx {
            (minx, start)
        } else {
            (start, minx)
        };
        let (intrh, unionh) = if stop > maxx {
            (maxx, stop)
        } else {
            (stop, maxx)
        };
        let mut clear = true;
        for x in intrl..=intrh {
            let Some(idx) = x.checked_add(1) else {
                clear = false;
                break;
            };
            if idx < 0 {
                continue;
            }
            if self.visplanes[pl_idx]
                .top
                .get(idx as usize)
                .copied()
                .unwrap_or(PLANE_UNSET)
                != PLANE_UNSET
            {
                clear = false;
                break;
            }
        }
        if clear {
            let pl = &mut self.visplanes[pl_idx];
            pl.minx = unionl;
            pl.maxx = unionh;
            return Some(pl_idx);
        }
        if self.visplanes.len() >= MAXVISPLANES {
            return None;
        }
        let (height, picnum, lightlevel) = {
            let pl = &self.visplanes[pl_idx];
            (pl.height, pl.picnum, pl.lightlevel)
        };
        let len = self.viewwidth.max(0) as usize + 2;
        self.visplanes.push(VisPlane {
            height,
            picnum,
            lightlevel,
            minx: start,
            maxx: stop,
            top: vec![PLANE_UNSET; len],
            bottom: vec![0; len],
        });
        Some(self.visplanes.len() - 1)
    }

    fn set_plane_span(&mut self, pl_idx: usize, x: i32, top: i32, bottom: i32) {
        let Some(idx) = x.checked_add(1) else {
            return;
        };
        if idx < 0 {
            return;
        }
        let idx = idx as usize;
        if let Some(pl) = self.visplanes.get_mut(pl_idx)
            && idx < pl.top.len()
        {
            pl.top[idx] = top as i16;
            pl.bottom[idx] = bottom as i16;
        }
    }

    fn current_colormap(&self, fixed: Option<usize>, row: Option<usize>, index: usize) -> usize {
        if let Some(fc) = fixed {
            fc
        } else {
            let r = row.unwrap_or(0);
            self.scalelight[r.min(LIGHTLEVELS - 1)][index.min(MAXLIGHTSCALE - 1)]
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_wall_column(
        &mut self,
        x: i32,
        yl: i32,
        yh: i32,
        texturemid: Fixed,
        tex: usize,
        texcol: i32,
        iscale: Fixed,
        cmap_idx: usize,
    ) {
        if tex == 0 || tex >= self.textures.len() {
            return;
        }
        let mask = self.texture_width_mask[tex];
        let col = ((texcol & mask as i32) as usize)
            .min(self.textures[tex].columns.len().saturating_sub(1));
        if self.textures[tex].columns.is_empty() {
            return;
        }
        let sources = &self.textures[tex].columns[col];
        let max_cmap = self.colormaps.len() / 256;
        let cmap_start = cmap_idx.min(max_cmap.saturating_sub(1)) * 256;
        let colormap = &self.colormaps[cmap_start..cmap_start + 256];
        let x_scale = self.detail_x_scale();
        draw_column(
            &mut self.screen,
            self.viewwindowx,
            self.viewwindowy,
            x,
            x_scale,
            yl,
            yh,
            iscale,
            texturemid,
            self.centery,
            colormap,
            sources,
        );
    }

    fn store_wall_range(&mut self, state: &GameState, level: &Level, start: i32, stop: i32) {
        let _ = state;
        if self.drawsegs.len() >= MAXDRAWSEGS {
            return;
        }
        if start >= self.viewwidth || start > stop {
            return;
        }
        let seg_idx = self.curline.index();
        let line = &level.segs[seg_idx];
        let linedef_index = line.line_def.index();
        if let Some(m) = self.mapped_lines.get_mut(linedef_index) {
            *m = true;
        }
        let side = &level.sides[line.side_def.index()];
        let linedef = &level.lines[line.line_def.index()];
        let front_id = line.front_sector;
        let front = &level.sectors[front_id.index()];
        let back_opt = line.back_sector.map(|id| &level.sectors[id.index()]);
        let front_floor = self.sector_floor_height(level, front_id);
        let front_ceiling = self.sector_ceiling_height(level, front_id);
        let back_heights = line.back_sector.map(|id| {
            (
                self.sector_floor_height(level, id),
                self.sector_ceiling_height(level, id),
            )
        });
        let v1 = level.vertices[line.v1.index()];

        // mark segment visible for automap (renderer-local bitmask is in UI).
        self.rw_normalangle = line.angle.wrapping_add(ANG90);
        let mut offsetangle =
            (self.rw_normalangle.wrapping_sub(self.rw_angle1) as i32).wrapping_abs() as u32;
        if offsetangle > ANG90 {
            offsetangle = ANG90;
        }
        let distangle = ANG90.wrapping_sub(offsetangle);
        let hyp = point_to_dist(self.viewx, self.viewy, v1.x, v1.y);
        let sineval = FINESINE[(distangle >> ANGLETOFINESHIFT) as usize];
        self.rw_distance = fixed_mul(hyp, sineval);

        let x1 = start;
        let x2 = stop;
        self.rw_x = x1;
        self.rw_stopx = x2 + 1;
        let rw_scale = fixed_scale_from_angle_precise(
            self.viewangle
                .wrapping_add(self.xtoviewangle[start as usize]),
            self.viewangle,
            self.rw_normalangle,
            self.rw_distance,
            self.projection,
            self.detailshift,
            self.scale_x,
            self.precise_trig,
        );
        self.rw_scale = rw_scale;
        let mut ds = DrawSeg {
            curline: self.curline,
            x1,
            x2,
            scale1: rw_scale,
            scale2: rw_scale,
            scalestep: 0,
            silhouette: SIL_NONE,
            bsilheight: i32::MAX,
            tsilheight: i32::MIN,
            spr_top_clip: ClipValues::None,
            spr_bottom_clip: ClipValues::None,
            masked_texture_col: None,
        };
        if stop > start {
            ds.scale2 = fixed_scale_from_angle_precise(
                self.viewangle
                    .wrapping_add(self.xtoviewangle[stop as usize]),
                self.viewangle,
                self.rw_normalangle,
                self.rw_distance,
                self.projection,
                self.detailshift,
                self.scale_x,
                self.precise_trig,
            );
            ds.scalestep = (ds.scale2 - rw_scale) / (stop - start);
            self.rw_scalestep = ds.scalestep;
        } else {
            ds.scale2 = ds.scale1;
            self.rw_scalestep = 0;
        }
        self.rw_scale = rw_scale;

        self.worldtop = front_ceiling.wrapping_sub(self.viewz);
        self.worldbottom = front_floor.wrapping_sub(self.viewz);
        self.toptexture = 0;
        self.bottomtexture = 0;
        self.midtexture = 0;
        self.maskedtexture = false;
        self.maskedtexturecol = None;
        self.markfloor = false;
        self.markceiling = false;

        if let Some(back) = back_opt {
            let (back_floor, back_ceiling) = back_heights.unwrap_or((front_floor, front_ceiling));
            if front_floor > back_floor {
                ds.silhouette = SIL_BOTTOM;
                ds.bsilheight = front_floor;
            } else if back_floor > self.viewz {
                ds.silhouette = SIL_BOTTOM;
                ds.bsilheight = i32::MAX;
            }
            if front_ceiling < back_ceiling {
                ds.silhouette |= SIL_TOP;
                ds.tsilheight = front_ceiling;
            } else if back_ceiling < self.viewz {
                ds.silhouette |= SIL_TOP;
                ds.tsilheight = i32::MIN;
            }
            if back_ceiling <= front_floor {
                ds.spr_bottom_clip = ClipValues::NegOne;
                ds.bsilheight = i32::MAX;
                ds.silhouette |= SIL_BOTTOM;
            }
            if back_floor >= front_ceiling {
                ds.spr_top_clip = ClipValues::ScreenHeight;
                ds.tsilheight = i32::MIN;
                ds.silhouette |= SIL_TOP;
            }
            self.worldhigh = back_ceiling.wrapping_sub(self.viewz);
            self.worldlow = back_floor.wrapping_sub(self.viewz);
            if front.ceiling_pic == self.sky_flat && back.ceiling_pic == self.sky_flat {
                self.worldtop = self.worldhigh;
            }
            self.markfloor = self.worldlow != self.worldbottom
                || back.floor_pic != front.floor_pic
                || back.light_level != front.light_level;
            self.markceiling = self.worldhigh != self.worldtop
                || back.ceiling_pic != front.ceiling_pic
                || back.light_level != front.light_level;
            if back_ceiling <= front_floor || back_floor >= front_ceiling {
                self.markceiling = true;
                self.markfloor = true;
            }
            if self.worldhigh < self.worldtop {
                self.toptexture = *self
                    .texture_translation
                    .get(side.top_texture)
                    .unwrap_or(&side.top_texture);
                if linedef.flags & crate::level::ML_DONTPEGTOP != 0 {
                    self.rw_toptexturemid = self.worldtop;
                } else {
                    let vtop = back_ceiling.wrapping_add(self.texture_height[side.top_texture]);
                    self.rw_toptexturemid = vtop.wrapping_sub(self.viewz);
                }
            }
            if self.worldlow > self.worldbottom {
                self.bottomtexture = *self
                    .texture_translation
                    .get(side.bottom_texture)
                    .unwrap_or(&side.bottom_texture);
                if linedef.flags & crate::level::ML_DONTPEGBOTTOM != 0 {
                    self.rw_bottomtexturemid = self.worldtop;
                } else {
                    self.rw_bottomtexturemid = self.worldlow;
                }
            }
            self.rw_toptexturemid = self.rw_toptexturemid.wrapping_add(side.row_offset);
            self.rw_bottomtexturemid = self.rw_bottomtexturemid.wrapping_add(side.row_offset);
            if side.mid_texture != 0 {
                self.maskedtexture = true;
                let mut cols = vec![i16::MAX; (self.viewwidth as usize).max(1)];
                cols.resize(self.viewwidth as usize, i16::MAX);
                self.maskedtexturecol = Some(cols);
            }
        } else {
            self.midtexture = *self
                .texture_translation
                .get(side.mid_texture)
                .unwrap_or(&side.mid_texture);
            self.markfloor = true;
            self.markceiling = true;
            if linedef.flags & crate::level::ML_DONTPEGBOTTOM != 0 {
                let vtop = front_floor.wrapping_add(self.texture_height[side.mid_texture]);
                self.rw_midtexturemid = vtop.wrapping_sub(self.viewz);
            } else {
                self.rw_midtexturemid = self.worldtop;
            }
            self.rw_midtexturemid = self.rw_midtexturemid.wrapping_add(side.row_offset);
            ds.silhouette = SIL_BOTH;
            ds.spr_top_clip = ClipValues::ScreenHeight;
            ds.spr_bottom_clip = ClipValues::NegOne;
            ds.bsilheight = i32::MAX;
            ds.tsilheight = i32::MIN;
        }

        self.segtextured = self.midtexture != 0
            || self.toptexture != 0
            || self.bottomtexture != 0
            || self.maskedtexture;
        if self.segtextured {
            let mut oa = self.rw_normalangle.wrapping_sub(self.rw_angle1);
            if oa > ANG180 {
                oa = 0u32.wrapping_sub(oa);
            }
            if oa > ANG90 {
                oa = ANG90;
            }
            let sineval = FINESINE[(oa >> ANGLETOFINESHIFT) as usize];
            self.rw_offset = fixed_mul(hyp, sineval);
            if self.rw_normalangle.wrapping_sub(self.rw_angle1) < ANG180 {
                self.rw_offset = self.rw_offset.wrapping_neg();
            }
            self.rw_offset = self
                .rw_offset
                .wrapping_add(side.texture_offset)
                .wrapping_add(line.offset);
            self.rw_centerangle = ANG90
                .wrapping_add(self.viewangle)
                .wrapping_sub(self.rw_normalangle);
            if self.fixedcolormap.is_none() {
                let mut lightnum = (front.light_level as i32 >> LIGHTSEGSHIFT) + self.extralight;
                if v1.y == level.vertices[line.v2.index()].y {
                    lightnum -= 1;
                } else if v1.x == level.vertices[line.v2.index()].x {
                    lightnum += 1;
                }
                self.walllights = Some(if lightnum < 0 {
                    0
                } else if lightnum >= LIGHTLEVELS as i32 {
                    LIGHTLEVELS - 1
                } else {
                    lightnum as usize
                });
            }
        }
        if front_floor >= self.viewz {
            self.markfloor = false;
        }
        if front_ceiling <= self.viewz && front.ceiling_pic != self.sky_flat {
            self.markceiling = false;
        }

        let vscale = fixed_mul(self.rw_scale, self.vertical_ratio);
        let vscalestep = fixed_mul(self.rw_scalestep, self.vertical_ratio);
        self.worldtop >>= 4;
        self.worldbottom >>= 4;
        self.topstep = -fixed_mul(vscalestep, self.worldtop);
        self.topfrac = (self.centeryfrac >> 4) - fixed_mul(self.worldtop, vscale);
        self.bottomstep = -fixed_mul(vscalestep, self.worldbottom);
        self.bottomfrac = (self.centeryfrac >> 4) - fixed_mul(self.worldbottom, vscale);
        if back_opt.is_some() {
            self.worldhigh >>= 4;
            self.worldlow >>= 4;
            if self.worldhigh < self.worldtop {
                self.pixhigh = (self.centeryfrac >> 4) - fixed_mul(self.worldhigh, vscale);
                self.pixhighstep = -fixed_mul(vscalestep, self.worldhigh);
            }
            if self.worldlow > self.worldbottom {
                self.pixlow = (self.centeryfrac >> 4) - fixed_mul(self.worldlow, vscale);
                self.pixlowstep = -fixed_mul(vscalestep, self.worldlow);
            }
        }

        if self.markceiling
            && let Some(cp) = self.ceilingplane
        {
            self.ceilingplane = self.check_plane(cp, self.rw_x, self.rw_stopx - 1);
        }
        if self.markfloor
            && let Some(fp) = self.floorplane
        {
            self.floorplane = self.check_plane(fp, self.rw_x, self.rw_stopx - 1);
        }
        self.render_seg_loop(level);

        if ((ds.silhouette & SIL_TOP) != 0 || self.maskedtexture)
            && matches!(ds.spr_top_clip, ClipValues::None)
        {
            let mut data = vec![0i16; self.viewwidth as usize];
            let len = (self.rw_stopx - start).max(0) as usize;
            let start_u = start.max(0) as usize;
            for i in 0..len {
                let x = start_u + i;
                if x < data.len() && x < self.ceilingclip.len() {
                    data[x] = self.ceilingclip[x];
                }
            }
            ds.spr_top_clip = ClipValues::Data(data);
        }
        if ((ds.silhouette & SIL_BOTTOM) != 0 || self.maskedtexture)
            && matches!(ds.spr_bottom_clip, ClipValues::None)
        {
            let mut data = vec![0i16; self.viewwidth as usize];
            let len = (self.rw_stopx - start).max(0) as usize;
            let start_u = start.max(0) as usize;
            for i in 0..len {
                let x = start_u + i;
                if x < data.len() && x < self.floorclip.len() {
                    data[x] = self.floorclip[x];
                }
            }
            ds.spr_bottom_clip = ClipValues::Data(data);
        }
        if self.maskedtexture && (ds.silhouette & SIL_TOP) == 0 {
            ds.silhouette |= SIL_TOP;
            ds.tsilheight = i32::MIN;
        }
        if self.maskedtexture && (ds.silhouette & SIL_BOTTOM) == 0 {
            ds.silhouette |= SIL_BOTTOM;
            ds.bsilheight = i32::MAX;
        }
        ds.masked_texture_col = self.maskedtexturecol.take();
        self.drawsegs.push(ds);
        let _ = state;
    }

    fn render_seg_loop(&mut self, level: &Level) {
        while self.rw_x < self.rw_stopx {
            let x = self.rw_x;
            let mut yl = self.topfrac.wrapping_add(HEIGHTUNIT - 1) >> HEIGHTBITS;
            if yl < self.ceilingclip[x as usize] as i32 + 1 {
                yl = self.ceilingclip[x as usize] as i32 + 1;
            }
            if self.markceiling {
                let top = self.ceilingclip[x as usize] as i32 + 1;
                let mut bottom = yl - 1;
                if bottom >= self.floorclip[x as usize] as i32 {
                    bottom = self.floorclip[x as usize] as i32 - 1;
                }
                if top <= bottom
                    && let Some(cp) = self.ceilingplane
                {
                    self.set_plane_span(cp, x, top, bottom);
                }
            }
            let mut yh = self.bottomfrac >> HEIGHTBITS;
            if yh >= self.floorclip[x as usize] as i32 {
                yh = self.floorclip[x as usize] as i32 - 1;
            }
            if self.markfloor {
                let mut top = yh + 1;
                let bottom = self.floorclip[x as usize] as i32 - 1;
                if top <= self.ceilingclip[x as usize] as i32 {
                    top = self.ceilingclip[x as usize] as i32 + 1;
                }
                if top <= bottom
                    && let Some(fp) = self.floorplane
                {
                    self.set_plane_span(fp, x, top, bottom);
                }
            }
            let mut texturecolumn = 0i32;
            let mut iscale = 0i32;
            let mut cmap_idx = 0usize;
            if self.segtextured {
                let angle = self
                    .rw_centerangle
                    .wrapping_add(self.xtoviewangle[x as usize]);
                let tangent = tangent_bam(angle, self.precise_trig);
                let tc = self
                    .rw_offset
                    .wrapping_sub(fixed_mul(tangent, self.rw_distance))
                    >> FRACBITS;
                texturecolumn = tc;
                let mut index = (self.rw_scale >> LIGHTSCALESHIFT) as usize;
                if index >= MAXLIGHTSCALE {
                    index = MAXLIGHTSCALE - 1;
                }
                cmap_idx = self.current_colormap(self.fixedcolormap, self.walllights, index);
                let vscale = fixed_mul(self.rw_scale, self.vertical_ratio);
                iscale = (u32::MAX / (vscale.max(1) as u32)) as i32;
            }
            if self.midtexture != 0 {
                self.draw_wall_column(
                    x,
                    yl,
                    yh,
                    self.rw_midtexturemid,
                    self.midtexture,
                    texturecolumn,
                    iscale,
                    cmap_idx,
                );
                self.ceilingclip[x as usize] = self.viewheight as i16;
                self.floorclip[x as usize] = -1;
            } else {
                if self.toptexture != 0 {
                    let mut mid = self.pixhigh >> HEIGHTBITS;
                    self.pixhigh = self.pixhigh.wrapping_add(self.pixhighstep);
                    if mid >= self.floorclip[x as usize] as i32 {
                        mid = self.floorclip[x as usize] as i32 - 1;
                    }
                    let top_tex = self.toptexture;
                    let top_mid = self.rw_toptexturemid;
                    if mid >= yl {
                        self.draw_wall_column(
                            x,
                            yl,
                            mid,
                            top_mid,
                            top_tex,
                            texturecolumn,
                            iscale,
                            cmap_idx,
                        );
                        self.ceilingclip[x as usize] = mid as i16;
                    } else {
                        self.ceilingclip[x as usize] = (yl - 1) as i16;
                    }
                } else if self.markceiling {
                    self.ceilingclip[x as usize] = (yl - 1) as i16;
                }
                if self.bottomtexture != 0 {
                    let mut mid = (self.pixlow.wrapping_add(HEIGHTUNIT - 1)) >> HEIGHTBITS;
                    self.pixlow = self.pixlow.wrapping_add(self.pixlowstep);
                    if mid <= self.ceilingclip[x as usize] as i32 {
                        mid = self.ceilingclip[x as usize] as i32 + 1;
                    }
                    let bot_tex = self.bottomtexture;
                    let bot_mid = self.rw_bottomtexturemid;
                    if mid <= yh {
                        self.draw_wall_column(
                            x,
                            mid,
                            yh,
                            bot_mid,
                            bot_tex,
                            texturecolumn,
                            iscale,
                            cmap_idx,
                        );
                        self.floorclip[x as usize] = mid as i16;
                    } else {
                        self.floorclip[x as usize] = (yh + 1) as i16;
                    }
                } else if self.markfloor {
                    self.floorclip[x as usize] = (yh + 1) as i16;
                }
                if self.maskedtexture
                    && let Some(cols) = &mut self.maskedtexturecol
                    && (x as usize) < cols.len()
                {
                    cols[x as usize] = texturecolumn as i16;
                }
            }
            self.rw_scale = self.rw_scale.wrapping_add(self.rw_scalestep);
            self.rw_x += 1;
            self.topfrac = self.topfrac.wrapping_add(self.topstep);
            self.bottomfrac = self.bottomfrac.wrapping_add(self.bottomstep);
        }
        let _ = level;
    }
}

#[derive(Clone, Copy)]
enum MaskMode<'a> {
    Normal(usize),
    Fuzz,
    Translated(&'a [u8; 256]),
}

#[allow(clippy::too_many_arguments)]
fn draw_masked_column(
    screen: &mut Framebuffer,
    vx: i32,
    vy: i32,
    centery: i32,
    viewheight: i32,
    viewwidth: i32,
    x: i32,
    x_scale: i32,
    posts: &[Post],
    spryscale: Fixed,
    sprtopscreen: Fixed,
    basetexturemid: Fixed,
    iscale: Fixed,
    mode: MaskMode<'_>,
    colormaps: &[u8],
    clip_top: &ClipValues,
    clip_bottom: &ClipValues,
    fuzzpos: &mut usize,
) {
    for post in posts {
        let topdelta = post.top_delta;
        let topscreen = sprtopscreen.wrapping_add(spryscale.wrapping_mul(topdelta as i32));
        let bottomscreen = topscreen.wrapping_add(spryscale.wrapping_mul(post.length as i32));
        let mut yl = topscreen.wrapping_add(FRACUNIT - 1) >> FRACBITS;
        let mut yh = bottomscreen.wrapping_sub(1) >> FRACBITS;
        let xidx = x.max(0).min(viewwidth.saturating_sub(1)) as usize;
        let bottom = clip_bottom.get(viewheight, xidx) as i32;
        let top = clip_top.get(viewheight, xidx) as i32;
        if yh >= bottom {
            yh = bottom - 1;
        }
        if yl <= top {
            yl = top + 1;
        }
        if yl <= yh {
            let texturemid = basetexturemid.wrapping_sub((topdelta as i32) << FRACBITS);
            match mode {
                MaskMode::Normal(cmap_idx) => {
                    let max_cmap = colormaps.len() / 256;
                    let start = cmap_idx.min(max_cmap.saturating_sub(1)) * 256;
                    let colormap = &colormaps[start..start + 256];
                    draw_column(
                        screen, vx, vy, x, x_scale, yl, yh, iscale, texturemid, centery, colormap,
                        &post.raw,
                    );
                }
                MaskMode::Fuzz => {
                    draw_fuzz_column(
                        screen, vx, vy, x, x_scale, yl, yh, iscale, texturemid, centery, colormaps,
                        viewheight, fuzzpos,
                    );
                }
                MaskMode::Translated(table) => {
                    let start = 0;
                    let colormap = &colormaps[start..start + 256];
                    draw_translated_column(
                        screen, vx, vy, x, x_scale, yl, yh, iscale, texturemid, centery, colormap,
                        &post.raw, table,
                    );
                }
            }
        }
    }
}

impl Renderer {
    fn draw_planes(&mut self, _level: &Level) {
        let planes = std::mem::take(&mut self.visplanes);
        for mut pl in planes {
            if self.viewwidth <= 0 || pl.minx > pl.maxx {
                continue;
            }
            if pl.minx < 0 {
                pl.minx = 0;
            }
            if pl.maxx >= self.viewwidth {
                pl.maxx = self.viewwidth - 1;
            }
            if pl.minx > pl.maxx {
                continue;
            }
            if pl.picnum == self.sky_flat {
                let cmap_start = 0;
                let colormap = &self.colormaps[cmap_start..cmap_start + 256];
                let iscale = self.pspriteiscale_v >> self.detailshift;
                for x in pl.minx..=pl.maxx {
                    let idx = (x + 1) as usize;
                    let yl = pl.top.get(idx).copied().unwrap_or(PLANE_UNSET) as i32;
                    let yh = pl.bottom.get(idx).copied().unwrap_or(0) as i32;
                    if yl <= yh {
                        let angle = (self.viewangle.wrapping_add(self.xtoviewangle[x as usize])
                            >> 22) as i32;
                        if self.sky_texture < self.textures.len() {
                            let mask = self.texture_width_mask[self.sky_texture];
                            let col = (angle & mask as i32) as usize;
                            if col < self.textures[self.sky_texture].columns.len() {
                                let sources = &self.textures[self.sky_texture].columns[col];
                                let _ = colormap;
                                let x_scale = self.detail_x_scale();
                                draw_column(
                                    &mut self.screen,
                                    self.viewwindowx,
                                    self.viewwindowy,
                                    x,
                                    x_scale,
                                    yl,
                                    yh,
                                    iscale,
                                    self.sky_texturemid,
                                    self.centery,
                                    &self.colormaps[0..256],
                                    sources,
                                );
                            }
                        }
                    }
                }
                continue;
            }
            let flat_idx = *self.flat_translation.get(pl.picnum).unwrap_or(&pl.picnum);
            let flat = self
                .flats
                .get(flat_idx)
                .cloned()
                .unwrap_or_else(|| vec![0; 4096]);
            self.planeheight = abs_i32(pl.height.wrapping_sub(self.viewz));
            let mut light = (pl.lightlevel >> LIGHTSEGSHIFT) + self.extralight;
            if light >= LIGHTLEVELS as i32 {
                light = LIGHTLEVELS as i32 - 1;
            }
            if light < 0 {
                light = 0;
            }
            let planezlight = self.zlight[light as usize];
            let max_idx = (pl.maxx + 1 + 1) as usize;
            let min_idx = (pl.minx).max(0) as usize;
            if max_idx < pl.top.len() {
                pl.top[max_idx] = PLANE_UNSET;
            }
            // Shifted by +1 to represent the C `top[minx - 1]` boundary
            // (including the virtual x = -1 column when minx == 0).
            if min_idx < pl.top.len() {
                pl.top[min_idx] = PLANE_UNSET;
            }
            let stop = pl.maxx + 1;
            for x in pl.minx..=stop {
                let t1 = pl
                    .top
                    .get((x - 1 + 1) as usize)
                    .copied()
                    .unwrap_or(PLANE_UNSET) as i32;
                let b1 = pl.bottom.get((x - 1 + 1) as usize).copied().unwrap_or(0) as i32;
                let t2 = pl.top.get((x + 1) as usize).copied().unwrap_or(PLANE_UNSET) as i32;
                let b2 = pl.bottom.get((x + 1) as usize).copied().unwrap_or(0) as i32;
                self.make_spans(&flat, &planezlight, x, t1, b1, t2, b2);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_spans(
        &mut self,
        flat: &[u8],
        planezlight: &[usize; MAXLIGHTZ],
        x: i32,
        mut t1: i32,
        mut b1: i32,
        mut t2: i32,
        mut b2: i32,
    ) {
        while t1 < t2 && t1 <= b1 {
            if t1 >= 0 && (t1 as usize) < self.spanstart.len() {
                let x1 = self.spanstart[t1 as usize];
                self.map_plane(flat, planezlight, t1, x1, x - 1);
            }
            t1 += 1;
        }
        while b1 > b2 && b1 >= t1 {
            if b1 >= 0 && (b1 as usize) < self.spanstart.len() {
                let x1 = self.spanstart[b1 as usize];
                self.map_plane(flat, planezlight, b1, x1, x - 1);
            }
            b1 -= 1;
        }
        while t2 < t1 && t2 <= b2 {
            if t2 >= 0 && (t2 as usize) < self.spanstart.len() {
                self.spanstart[t2 as usize] = x;
            }
            t2 += 1;
        }
        while b2 > b1 && b2 >= t2 {
            if b2 >= 0 && (b2 as usize) < self.spanstart.len() {
                self.spanstart[b2 as usize] = x;
            }
            b2 -= 1;
        }
    }

    fn map_plane(
        &mut self,
        flat: &[u8],
        planezlight: &[usize; MAXLIGHTZ],
        y: i32,
        x1: i32,
        x2: i32,
    ) {
        if x2 < x1 || x1 < 0 || x2 >= self.viewwidth || y < 0 || y as usize >= self.yslope.len() {
            return;
        }
        let yu = y as usize;
        let yslope = if self.pitch_shift == 0 {
            self.yslope[yu]
        } else {
            // Vertical mouselook shear: the horizon moved by pitch_shift, so
            // each screen row's distance is based on its offset from the
            // shifted view centre.
            let dy = ((y - self.centery) << FRACBITS).wrapping_add(FRACUNIT / 2);
            let dy = abs_i32(dy);
            fixed_div(self.vertical_focal, dy)
        };
        let (distance, xstep, ystep) = if self.planeheight != self.cachedheight[yu] {
            let distance = fixed_mul(self.planeheight, yslope);
            self.cachedheight[yu] = self.planeheight;
            self.cacheddistance[yu] = distance;
            let (xs, ys) = self.plane_steps(distance);
            self.cachedxstep[yu] = xs;
            self.cachedystep[yu] = ys;
            (distance, xs, ys)
        } else {
            (
                self.cacheddistance[yu],
                self.cachedxstep[yu],
                self.cachedystep[yu],
            )
        };
        let length = fixed_mul(distance, self.distscale[x1 as usize]);
        let angle_bam = self.viewangle.wrapping_add(self.xtoviewangle[x1 as usize]);
        let (cos, sin) = if self.precise_trig {
            (cosine_bam(angle_bam, true), sine_bam(angle_bam, true))
        } else {
            let angle = (angle_bam >> ANGLETOFINESHIFT) as usize;
            (fine_cosine(angle), fine_sine(angle))
        };
        let xfrac = self.viewx.wrapping_add(fixed_mul(cos, length));
        let yfrac = self
            .viewy
            .wrapping_neg()
            .wrapping_sub(fixed_mul(sin, length));
        let cmap_idx = if let Some(fc) = self.fixedcolormap {
            fc
        } else {
            let mut index = (distance >> LIGHTZSHIFT) as usize;
            if index >= MAXLIGHTZ {
                index = MAXLIGHTZ - 1;
            }
            planezlight[index]
        };
        let max_cmap = self.colormaps.len() / 256;
        let cmap_start = cmap_idx.min(max_cmap.saturating_sub(1)) * 256;
        let colormap = &self.colormaps[cmap_start..cmap_start + 256];
        if self.detailshift == 0 {
            draw_span(
                &mut self.screen,
                self.viewwindowx,
                self.viewwindowy,
                x1,
                x2,
                y,
                xfrac,
                yfrac,
                xstep,
                ystep,
                colormap,
                flat,
            );
        } else {
            let x_scale = self.detail_x_scale();
            draw_span_low(
                &mut self.screen,
                self.viewwindowx,
                self.viewwindowy,
                x1,
                x2,
                y,
                x_scale,
                xfrac,
                yfrac,
                xstep,
                ystep,
                colormap,
                flat,
            );
        }
    }

    fn add_sprites(&mut self, state: &GameState, level: &Level, sector_id: SectorId) {
        let seen = self
            .sectors_seen
            .insert(sector_id.index(), self.render_valid_count)
            == Some(self.render_valid_count);
        if seen {
            return;
        }
        let sec = &level.sectors[sector_id.index()];
        let mut lightnum = (sec.light_level as i32 >> LIGHTSEGSHIFT) + self.extralight;
        if lightnum < 0 {
            lightnum = 0;
        } else if lightnum >= LIGHTLEVELS as i32 {
            lightnum = LIGHTLEVELS as i32 - 1;
        }
        self.spritelights = Some(lightnum as usize);
        let viewplayer_mo = state
            .players
            .get(self.viewplayer)
            .and_then(|player| player.mo);
        for &thing_id in &sec.thing_list {
            // The viewing player's own mobj is the camera in normal rendering
            // (and culled by tz < MINZ). With camera interpolation the view
            // trails the current tic's mobj position, which could otherwise
            // project the player's own sprite right in front of the camera.
            if viewplayer_mo == Some(thing_id) {
                continue;
            }
            let thing = &state.mobjs[thing_id.index()];
            if thing.removed {
                continue;
            }
            self.project_sprite(level, thing, thing_id);
        }
    }

    fn project_sprite(&mut self, level: &Level, thing: &Mobj, _thing_id: crate::ids::MobjId) {
        let _ = level;
        let tr_x = thing.x.wrapping_sub(self.viewx);
        let tr_y = thing.y.wrapping_sub(self.viewy);
        let gxt = fixed_mul(tr_x, self.viewcos);
        let gyt = fixed_mul(tr_y, self.viewsin).wrapping_neg();
        let tz = gxt.wrapping_sub(gyt);
        if tz < MINZ {
            return;
        }
        let xscale = fixed_div(self.projection, tz);
        let gxt = fixed_mul(tr_x, self.viewsin).wrapping_neg();
        let gyt = fixed_mul(tr_y, self.viewcos);
        let mut tx = gyt.wrapping_add(gxt).wrapping_neg();
        if abs_i32(tx) > (tz << 2) {
            return;
        }
        let Some(sprdef) = self.sprites.get(thing.sprite) else {
            return;
        };
        let frame_idx = (thing.frame & FF_FRAMEMASK) as usize;
        let Some(sprframe) = sprdef.frames.get(frame_idx) else {
            return;
        };
        let (lump, flip) = if sprframe.rotate {
            let ang = point_to_angle(self.viewx, self.viewy, thing.x, thing.y);
            let rot = ang
                .wrapping_sub(thing.angle)
                .wrapping_add(((ANG45 / 2) as u64 * 9) as u32)
                >> 29;
            let r = (rot & 7) as usize;
            (sprframe.lump[r], sprframe.flip[r])
        } else {
            (sprframe.lump[0], sprframe.flip[0])
        };
        if lump < 0 {
            return;
        }
        let lump = lump as usize;
        let Some(meta) = self.sprite_meta.get(lump).copied().flatten() else {
            return;
        };
        tx = tx.wrapping_sub(meta.left_offset);
        let x1 = self.centerxfrac.wrapping_add(fixed_mul(tx, xscale)) >> FRACBITS;
        if x1 > self.viewwidth {
            return;
        }
        tx = tx.wrapping_add(meta.width);
        let x2 = (self.centerxfrac.wrapping_add(fixed_mul(tx, xscale)) >> FRACBITS).wrapping_sub(1);
        if x2 < 0 {
            return;
        }
        if self.vissprites.len() >= MAXVISSPRITES {
            return;
        }
        let scale_h = xscale << self.detailshift;
        let scale_v = fixed_mul(scale_h, self.vertical_ratio);
        let iscale = fixed_div(FRACUNIT, xscale);
        let viscale =
            fixed_div(FRACUNIT, fixed_mul(xscale, self.vertical_ratio).max(1)) >> self.detailshift;
        let mut vis = VisSprite {
            x1: x1.max(0),
            x2: x2.min(self.viewwidth - 1),
            gx: thing.x,
            gy: thing.y,
            gz: thing.z,
            gzt: thing.z.wrapping_add(meta.top_offset),
            startfrac: if flip { meta.width.wrapping_sub(1) } else { 0 },
            scale: scale_h,
            vscale: scale_v,
            xiscale: 0,
            viscale,
            texturemid: 0,
            patch: lump,
            colormap: None,
            mobjflags: thing.flags,
        };
        vis.texturemid = vis.gzt.wrapping_sub(self.viewz);
        if flip {
            vis.xiscale = -iscale;
        } else {
            vis.xiscale = iscale;
        }
        if vis.x1 > x1 {
            vis.startfrac = vis
                .startfrac
                .wrapping_add(vis.xiscale.wrapping_mul(vis.x1 - x1));
        }
        if thing.flags & MF_SHADOW != 0 {
            vis.colormap = None;
        } else if let Some(fc) = self.fixedcolormap {
            vis.colormap = Some(fc);
        } else if thing.frame & FF_FULLBRIGHT != 0 {
            vis.colormap = Some(0);
        } else {
            let mut index = (xscale >> (LIGHTSCALESHIFT - self.detailshift as u32)) as usize;
            if index >= MAXLIGHTSCALE {
                index = MAXLIGHTSCALE - 1;
            }
            let row = self.spritelights.unwrap_or(0);
            vis.colormap = Some(self.scalelight[row][index]);
        }
        self.vissprites.push(vis);
    }

    fn ensure_sprite_patch(&mut self, lump: usize) {
        if lump >= self.sprite_patches.len() || self.sprite_patches[lump].is_some() {
            return;
        }
        let data = self
            .wad
            .read_lump(self.first_sprite_lump + lump)
            .unwrap_or(&[]);
        if let Ok(patch) = Patch::decode(data) {
            self.sprite_patches[lump] = Some(patch);
        }
    }

    fn draw_vis_sprite(
        &mut self,
        vis: &VisSprite,
        clip_top: &ClipValues,
        clip_bottom: &ClipValues,
    ) {
        let centery = self.centery;
        let centeryfrac = self.centeryfrac;
        self.draw_vis_sprite_at(vis, clip_top, clip_bottom, centery, centeryfrac);
    }

    /// Draw a sprite using an explicit vertical view center. World sprites use
    /// the pitched center; first-person weapon sprites pass the unpitched base
    /// center so mouselook pitches the world without lifting/dropping the gun.
    fn draw_vis_sprite_at(
        &mut self,
        vis: &VisSprite,
        clip_top: &ClipValues,
        clip_bottom: &ClipValues,
        centery: i32,
        centeryfrac: Fixed,
    ) {
        let lump = vis.patch;
        if lump >= self.sprite_patches.len() {
            return;
        }
        self.ensure_sprite_patch(lump);
        let Some(patch) = self.sprite_patches[lump].clone() else {
            return;
        };
        let spryscale = vis.vscale;
        let sprtopscreen = centeryfrac.wrapping_sub(fixed_mul(vis.texturemid, spryscale));
        let iscale = vis.viscale;
        let mut frac = vis.startfrac;
        let translation_idx = ((vis.mobjflags & MF_TRANSLATION) >> MF_TRANSSHIFT) as usize;
        let translation = if translation_idx > 0 && translation_idx <= 3 {
            Some(&self.translation_tables[translation_idx - 1])
        } else {
            None
        };
        for x in vis.x1..=vis.x2 {
            let texturecolumn = (frac >> FRACBITS) as usize;
            if let Some(posts) = patch.columns.get(texturecolumn) {
                let mode = if let Some(cm) = vis.colormap {
                    if let Some(tr) = translation {
                        MaskMode::Translated(tr)
                    } else {
                        MaskMode::Normal(cm)
                    }
                } else {
                    MaskMode::Fuzz
                };
                let x_scale = self.detail_x_scale();
                draw_masked_column(
                    &mut self.screen,
                    self.viewwindowx,
                    self.viewwindowy,
                    centery,
                    self.viewheight,
                    self.viewwidth,
                    x,
                    x_scale,
                    posts,
                    spryscale,
                    sprtopscreen,
                    vis.texturemid,
                    iscale,
                    mode,
                    &self.colormaps,
                    clip_top,
                    clip_bottom,
                    &mut self.fuzzpos,
                );
            }
            frac = frac.wrapping_add(vis.xiscale);
        }
    }

    fn render_masked_seg_range(&mut self, level: &Level, ds_idx: usize, x1: i32, x2: i32) {
        let Some(ds) = self.drawsegs.get(ds_idx).cloned() else {
            return;
        };
        let Some(mut cols) = self.drawsegs[ds_idx].masked_texture_col.take() else {
            return;
        };
        let line = &level.segs[ds.curline.index()];
        let side = &level.sides[line.side_def.index()];
        let linedef = &level.lines[line.line_def.index()];
        let front_id = line.front_sector;
        let front = &level.sectors[front_id.index()];
        let front_floor = self.sector_floor_height(level, front_id);
        let front_ceiling = self.sector_ceiling_height(level, front_id);
        let (back_floor, back_ceiling) = match line.back_sector {
            Some(back_id) => (
                self.sector_floor_height(level, back_id),
                self.sector_ceiling_height(level, back_id),
            ),
            None => (front_floor, front_ceiling),
        };
        let texnum = *self
            .texture_translation
            .get(side.mid_texture)
            .unwrap_or(&side.mid_texture);
        let mut lightnum = (front.light_level as i32 >> LIGHTSEGSHIFT) + self.extralight;
        let v1 = level.vertices[line.v1.index()];
        let v2 = level.vertices[line.v2.index()];
        if v1.y == v2.y {
            lightnum -= 1;
        } else if v1.x == v2.x {
            lightnum += 1;
        }
        let lightrow = if lightnum < 0 {
            0
        } else if lightnum >= LIGHTLEVELS as i32 {
            LIGHTLEVELS - 1
        } else {
            lightnum as usize
        };
        let spry_scalestep = ds.scalestep;
        let mut spryscale_h = ds
            .scale1
            .wrapping_add((x1 - ds.x1).wrapping_mul(spry_scalestep));
        let clip_top = ds.spr_top_clip.clone();
        let clip_bottom = ds.spr_bottom_clip.clone();
        let texture_height = self.texture_height.get(texnum).copied().unwrap_or(0);
        let mut texturemid = if linedef.flags & crate::level::ML_DONTPEGBOTTOM != 0 {
            let baseh = front_floor.max(back_floor);
            baseh.wrapping_add(texture_height)
        } else {
            front_ceiling.min(back_ceiling)
        };
        texturemid = texturemid
            .wrapping_sub(self.viewz)
            .wrapping_add(side.row_offset);
        for x in x1..=x2 {
            if x < 0 || (x as usize) >= cols.len() {
                spryscale_h = spryscale_h.wrapping_add(spry_scalestep);
                continue;
            }
            if cols[x as usize] != i16::MAX {
                let cmap_idx = if let Some(fc) = self.fixedcolormap {
                    fc
                } else {
                    let mut index = (spryscale_h >> LIGHTSCALESHIFT) as usize;
                    if index >= MAXLIGHTSCALE {
                        index = MAXLIGHTSCALE - 1;
                    }
                    self.scalelight[lightrow][index]
                };
                let spryscale = fixed_mul(spryscale_h, self.vertical_ratio);
                let sprtopscreen = self
                    .centeryfrac
                    .wrapping_sub(fixed_mul(texturemid, spryscale));
                let iscale = (u32::MAX / (spryscale.max(1) as u32)) as i32;
                let texcol = cols[x as usize] as i32;
                if texnum < self.textures.len()
                    && texnum != 0
                    && !self.textures[texnum].column_posts.is_empty()
                {
                    let mask = self.texture_width_mask[texnum];
                    let col = ((texcol & mask as i32) as usize)
                        .min(self.textures[texnum].column_posts.len().saturating_sub(1));
                    let posts = self.textures[texnum].column_posts[col].clone();
                    let x_scale = self.detail_x_scale();
                    draw_masked_column(
                        &mut self.screen,
                        self.viewwindowx,
                        self.viewwindowy,
                        self.centery,
                        self.viewheight,
                        self.viewwidth,
                        x,
                        x_scale,
                        &posts,
                        spryscale,
                        sprtopscreen,
                        texturemid,
                        iscale,
                        MaskMode::Normal(cmap_idx),
                        &self.colormaps,
                        &clip_top,
                        &clip_bottom,
                        &mut self.fuzzpos,
                    );
                }
                cols[x as usize] = i16::MAX;
            }
            spryscale_h = spryscale_h.wrapping_add(spry_scalestep);
        }
        if let Some(slot) = self.drawsegs.get_mut(ds_idx) {
            slot.masked_texture_col = Some(cols);
        }
    }

    fn draw_sprite(&mut self, level: &Level, spr: &VisSprite) {
        let mut clipbot = vec![-2i16; self.viewwidth as usize];
        let mut cliptop = vec![-2i16; self.viewwidth as usize];
        let vw = self.viewwidth;
        for di in (0..self.drawsegs.len()).rev() {
            let ds = self.drawsegs[di].clone();
            if ds.x1 > spr.x2
                || ds.x2 < spr.x1
                || (ds.silhouette == SIL_NONE && ds.masked_texture_col.is_none())
            {
                continue;
            }
            let r1 = ds.x1.max(spr.x1);
            let r2 = ds.x2.min(spr.x2);
            let (lowscale, scale) = if ds.scale1 > ds.scale2 {
                (ds.scale2, ds.scale1)
            } else {
                (ds.scale1, ds.scale2)
            };
            if scale < spr.scale
                || (lowscale < spr.scale
                    && !point_on_seg_side(level, spr.gx, spr.gy, ds.curline.index()))
            {
                if ds.masked_texture_col.is_some() {
                    self.render_masked_seg_range(level, di, r1, r2);
                }
                continue;
            }
            let mut silhouette = ds.silhouette;
            if spr.gz >= ds.bsilheight {
                silhouette &= !SIL_BOTTOM;
            }
            if spr.gzt <= ds.tsilheight {
                silhouette &= !SIL_TOP;
            }
            if silhouette == SIL_BOTTOM || silhouette == SIL_BOTH {
                for x in r1..=r2 {
                    if x < 0 || x >= vw {
                        continue;
                    }
                    let xi = x as usize;
                    if clipbot[xi] == -2 {
                        clipbot[xi] = ds.spr_bottom_clip.get(self.viewheight, xi);
                    }
                }
            }
            if silhouette == SIL_TOP || silhouette == SIL_BOTH {
                for x in r1..=r2 {
                    if x < 0 || x >= vw {
                        continue;
                    }
                    let xi = x as usize;
                    if cliptop[xi] == -2 {
                        cliptop[xi] = ds.spr_top_clip.get(self.viewheight, xi);
                    }
                }
            }
        }
        for x in spr.x1..=spr.x2 {
            if x >= 0 && (x as usize) < vw as usize {
                let xi = x as usize;
                if clipbot[xi] == -2 {
                    clipbot[xi] = self.viewheight as i16;
                }
                if cliptop[xi] == -2 {
                    cliptop[xi] = -1;
                }
            }
        }
        let clip_top = ClipValues::Data(cliptop);
        let clip_bottom = ClipValues::Data(clipbot);
        self.draw_vis_sprite(spr, &clip_top, &clip_bottom);
    }

    fn draw_player_sprites(&mut self, state: &GameState, level: &Level) {
        let Some(player) = state.players.get(self.viewplayer) else {
            return;
        };
        let Some(mo_id) = player.mo else {
            return;
        };
        let mo = &state.mobjs[mo_id.index()];
        let sector = &level.sectors[level.subsectors[mo.subsector.index()].sector.index()];
        let mut lightnum = (sector.light_level as i32 >> LIGHTSEGSHIFT) + self.extralight;
        if lightnum < 0 {
            lightnum = 0;
        } else if lightnum >= LIGHTLEVELS as i32 {
            lightnum = LIGHTLEVELS as i32 - 1;
        }
        let lightrow = lightnum as usize;
        let mut cliptop = vec![-1i16; self.viewwidth.max(0) as usize];
        let mut clipbot = vec![self.viewheight as i16; self.viewwidth.max(0) as usize];
        for psp_idx in 0..2 {
            let psp = player.psprites[psp_idx];
            let Some(state_id) = psp.state else {
                continue;
            };
            let st = &STATES[state_id];
            let Some(sprdef) = self.sprites.get(st.sprite) else {
                continue;
            };
            let frame_idx = (st.frame & FF_FRAMEMASK) as usize;
            let Some(sprframe) = sprdef.frames.get(frame_idx) else {
                continue;
            };
            let lump = sprframe.lump[0];
            let flip = sprframe.flip[0];
            if lump < 0 {
                continue;
            }
            let lump = lump as usize;
            let Some(meta) = self.sprite_meta.get(lump).copied().flatten() else {
                continue;
            };
            let mut tx = psp.sx.wrapping_sub(160 * FRACUNIT);
            tx = tx.wrapping_sub(meta.left_offset);
            let x1 = (self
                .centerxfrac
                .wrapping_add(fixed_mul(tx, self.pspritescale)))
                >> FRACBITS;
            if x1 > self.viewwidth {
                continue;
            }
            tx = tx.wrapping_add(meta.width);
            let x2 = ((self
                .centerxfrac
                .wrapping_add(fixed_mul(tx, self.pspritescale)))
                >> FRACBITS)
                .wrapping_sub(1);
            if x2 < 0 {
                continue;
            }
            let vis_x1 = x1.max(0);
            let vis_x2 = x2.min(self.viewwidth - 1);
            let mut vis = VisSprite {
                x1: vis_x1,
                x2: vis_x2,
                gx: 0,
                gy: 0,
                gz: 0,
                gzt: 0,
                startfrac: if flip { meta.width.wrapping_sub(1) } else { 0 },
                scale: self.pspritescale << self.detailshift,
                vscale: self.pspritescale_v << self.detailshift,
                xiscale: if flip {
                    self.pspriteiscale.wrapping_neg()
                } else {
                    self.pspriteiscale
                },
                viscale: self.pspriteiscale_v >> self.detailshift,
                texturemid: (BASEYCENTER << FRACBITS)
                    .wrapping_add(FRACUNIT / 2)
                    .wrapping_sub(psp.sy.wrapping_sub(meta.top_offset)),
                patch: lump,
                colormap: None,
                mobjflags: 0,
            };
            if vis.x1 > x1 {
                vis.startfrac = vis
                    .startfrac
                    .wrapping_add(vis.xiscale.wrapping_mul(vis.x1 - x1));
            }
            let powers = player.powers;
            let invis = powers.get(2).copied().unwrap_or(0);
            if invis > 4 * 32 || (invis & 8) != 0 {
                vis.colormap = None;
            } else if let Some(fc) = self.fixedcolormap {
                vis.colormap = Some(fc);
            } else if st.frame & FF_FULLBRIGHT != 0 {
                vis.colormap = Some(0);
            } else {
                vis.colormap = Some(self.scalelight[lightrow][MAXLIGHTSCALE - 1]);
            }
            let clip_top = ClipValues::Data(cliptop.clone());
            let clip_bottom = ClipValues::Data(clipbot.clone());
            // Player weapon sprites are screen-space overlays: keep them
            // anchored to the unpitched center when mouselook shifts the world.
            let centery = self.base_centery;
            let centeryfrac = self.base_centeryfrac;
            self.draw_vis_sprite_at(&vis, &clip_top, &clip_bottom, centery, centeryfrac);
            let _ = (&mut cliptop, &mut clipbot);
        }
    }

    fn draw_masked(&mut self, state: &GameState, level: &Level) {
        let mut sprites = self.vissprites.clone();
        sprites.sort_by_key(|s| s.scale);
        for spr in &sprites {
            self.draw_sprite(level, spr);
        }
        for di in (0..self.drawsegs.len()).rev() {
            if self.drawsegs[di].masked_texture_col.is_some() {
                let x1 = self.drawsegs[di].x1;
                let x2 = self.drawsegs[di].x2;
                self.render_masked_seg_range(level, di, x1, x2);
            }
        }
        self.draw_player_sprites(state, level);
    }

    pub fn render_player_view(&mut self, state: &GameState, player_index: usize) -> bool {
        self.render_player_view_with_pose(state, player_index, None)
    }

    /// Render a player view with an optional presentation-only camera pose
    /// (used by optional render interpolation; never mutates simulation).
    pub fn render_player_view_with_pose(
        &mut self,
        state: &GameState,
        player_index: usize,
        override_pose: Option<ViewPose>,
    ) -> bool {
        self.render_player_view_with_pose_and_heights(state, player_index, override_pose, None)
    }

    /// Render a player view with optional presentation-only camera pose and
    /// interpolated sector floor/ceiling heights (moving doors/lifts/plats).
    pub fn render_player_view_with_pose_and_heights(
        &mut self,
        state: &GameState,
        player_index: usize,
        override_pose: Option<ViewPose>,
        sector_heights: Option<&[SectorHeights]>,
    ) -> bool {
        if player_index >= state.players.len() {
            return false;
        }
        let Some(level) = state.level.as_ref() else {
            return false;
        };
        self.sector_heights.clear();
        if let Some(heights) = sector_heights {
            self.sector_heights.extend_from_slice(heights);
        }
        if self.mapped_lines.len() != level.lines.len() {
            self.mapped_lines = vec![false; level.lines.len()];
        }
        self.prepare_level(&level.name, state.game_mode);
        // P_UpdateSpecials runs before `leveltime++` in P_Ticker, while the
        // frame is rendered after the increment; use the previous tic time.
        self.update_animations(state.leveltime.saturating_sub(1));
        self.setup_frame(state, player_index, override_pose);
        self.clear_clip_segs();
        self.drawsegs.clear();
        self.clear_planes();
        self.clear_sprites();
        self.sectors_seen.clear();
        if level.nodes.is_empty() {
            self.subsector(state, level, 0);
        } else {
            self.render_bsp_node(state, level, level.nodes.len() as i32 - 1);
        }
        self.draw_planes(level);
        self.draw_masked(state, level);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_wad(lumps: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"PWAD");
        data.extend_from_slice(&(lumps.len() as i32).to_le_bytes());
        data.extend_from_slice(&0i32.to_le_bytes());
        let mut dir = Vec::new();
        for (name, payload) in lumps {
            let pos = data.len() as i32;
            data.extend_from_slice(payload);
            dir.extend_from_slice(&pos.to_le_bytes());
            dir.extend_from_slice(&(payload.len() as i32).to_le_bytes());
            let mut raw = [0u8; 8];
            for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
                *dst = src.to_ascii_uppercase();
            }
            dir.extend_from_slice(&raw);
        }
        let dir_offset = data.len() as i32;
        data.extend_from_slice(&dir);
        data[8..12].copy_from_slice(&dir_offset.to_le_bytes());
        data
    }

    fn minimal_resources() -> Resources {
        let mut patch = Vec::new();
        patch.extend_from_slice(&1i16.to_le_bytes());
        patch.extend_from_slice(&8i16.to_le_bytes());
        patch.extend_from_slice(&0i16.to_le_bytes());
        patch.extend_from_slice(&0i16.to_le_bytes());
        patch.extend_from_slice(&12i32.to_le_bytes());
        patch.extend_from_slice(&[0, 8, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0xff]);
        let pnames = {
            let mut out = 1i32.to_le_bytes().to_vec();
            out.extend_from_slice(b"PATCH1\0\0");
            out
        };
        let texture1 = {
            let mut rec = Vec::new();
            rec.extend_from_slice(b"TEX1\0\0\0\0");
            rec.extend_from_slice(&0i32.to_le_bytes());
            rec.extend_from_slice(&1i16.to_le_bytes());
            rec.extend_from_slice(&8i16.to_le_bytes());
            rec.extend_from_slice(&0i32.to_le_bytes());
            rec.extend_from_slice(&1i16.to_le_bytes());
            rec.extend_from_slice(&0i16.to_le_bytes());
            rec.extend_from_slice(&0i16.to_le_bytes());
            rec.extend_from_slice(&0i16.to_le_bytes());
            rec.extend_from_slice(&0i16.to_le_bytes());
            rec.extend_from_slice(&0i16.to_le_bytes());
            let mut out = 1i32.to_le_bytes().to_vec();
            out.extend_from_slice(&8i32.to_le_bytes());
            out.extend_from_slice(&rec);
            out
        };
        let mut colormap = vec![0u8; 256];
        for (i, b) in colormap.iter_mut().enumerate() {
            *b = i as u8;
        }
        let lumps: Vec<(&str, Vec<u8>)> = vec![
            ("PATCH1", patch.clone()),
            ("PNAMES", pnames),
            ("TEXTURE1", texture1),
            ("F_START", Vec::new()),
            ("FLAT1", vec![11; 4096]),
            ("F_SKY1", vec![22; 4096]),
            ("F_END", Vec::new()),
            ("S_START", Vec::new()),
            ("TROOA1", patch),
            ("S_END", Vec::new()),
            ("COLORMAP", colormap),
            ("PLAYPAL", vec![0; 768]),
        ];
        let mut wad = WadDirectory::new();
        wad.add_wad_bytes("test.wad", build_wad(&lumps)).unwrap();
        Resources::load(&wad).unwrap()
    }

    #[test]
    fn point_to_dist_handles_extreme_coordinates_without_panic() {
        assert_eq!(point_to_dist(0, 0, 0, 0), 0);
        let unit = point_to_dist(0, 0, FRACUNIT, 0);
        assert!(unit > 0, "unit distance should be positive: {unit}");
        for (vx, vy, x, y) in [
            (0, 0, i32::MIN, i32::MIN),
            (0, 0, i32::MAX, i32::MAX),
            (i32::MIN, i32::MIN, i32::MAX, i32::MAX),
            (i32::MAX, 0, i32::MIN, 0),
            (0, i32::MIN, 0, i32::MAX),
            (i32::MIN, 0, 0, 0),
            (0, 0, i32::MIN, 0),
            (0, 0, 0, i32::MIN),
            (FRACUNIT, FRACUNIT, FRACUNIT, FRACUNIT),
        ] {
            let _ = point_to_dist(vx, vy, x, y);
        }
    }

    #[test]
    fn find_plane_uses_viewwidth_and_check_plane_respects_maxvisplanes() {
        let resources = minimal_resources();
        let mut renderer = Renderer::new_with_target(
            &resources,
            ViewSettings {
                screenblocks: 11,
                detail: 0,
            },
            RenderTarget::new(1920, 1080, AspectPolicy::Widescreen),
        );
        assert_eq!(renderer.viewwidth, 1920);
        // Non-sky flat id (FLAT1 is 0, F_SKY1/sky_flat is 1).
        let idx = renderer.find_plane(0, 0, 160).unwrap();
        assert_eq!(renderer.visplanes[idx].minx, renderer.viewwidth);
        assert_eq!(
            renderer.visplanes[idx].top.len(),
            renderer.viewwidth as usize + 2
        );
        let idx2 = renderer.check_plane(idx, 400, 500).unwrap();
        assert_eq!(idx2, idx);
        assert_eq!(renderer.visplanes[idx].minx, 400);
        assert_eq!(renderer.visplanes[idx].maxx, 500);

        // 800x600 screenblocks 9 has viewwidth 720 < screen.width 800; the
        // visplane arrays must be sized from viewwidth, not screen.width.
        let mut renderer = Renderer::new_with_target(
            &resources,
            ViewSettings {
                screenblocks: 9,
                detail: 0,
            },
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
        );
        assert_eq!(renderer.viewwidth, 720);
        let idx = renderer.find_plane(0, 0, 160).unwrap();
        assert_eq!(renderer.visplanes[idx].minx, 720);
        assert_eq!(renderer.visplanes[idx].top.len(), 722);
        assert_eq!(renderer.visplanes[idx].bottom.len(), 722);

        // Fill all MAXVISPLANES slots and ensure a non-clear check_plane
        // does not push an overflow visplane.
        let mut renderer = Renderer::new_with_target(
            &resources,
            ViewSettings {
                screenblocks: 11,
                detail: 0,
            },
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
        );
        assert!(renderer.find_plane(0, 0, 0).is_some());
        for i in 1..MAXVISPLANES {
            assert!(renderer.find_plane((i as i32) * FRACUNIT, 0, 0).is_some());
        }
        assert_eq!(renderer.visplanes.len(), MAXVISPLANES);
        assert!(renderer.find_plane(999 * FRACUNIT, 0, 0).is_none());
        assert_eq!(renderer.check_plane(0, 100, 100), Some(0));
        renderer.set_plane_span(0, 100, 10, 20);
        assert_eq!(renderer.check_plane(0, 100, 100), None);
        assert_eq!(renderer.visplanes.len(), MAXVISPLANES);
        // Clear (non-overlapping) region still reuses the plane when full.
        assert_eq!(renderer.check_plane(0, 200, 210), Some(0));
    }

    #[test]
    fn precise_trig_interpolates_subfine_angles() {
        for angle in [
            0u32,
            ANG45,
            ANG90,
            ((0x1ABCusize) << ANGLETOFINESHIFT) as u32,
        ] {
            assert_eq!(
                sine_bam(angle, true),
                FINESINE[(angle >> ANGLETOFINESHIFT) as usize & (FINEANGLES - 1)]
            );
            assert_eq!(
                cosine_bam(angle, true),
                FINESINE
                    [((angle.wrapping_add(ANG90) >> ANGLETOFINESHIFT) as usize) & (FINEANGLES - 1)]
            );
        }
        let arbitrary = 0x8765_4321u32;
        let index = ((arbitrary >> ANGLETOFINESHIFT) as usize) & (FINEANGLES - 1);
        let a = FINESINE[index];
        let b = FINESINE[(index + 1) & (FINEANGLES - 1)];
        let value = sine_bam(arbitrary, true);
        assert!(value >= a.min(b) && value <= a.max(b));
        assert_ne!(value, sine_bam(arbitrary, false));
        let mid = ANG45.wrapping_add(1 << 18);
        assert_ne!(sine_bam(mid, true), sine_bam(mid, false));
        let tangent_mid = (1024usize << ANGLETOFINESHIFT) as u32 + (1 << 18);
        assert_ne!(
            tangent_bam(tangent_mid, true),
            tangent_bam(tangent_mid, false)
        );
    }

    #[test]
    fn high_res_floor_rotation_uses_subfine_trig_while_classic_stays_exact() {
        let resources = minimal_resources();
        let view = ViewSettings {
            screenblocks: 11,
            detail: 0,
        };
        let mut classic = Renderer::new_with_target(&resources, view, RenderTarget::classic());
        let mut high = Renderer::new_with_target(
            &resources,
            view,
            RenderTarget::new(3840, 2400, AspectPolicy::Widescreen),
        );
        assert!(!classic.precise_trig);
        assert!(high.precise_trig);
        let base = ANG45;
        let delta = 1 << 18; // half of one legacy fine-angle step
        let distance = 100 * FRACUNIT;
        classic.viewangle = base;
        classic.clear_planes();
        let classic0 = classic.plane_steps(distance);
        classic.viewangle = base.wrapping_add(delta);
        classic.clear_planes();
        let classic1 = classic.plane_steps(distance);
        assert_eq!(
            classic0, classic1,
            "classic 320x200 floor mapping must keep C fine-angle quantization"
        );
        high.viewangle = base;
        high.clear_planes();
        let high0 = high.plane_steps(distance);
        high.viewangle = base.wrapping_add(delta);
        high.clear_planes();
        let high1 = high.plane_steps(distance);
        assert_ne!(
            high0, high1,
            "high-res floor steps must interpolate below the 8192-step table"
        );
    }

    #[test]
    fn wall_scale_clamps_scale_with_high_resolution_projection() {
        let angle = 0u32;
        let classic_projection = 160 * FRACUNIT;
        let distance = 16 * FRACUNIT; // player radius at wall contact
        let classic = fixed_scale_from_angle(
            angle,
            angle,
            angle,
            distance,
            classic_projection,
            0,
            FRACUNIT,
        );
        assert_eq!(classic, 10 * FRACUNIT);
        // At 3840x2400 (scale_x = 10), a wall at contact must still scale up
        // to 100x instead of being clamped to the 320-wide 64x cap.
        let high = fixed_scale_from_angle(
            angle,
            angle,
            angle,
            distance,
            classic_projection * 10,
            0,
            10 * FRACUNIT,
        );
        assert_eq!(high, 100 * FRACUNIT);
        // The safety clamp still applies at the same relative world distance
        // in classic and high-res modes (tiny 1-unit distance would be 160x
        // classic, clamped to 64x; 1600x high-res, clamped to 640x).
        let one_unit = fixed_scale_from_angle(
            angle,
            angle,
            angle,
            FRACUNIT,
            classic_projection,
            0,
            FRACUNIT,
        );
        assert_eq!(one_unit, 64 * FRACUNIT);
        let one_unit_high = fixed_scale_from_angle(
            angle,
            angle,
            angle,
            FRACUNIT,
            classic_projection * 10,
            0,
            10 * FRACUNIT,
        );
        assert_eq!(one_unit_high, 640 * FRACUNIT);
        // Lower clamp scales identically for grazing-angle segments:
        // normalangle = ANG90 gives angleb = 0 and a near-zero sineb.
        let grazing_normal = doom_core::angle::ANG90;
        let classic_far = fixed_scale_from_angle(
            angle,
            angle,
            grazing_normal,
            distance,
            classic_projection,
            0,
            FRACUNIT,
        );
        let high_far = fixed_scale_from_angle(
            angle,
            angle,
            grazing_normal,
            distance,
            classic_projection * 10,
            0,
            10 * FRACUNIT,
        );
        assert_eq!(classic_far, 256);
        assert_eq!(high_far, 2560);
    }
}
