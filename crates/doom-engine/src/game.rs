// SPDX-License-Identifier: GPL-2.0-only

//! Play simulation state: mobjs, thinkers, players, map-thing spawning.
//!
//! This is the first slice of M2. State cycling and spatial linking work;
//! movement/collision and mobj action functions are ported next.

use std::fmt;

use doom_core::angle::ANG45;
use doom_core::bbox::BBox;
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed};
use doom_core::info::{
    Action, MF_AMBUSH, MF_COUNTITEM, MF_COUNTKILL, MF_DROPPED, MF_NOBLOCKMAP, MF_NOSECTOR,
    MF_NOTDMATCH, MF_PICKUP, MF_SHADOW, MF_SKULLFLY, MF_SPAWNCEILING, MF_SPECIAL, MF_TRANSSHIFT,
    MOBJ_INFO, MT_BRUISERSHOT, MT_HEADSHOT, MT_INS, MT_INV, MT_PLAYER, MT_SKULL, MT_TFOG,
    MT_TROOPSHOT, MobjTypeId, NUMMOBJTYPES, S_NULL, S_SARG_PAIN2, S_SARG_RUN1, STATES, SpriteId,
    StateId,
};
use doom_core::map::MapThing;
use doom_core::rng::RandomState;
use doom_core::tables::ANGLETOFINESHIFT;
use doom_core::wad::WadDirectory;

use crate::ids::{LineId, MobjId, SectorId, SubSectorId};
use crate::level::{Level, LevelError, MTF_AMBUSH};
use crate::maputl::{DivLine, Intercept, fine_angle_cos, fine_angle_sin};
use crate::resources::Resources;
use crate::sound::{SoundOrigin, SoundSystem, map_number_from_name, music_for_level};
use crate::spec::{Button, CeilingMove, FloorMove, LightThinker, Plat, VerticalDoor};
use doom_core::sounds::SFX_TELEPT;

pub const MAXPLAYERS: usize = 4;
pub const NUMCARDS: usize = 6;
pub const NUMWEAPONS: usize = 9;
pub const NUMAMMO: usize = 4;
pub const NUMPOWERS: usize = 6;
pub const NUMPSPRITES: usize = 2;
pub const MAXHEALTH: i32 = 100;
pub const VIEWHEIGHT: Fixed = 41 * FRACUNIT;
pub const GRAVITY: Fixed = FRACUNIT;
pub const MAXMOVE: Fixed = 30 * FRACUNIT;
pub const FLOATSPEED: Fixed = 4 * FRACUNIT;
pub const PLAYERRADIUS: Fixed = 16 * FRACUNIT;
pub const MAX_DEATHMATCH_STARTS: usize = 10;
pub const ITEM_QUEUE_SIZE: usize = 128;
pub const MAXBUTTONS: usize = 16;
const SARG_TIC_STATES: usize = S_SARG_PAIN2 - S_SARG_RUN1 + 1;

pub const ONFLOORZ: Fixed = i32::MIN;
pub const ONCEILINGZ: Fixed = i32::MAX;

// Cheat flags (`cheat_t` in d_player.h).
pub const CF_NOCLIP: i32 = 1;
pub const CF_GODMODE: i32 = 2;
pub const CF_NOMOMENTUM: i32 = 4;

pub const MAXAMMO: [i32; NUMAMMO] = [200, 50, 300, 50];

// Weapon indices (`weapontype_t` in doomdef.h).
pub const WP_FIST: usize = 0;
pub const WP_PISTOL: usize = 1;
pub const WP_SHOTGUN: usize = 2;
pub const WP_CHAINGUN: usize = 3;
pub const WP_MISSILE: usize = 4;
pub const WP_PLASMA: usize = 5;
pub const WP_BFG: usize = 6;
pub const WP_CHAINSAW: usize = 7;
pub const WP_SUPERSHOTGUN: usize = 8;
pub const WP_NOCHANGE: usize = NUMWEAPONS + 1;

// Ammo indices (`ammotype_t` in doomdef.h).
pub const AM_CLIP: usize = 0;
pub const AM_SHELL: usize = 1;
pub const AM_CELL: usize = 2;
pub const AM_MISL: usize = 3;
pub const AM_NOAMMO: usize = NUMAMMO + 1;

/// `GameMode_t` in `doomdef.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Shareware,
    Registered,
    Commercial,
    Retail,
    Indetermined,
}

impl GameMode {
    pub fn is_commercial(self) -> bool {
        matches!(self, GameMode::Commercial)
    }
}

/// `skill_t` in `doomdef.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Skill {
    Baby,
    Easy,
    #[default]
    Medium,
    Hard,
    Nightmare,
}

impl Skill {
    /// Skill bit used by map-thing `options` (`P_SpawnMapThing`).
    pub fn spawn_bit(self) -> i16 {
        match self {
            Skill::Baby => 1,
            Skill::Nightmare => 4,
            Skill::Easy => 1,
            Skill::Medium => 2,
            Skill::Hard => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayerState {
    #[default]
    Live,
    Dead,
    Reborn,
}

/// `ticcmd_t` in `d_ticcmd.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TicCmd {
    pub forward_move: i8,
    pub side_move: i8,
    pub angle_turn: i16,
    pub consistancy: i16,
    pub chat_char: u8,
    pub buttons: u8,
}

/// `pspdef_t` in `p_pspr.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PSprite {
    pub state: Option<StateId>,
    pub tics: i32,
    pub sx: Fixed,
    pub sy: Fixed,
}

/// `player_t` in `d_player.h`.
#[derive(Debug, Clone)]
pub struct Player {
    pub mo: Option<MobjId>,
    pub player_state: PlayerState,
    pub cmd: TicCmd,
    pub view_z: Fixed,
    pub view_height: Fixed,
    pub delta_view_height: Fixed,
    pub bob: Fixed,
    pub health: i32,
    pub armor_points: i32,
    pub armor_type: i32,
    pub powers: [i32; NUMPOWERS],
    pub cards: [bool; NUMCARDS],
    pub backpack: bool,
    pub frags: [i32; MAXPLAYERS],
    pub ready_weapon: usize,
    pub pending_weapon: usize,
    pub weapon_owned: [bool; NUMWEAPONS],
    pub ammo: [i32; NUMAMMO],
    pub max_ammo: [i32; NUMAMMO],
    pub attack_down: bool,
    pub use_down: bool,
    pub cheats: i32,
    pub refire: i32,
    pub kill_count: i32,
    pub item_count: i32,
    pub secret_count: i32,
    pub message: Option<String>,
    pub damage_count: i32,
    pub bonus_count: i32,
    pub attacker: Option<MobjId>,
    pub extra_light: i32,
    pub fixed_colormap: i32,
    pub colormap: i32,
    pub psprites: [PSprite; NUMPSPRITES],
    pub did_secret: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            mo: None,
            player_state: PlayerState::Live,
            cmd: TicCmd::default(),
            view_z: 0,
            view_height: 0,
            delta_view_height: 0,
            bob: 0,
            health: 0,
            armor_points: 0,
            armor_type: 0,
            powers: [0; NUMPOWERS],
            cards: [false; NUMCARDS],
            backpack: false,
            frags: [0; MAXPLAYERS],
            ready_weapon: 0,
            pending_weapon: 0,
            weapon_owned: [false; NUMWEAPONS],
            ammo: [0; NUMAMMO],
            max_ammo: MAXAMMO,
            attack_down: false,
            use_down: false,
            cheats: 0,
            refire: 0,
            kill_count: 0,
            item_count: 0,
            secret_count: 0,
            message: None,
            damage_count: 0,
            bonus_count: 0,
            attacker: None,
            extra_light: 0,
            fixed_colormap: 0,
            colormap: 0,
            psprites: [PSprite::default(); NUMPSPRITES],
            did_secret: false,
        }
    }
}

impl Player {
    /// `G_PlayerReborn`: reset inventory/stats except persistent fields.
    pub fn reborn(&mut self) {
        let frags = self.frags;
        let kill_count = self.kill_count;
        let item_count = self.item_count;
        let secret_count = self.secret_count;
        *self = Player::default();
        self.frags = frags;
        self.kill_count = kill_count;
        self.item_count = item_count;
        self.secret_count = secret_count;
        self.use_down = true;
        self.attack_down = true;
        self.player_state = PlayerState::Live;
        self.health = MAXHEALTH;
        self.ready_weapon = WP_PISTOL;
        self.pending_weapon = WP_PISTOL;
        self.weapon_owned[WP_FIST] = true;
        self.weapon_owned[WP_PISTOL] = true;
        self.ammo[AM_CLIP] = 50;
        self.max_ammo = MAXAMMO;
    }
}

/// Runtime map object (`mobj_t` in `p_mobj.h`) with pointer fields replaced
/// by typed indices.
#[derive(Debug, Clone)]
pub struct Mobj {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
    pub angle: u32,
    pub sprite: SpriteId,
    pub frame: i32,
    pub subsector: SubSectorId,
    pub floorz: Fixed,
    pub ceilingz: Fixed,
    pub radius: Fixed,
    pub height: Fixed,
    pub momx: Fixed,
    pub momy: Fixed,
    pub momz: Fixed,
    pub valid_count: i32,
    pub mobj_type: MobjTypeId,
    pub tics: i32,
    pub state: StateId,
    pub flags: u32,
    pub health: i32,
    pub movedir: i32,
    pub movecount: i32,
    pub target: Option<MobjId>,
    pub reactiontime: i32,
    pub threshold: i32,
    pub player: Option<usize>,
    pub lastlook: i32,
    pub spawnpoint: MapThing,
    pub tracer: Option<MobjId>,
    /// Set when `P_RemoveMobj` unlinks it; the thinker list drops it lazily.
    pub removed: bool,
}

impl Mobj {
    pub fn info(&self) -> &'static doom_core::info::MobjInfo {
        &MOBJ_INFO[self.mobj_type]
    }

    pub fn state(&self) -> &'static doom_core::info::State {
        &STATES[self.state]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThinkerKind {
    Mobj(MobjId),
    Door(crate::ids::DoorId),
    Plat(crate::ids::PlatId),
    Floor(crate::ids::FloorId),
    Ceiling(crate::ids::CeilingId),
    Light(crate::ids::LightId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThinkerEntry {
    pub kind: ThinkerKind,
}

#[derive(Debug)]
pub enum GameError {
    Level(LevelError),
    Invalid(String),
}

impl fmt::Display for GameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GameError::Level(err) => write!(f, "{err}"),
            GameError::Invalid(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for GameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            GameError::Level(err) => Some(err),
            GameError::Invalid(_) => None,
        }
    }
}

impl From<LevelError> for GameError {
    fn from(value: LevelError) -> Self {
        GameError::Level(value)
    }
}

fn parse_episode_map(map_name: &str, game_mode: GameMode) -> (i32, i32) {
    let upper = map_name.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix("MAP")
        && let Ok(map) = rest.parse::<i32>()
    {
        return (1, map.max(1));
    }
    if let Some(rest) = upper.strip_prefix('E')
        && let Some((ep, map)) = rest.split_once('M')
        && let (Ok(ep), Ok(map)) = (ep.parse::<i32>(), map.parse::<i32>())
    {
        if game_mode == GameMode::Commercial {
            return (1, map.max(1));
        }
        return (ep.max(1), map.max(1));
    }
    (1, 1)
}

fn empty_map_thing() -> MapThing {
    MapThing {
        x: 0,
        y: 0,
        angle: 0,
        thing_type: 0,
        options: 0,
    }
}

pub struct GameState {
    pub resources: Resources,
    pub sound: SoundSystem,
    pub game_mode: GameMode,
    pub skill: Skill,
    pub level: Option<Level>,
    pub rng: RandomState,
    pub mobjs: Vec<Mobj>,
    pub thinkers: Vec<ThinkerEntry>,
    pub players: [Player; MAXPLAYERS],
    pub player_in_game: [bool; MAXPLAYERS],
    pub console_player: usize,
    pub deathmatch: i32,
    pub netgame: bool,
    pub nomonsters: bool,
    pub respawn_parm: bool,
    pub fast_parm: bool,
    pub respawn_monsters: bool,
    pub leveltime: i32,
    pub totalkills: i32,
    pub totalitems: i32,
    pub totalsecret: i32,
    pub player_starts: [Option<MapThing>; MAXPLAYERS],
    pub deathmatch_starts: Vec<MapThing>,
    pub ique_head: usize,
    pub ique_tail: usize,
    pub ique: Vec<Option<(MapThing, i32)>>,
    pub paused: bool,
    pub on_ground: bool,
    // Temporary movement/collision state (`p_map.c` globals).
    pub valid_count: i32,
    pub tm_bbox: BBox,
    pub tm_thing: Option<MobjId>,
    pub tm_flags: u32,
    pub tmx: Fixed,
    pub tmy: Fixed,
    pub tm_floor_z: Fixed,
    pub tm_ceiling_z: Fixed,
    pub tm_dropoff_z: Fixed,
    pub ceiling_line: Option<LineId>,
    pub special_hits: Vec<LineId>,
    pub float_ok: bool,
    pub intercepts: Vec<Intercept>,
    pub trace: DivLine,
    pub early_out: bool,
    pub best_slide_frac: Fixed,
    pub second_slide_frac: Fixed,
    pub best_slide_line: Option<LineId>,
    pub second_slide_line: Option<LineId>,
    pub slide_mo: Option<MobjId>,
    pub tmxmove: Fixed,
    pub tmymove: Fixed,
    // Attack/use trace state (`p_map.c` globals).
    pub shoot_thing: Option<MobjId>,
    pub shoot_z: Fixed,
    pub la_damage: i32,
    pub attack_range: Fixed,
    pub aim_slope: Fixed,
    pub line_target: Option<MobjId>,
    pub top_slope: Fixed,
    pub bottom_slope: Fixed,
    pub bullet_slope: Fixed,
    /// Opt-in M8 mouselook: when true player attacks use `mouselook_slope`
    /// instead of vanilla autoaim. Always false in the default/parity path.
    pub mouselook_active: bool,
    pub mouselook_slope: Fixed,
    pub use_thing: Option<MobjId>,
    pub doors: Vec<VerticalDoor>,
    pub plats: Vec<Plat>,
    pub floors: Vec<FloorMove>,
    pub ceilings: Vec<CeilingMove>,
    pub lights: Vec<LightThinker>,
    pub buttons: Vec<Button>,
    pub level_completed: bool,
    pub secret_exit: bool,
    /// Optional deathmatch level timer (`-timer N`/`-avg`): total tics.
    /// C re-reads the command line in `P_SpawnSpecials` on each level load.
    pub level_timer_ticks: Option<i32>,
    pub level_timer: bool,
    pub level_time_count: i32,
    // C `gametic`/`gameepisode`/`gamemap` level-flow globals.
    pub gametic: i32,
    pub gameepisode: i32,
    pub gamemap: i32,
    // Boss-brain state (`p_enemy.c` globals/statics).
    pub braintargets: Vec<MobjId>,
    pub braintargeton: usize,
    pub brain_spit_easy: bool,
    // Line special 48 scroll list (`linespeciallist` in `p_spec.c`).
    pub line_specials: Vec<LineId>,
    // `plat_t::oldstatus` (kept out of `Plat` to preserve its save layout).
    pub plat_old_status: Vec<i32>,
    // Per-GameState fast/nightmare overrides (`G_InitNew` state/table quirks).
    sarg_state_tics: [i32; SARG_TIC_STATES],
    shot_speeds: [Fixed; 3],
    init_new_skill: Skill,
    fast_init_pending: bool,
}

impl GameState {
    pub fn new(resources: Resources, game_mode: GameMode, skill: Skill) -> Self {
        let mut player_in_game = [false; MAXPLAYERS];
        player_in_game[0] = true;
        Self {
            resources,
            sound: SoundSystem::new(crate::sound::DEFAULT_CHANNELS),
            game_mode,
            skill,
            level: None,
            rng: RandomState::new(),
            mobjs: Vec::new(),
            thinkers: Vec::new(),
            players: [
                Player::default(),
                Player::default(),
                Player::default(),
                Player::default(),
            ],
            player_in_game,
            console_player: 0,
            deathmatch: 0,
            netgame: false,
            nomonsters: false,
            respawn_parm: false,
            fast_parm: false,
            respawn_monsters: false,
            leveltime: 0,
            totalkills: 0,
            totalitems: 0,
            totalsecret: 0,
            player_starts: [None; MAXPLAYERS],
            deathmatch_starts: Vec::new(),
            ique_head: 0,
            ique_tail: 0,
            ique: vec![None; ITEM_QUEUE_SIZE],
            paused: false,
            on_ground: false,
            valid_count: 1,
            tm_bbox: [0; 4],
            tm_thing: None,
            tm_flags: 0,
            tmx: 0,
            tmy: 0,
            tm_floor_z: 0,
            tm_ceiling_z: 0,
            tm_dropoff_z: 0,
            ceiling_line: None,
            special_hits: Vec::new(),
            float_ok: false,
            intercepts: Vec::new(),
            trace: DivLine::default(),
            early_out: false,
            best_slide_frac: 0,
            second_slide_frac: 0,
            best_slide_line: None,
            second_slide_line: None,
            slide_mo: None,
            tmxmove: 0,
            tmymove: 0,
            shoot_thing: None,
            shoot_z: 0,
            la_damage: 0,
            attack_range: 0,
            aim_slope: 0,
            line_target: None,
            top_slope: 0,
            bottom_slope: 0,
            bullet_slope: 0,
            mouselook_active: false,
            mouselook_slope: 0,
            use_thing: None,
            doors: Vec::new(),
            plats: Vec::new(),
            floors: Vec::new(),
            ceilings: Vec::new(),
            lights: Vec::new(),
            buttons: Vec::new(),
            level_completed: false,
            secret_exit: false,
            level_timer_ticks: None,
            level_timer: false,
            level_time_count: 0,
            gametic: 0,
            gameepisode: 1,
            gamemap: 1,
            braintargets: Vec::new(),
            braintargeton: 0,
            brain_spit_easy: false,
            line_specials: Vec::new(),
            plat_old_status: Vec::new(),
            sarg_state_tics: std::array::from_fn(|i| STATES[S_SARG_RUN1 + i].tics),
            shot_speeds: [
                MOBJ_INFO[MT_BRUISERSHOT].speed,
                MOBJ_INFO[MT_HEADSHOT].speed,
                MOBJ_INFO[MT_TROOPSHOT].speed,
            ],
            init_new_skill: Skill::Baby,
            fast_init_pending: true,
        }
    }

    /// Load a map, reset per-level state, and spawn its map things
    /// (`G_InitNew`/`G_DoLoadLevel`/`P_SetupLevel` subset). Players are
    /// reborn with a fresh inventory, as for a new game/demo/death reload.
    pub fn load_level(&mut self, wad: &WadDirectory, map_name: &str) -> Result<(), GameError> {
        self.load_level_inner(wad, map_name, true, true)
    }

    /// Load the next map in a campaign while preserving the player's
    /// inventory/health/armor (C `G_DoLoadLevel` without `PST_REBORN`).
    /// Per-level kill/item/secret counters are reset by `P_SetupLevel`.
    pub fn load_next_level(&mut self, wad: &WadDirectory, map_name: &str) -> Result<(), GameError> {
        self.load_level_inner(wad, map_name, false, false)
    }

    /// Reload the current map after a player death (`G_DoReborn` ->
    /// `G_DoLoadLevel`): reborn players, but preserve the RNG stream.
    pub fn reload_level(&mut self, wad: &WadDirectory, map_name: &str) -> Result<(), GameError> {
        self.load_level_inner(wad, map_name, true, false)
    }

    fn load_level_inner(
        &mut self,
        wad: &WadDirectory,
        map_name: &str,
        respawn_players: bool,
        clear_rng: bool,
    ) -> Result<(), GameError> {
        let level = Level::load(wad, &self.resources, map_name)?;
        let (episode, map) = parse_episode_map(map_name, self.game_mode);
        self.gameepisode = episode;
        self.gamemap = map;
        self.level = Some(level);
        self.mobjs.clear();
        self.thinkers.clear();
        if clear_rng {
            self.rng.clear();
            self.apply_init_new_effects();
            self.fast_init_pending = false;
        }
        self.leveltime = 0;
        self.totalkills = 0;
        self.totalitems = 0;
        self.totalsecret = 0;
        self.braintargets.clear();
        self.braintargeton = 0;
        self.line_specials.clear();
        self.plat_old_status.clear();
        self.player_starts = [None; MAXPLAYERS];
        self.deathmatch_starts.clear();
        self.ique_head = 0;
        self.ique_tail = 0;
        self.ique.fill(None);
        for player in &mut self.players {
            if respawn_players || player.player_state == PlayerState::Dead {
                player.player_state = PlayerState::Reborn;
            }
            player.frags = [0; MAXPLAYERS];
            player.kill_count = 0;
            player.item_count = 0;
            player.secret_count = 0;
        }

        self.doors.clear();
        self.plats.clear();
        self.floors.clear();
        self.ceilings.clear();
        self.lights.clear();
        self.buttons.clear();
        self.level_completed = false;
        self.secret_exit = false;
        let cp = self.console_player.min(MAXPLAYERS - 1);
        self.players[cp].view_z = 1;
        let timer = self.level_timer_ticks;
        let things = self
            .level
            .as_ref()
            .ok_or_else(|| GameError::Invalid("level missing after load".into()))?
            .map_things
            .clone();
        self.load_things(&things)?;
        if self.deathmatch != 0 {
            // P_SetupLevel: randomly spawn all active players after things.
            for i in 0..MAXPLAYERS {
                if self.player_in_game[i] {
                    self.players[i].mo = None;
                    self.deathmatch_spawn_player(i)?;
                }
            }
        }
        self.spawn_specials();
        self.level_timer_ticks = timer;
        self.level_timer = timer.is_some();
        self.level_time_count = timer.unwrap_or(0);
        self.sound.map_number = map_number_from_name(map_name);
        self.sound.start_level();
        self.sound
            .change_music(music_for_level(self.game_mode, map_name), true);
        Ok(())
    }

    fn pending_init_shift(&self) -> bool {
        if !(self.fast_init_pending && self.level.is_some()) {
            return false;
        }
        self.fast_parm
            || (self.skill == Skill::Nightmare && self.init_new_skill != Skill::Nightmare)
            || (self.skill != Skill::Nightmare && self.init_new_skill == Skill::Nightmare)
    }

    /// Persistent `G_InitNew` fast/Nightmare table history (used by the V2
    /// save format so repeated fast loads survive save/load).
    pub fn sarg_state_tics_slice(&self) -> &[i32] {
        &self.sarg_state_tics
    }

    pub fn shot_speeds_array(&self) -> [Fixed; 3] {
        self.shot_speeds
    }

    pub fn init_new_skill_value(&self) -> Skill {
        self.init_new_skill
    }

    pub fn fast_init_pending_value(&self) -> bool {
        self.fast_init_pending
    }

    /// Restore the fast/Nightmare table history from a save. Callers validate
    /// the values and slice length against `sarg_state_tics_slice()`.
    pub(crate) fn set_fast_history(
        &mut self,
        sarg_state_tics: &[i32],
        shot_speeds: [Fixed; 3],
        init_new_skill: Skill,
        fast_init_pending: bool,
    ) {
        assert_eq!(sarg_state_tics.len(), SARG_TIC_STATES);
        self.sarg_state_tics.copy_from_slice(sarg_state_tics);
        self.shot_speeds = shot_speeds;
        self.init_new_skill = init_new_skill;
        self.fast_init_pending = fast_init_pending;
    }

    /// Effective state tics (`states[]` with fast/nightmare overrides).
    pub fn state_tics(&self, state: StateId) -> i32 {
        if (S_SARG_RUN1..=S_SARG_PAIN2).contains(&state) {
            let mut t = self.sarg_state_tics[state - S_SARG_RUN1];
            if self.pending_init_shift() {
                if self.fast_parm
                    || (self.skill == Skill::Nightmare && self.init_new_skill != Skill::Nightmare)
                {
                    t >>= 1;
                } else {
                    t <<= 1;
                }
            }
            t
        } else {
            STATES[state].tics
        }
    }

    /// Effective mobj speed (`mobjinfo[].speed` with fast/nightmare
    /// projectile overrides for the three monster fireballs).
    pub fn mobj_speed(&self, mobj_type: MobjTypeId) -> Fixed {
        let idx = match mobj_type {
            MT_BRUISERSHOT => Some(0),
            MT_HEADSHOT => Some(1),
            MT_TROOPSHOT => Some(2),
            _ => None,
        };
        if let Some(i) = idx {
            if self.pending_init_shift()
                && (self.fast_parm
                    || (self.skill == Skill::Nightmare && self.init_new_skill != Skill::Nightmare))
            {
                return 20 * FRACUNIT;
            }
            self.shot_speeds[i]
        } else {
            MOBJ_INFO[mobj_type].speed
        }
    }

    /// `G_InitNew`'s fast/nightmare table mutations, modeled per GameState.
    fn apply_init_new_effects(&mut self) {
        if self.fast_parm
            || (self.skill == Skill::Nightmare && self.init_new_skill != Skill::Nightmare)
        {
            for t in &mut self.sarg_state_tics {
                *t >>= 1;
            }
            self.shot_speeds = [20 * FRACUNIT; 3];
        } else if self.skill != Skill::Nightmare && self.init_new_skill == Skill::Nightmare {
            for t in &mut self.sarg_state_tics {
                *t <<= 1;
            }
            self.shot_speeds = [15 * FRACUNIT, 10 * FRACUNIT, 10 * FRACUNIT];
        }
        self.init_new_skill = self.skill;
        self.respawn_monsters = self.skill == Skill::Nightmare || self.respawn_parm;
    }

    /// `G_PlayerFinishLevel`: clear cards/powers and transient screen effects
    /// when leaving a completed level, keeping weapons/ammo/health/armor.
    pub fn finish_level_player(&mut self, player_index: usize) {
        if player_index >= MAXPLAYERS {
            return;
        }
        if let Some(mo_id) = self.players[player_index].mo {
            let mo = &mut self.mobjs[mo_id.index()];
            mo.flags &= !MF_SHADOW;
        }
        let player = &mut self.players[player_index];
        player.powers = [0; NUMPOWERS];
        player.cards = [false; NUMCARDS];
        player.extra_light = 0;
        player.fixed_colormap = 0;
        player.colormap = 0;
        player.damage_count = 0;
        player.bonus_count = 0;
    }

    /// `P_LoadThings`: filter Doom 2-only things outside commercial mode and
    /// spawn the rest in lump order.
    fn load_things(&mut self, things: &[MapThing]) -> Result<(), GameError> {
        for thing in things {
            let mut spawn = true;
            if !self.game_mode.is_commercial() {
                match thing.thing_type {
                    68 | 64 | 88 | 89 | 69 | 67 | 71 | 65 | 66 | 84 => spawn = false,
                    _ => {}
                }
            }
            if !spawn {
                // The C code `break`s here (not `continue`); keep the exact
                // behavior for parity with the reference.
                break;
            }
            self.spawn_map_thing(*thing)?;
        }
        Ok(())
    }

    /// `P_SpawnMapThing`.
    pub fn spawn_map_thing(&mut self, thing: MapThing) -> Result<(), GameError> {
        if thing.thing_type == 11 {
            if self.deathmatch_starts.len() < MAX_DEATHMATCH_STARTS {
                self.deathmatch_starts.push(thing);
            }
            return Ok(());
        }
        if (1..=4).contains(&thing.thing_type) {
            let player_idx = (thing.thing_type - 1) as usize;
            self.player_starts[player_idx] = Some(thing);
            if self.deathmatch == 0 {
                self.spawn_player(thing)?;
            }
            return Ok(());
        }

        if !self.netgame && thing.options & 16 != 0 {
            return Ok(());
        }
        let bit = self.skill.spawn_bit();
        if thing.options & bit == 0 {
            return Ok(());
        }

        let mobj_type = (0..NUMMOBJTYPES)
            .find(|&i| MOBJ_INFO[i].doomed_num == i32::from(thing.thing_type))
            .ok_or_else(|| {
                GameError::Invalid(format!(
                    "P_SpawnMapThing: Unknown type {} at ({}, {})",
                    thing.thing_type, thing.x, thing.y
                ))
            })?;
        let info = &MOBJ_INFO[mobj_type];
        if self.deathmatch != 0 && info.flags & MF_NOTDMATCH != 0 {
            return Ok(());
        }
        if self.nomonsters && (mobj_type == MT_SKULL || info.flags & MF_COUNTKILL != 0) {
            return Ok(());
        }

        let x = Fixed::from(thing.x) << FRACBITS;
        let y = Fixed::from(thing.y) << FRACBITS;
        let z = if info.flags & MF_SPAWNCEILING != 0 {
            ONCEILINGZ
        } else {
            ONFLOORZ
        };
        let mobj = self.spawn_mobj(x, y, z, mobj_type)?;
        {
            let mo = &mut self.mobjs[mobj.index()];
            mo.spawnpoint = thing;
            if mo.tics > 0 {
                mo.tics = 1 + self.rng.p_random() % mo.tics;
            }
            if mo.flags & MF_COUNTKILL != 0 {
                self.totalkills += 1;
            }
            if mo.flags & MF_COUNTITEM != 0 {
                self.totalitems += 1;
            }
            let turns = i32::from(thing.angle) / 45;
            mo.angle = doom_core::angle::ANG45.wrapping_mul(turns as u32);
            if thing.options & MTF_AMBUSH != 0 {
                mo.flags |= MF_AMBUSH;
            }
        }
        Ok(())
    }

    /// `P_SpawnPlayer`.
    fn spawn_player(&mut self, thing: MapThing) -> Result<(), GameError> {
        if !(1..=4).contains(&thing.thing_type) {
            return Ok(());
        }
        let player_idx = (thing.thing_type - 1) as usize;
        if !self.player_in_game[player_idx] {
            return Ok(());
        }
        if self.players[player_idx].player_state == PlayerState::Reborn {
            self.players[player_idx].reborn();
        }
        let x = Fixed::from(thing.x) << FRACBITS;
        let y = Fixed::from(thing.y) << FRACBITS;
        let mobj = self.spawn_mobj(x, y, ONFLOORZ, MT_PLAYER)?;
        let health = self.players[player_idx].health;
        {
            let mo = &mut self.mobjs[mobj.index()];
            if thing.thing_type > 1 {
                mo.flags |= (u32::from(thing.thing_type as u16) - 1) << MF_TRANSSHIFT;
            }
            let turns = i32::from(thing.angle) / 45;
            mo.angle = doom_core::angle::ANG45.wrapping_mul(turns as u32);
            mo.player = Some(player_idx);
            mo.health = health;
        }
        let player = &mut self.players[player_idx];
        player.mo = Some(mobj);
        player.player_state = PlayerState::Live;
        player.refire = 0;
        player.message = None;
        player.damage_count = 0;
        player.bonus_count = 0;
        player.extra_light = 0;
        player.fixed_colormap = 0;
        player.view_height = VIEWHEIGHT;
        if self.deathmatch != 0 {
            player.cards.fill(true);
        }
        self.setup_psprites(player_idx);
        Ok(())
    }

    /// `G_CheckSpot`: can `playernum` spawn at `thing`?
    fn check_spot(&mut self, playernum: usize, thing: &MapThing) -> bool {
        let x = Fixed::from(thing.x) << FRACBITS;
        let y = Fixed::from(thing.y) << FRACBITS;
        if self.players[playernum].mo.is_none() {
            // First spawn of level, before corpses.
            for i in 0..playernum {
                if let Some(mo_id) = self.players[i].mo
                    && let Some(mo) = self.mobjs.get(mo_id.index())
                    && mo.x == x
                    && mo.y == y
                {
                    return false;
                }
            }
            return true;
        }
        let Some(mo_id) = self.players[playernum].mo else {
            return false;
        };
        if mo_id.index() >= self.mobjs.len() {
            return false;
        }
        // G_DoReborn dissociates the corpse; suppress special pickup side
        // effects while probing the destination.
        self.mobjs[mo_id.index()].player = None;
        let old_flags = self.mobjs[mo_id.index()].flags;
        self.mobjs[mo_id.index()].flags &= !MF_PICKUP;
        let ok = self.check_position(mo_id, x, y);
        self.mobjs[mo_id.index()].flags = old_flags;
        if !ok {
            return false;
        }
        let (floor, fog_x, fog_y) = {
            let level = self.level.as_ref().expect("level exists");
            let ss = level.point_in_subsector(x, y);
            let sector = level.subsectors[ss.index()].sector;
            let floor = level.sectors[sector.index()].floor_height;
            let fine = ((ANG45.wrapping_mul((i32::from(thing.angle) / 45) as u32))
                >> ANGLETOFINESHIFT) as usize;
            let fx = x.wrapping_add(fine_angle_cos(fine).wrapping_mul(20));
            let fy = y.wrapping_add(fine_angle_sin(fine).wrapping_mul(20));
            (floor, fx, fy)
        };
        if let Ok(fog) = self.spawn_mobj(fog_x, fog_y, floor, MT_TFOG) {
            let cp = self.console_player.min(MAXPLAYERS - 1);
            if self.players[cp].view_z != 1 {
                self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
            }
        }
        true
    }

    /// `G_DeathMatchSpawnPlayer`.
    pub fn deathmatch_spawn_player(&mut self, playernum: usize) -> Result<(), GameError> {
        let selections = self.deathmatch_starts.len();
        if selections < 4 {
            return Err(GameError::Invalid(format!(
                "Only {selections} deathmatch spots, 4 required"
            )));
        }
        for _ in 0..20 {
            let i = (self.rng.p_random() as usize) % selections;
            let mut spot = self.deathmatch_starts[i];
            if self.check_spot(playernum, &spot) {
                spot.thing_type = (playernum + 1) as i16;
                self.deathmatch_starts[i].thing_type = spot.thing_type;
                return self.spawn_player(spot);
            }
        }
        let fallback = self
            .player_starts
            .get(playernum)
            .copied()
            .flatten()
            .ok_or_else(|| GameError::Invalid("missing player start".into()))?;
        self.spawn_player(fallback)
    }

    /// `G_DoReborn` for netgames: respawn without reloading the level.
    pub fn respawn_net_player(&mut self, playernum: usize) -> Result<(), GameError> {
        if playernum >= MAXPLAYERS || !self.player_in_game[playernum] {
            return Ok(());
        }
        if let Some(mo_id) = self.players[playernum].mo
            && let Some(mo) = self.mobjs.get_mut(mo_id.index())
        {
            mo.player = None;
        }
        if self.deathmatch != 0 {
            return self.deathmatch_spawn_player(playernum);
        }
        if let Some(spot) = self.player_starts[playernum]
            && self.check_spot(playernum, &spot)
        {
            return self.spawn_player(spot);
        }
        for i in 0..MAXPLAYERS {
            if let Some(mut spot) = self.player_starts[i]
                && self.check_spot(playernum, &spot)
            {
                spot.thing_type = (playernum + 1) as i16;
                return self.spawn_player(spot);
            }
        }
        let fallback = self
            .player_starts
            .get(playernum)
            .copied()
            .flatten()
            .ok_or_else(|| GameError::Invalid("missing player start".into()))?;
        self.spawn_player(fallback)
    }

    /// Top-of-`G_Ticker` reborn loop for netgames (ascending player order).
    pub fn reborn_net_players(&mut self) -> Result<(), GameError> {
        for i in 0..MAXPLAYERS {
            if self.player_in_game[i] && self.players[i].player_state == PlayerState::Reborn {
                self.respawn_net_player(i)?;
            }
        }
        Ok(())
    }

    /// `P_SpawnMobj`.
    pub fn spawn_mobj(
        &mut self,
        x: Fixed,
        y: Fixed,
        z: Fixed,
        mobj_type: MobjTypeId,
    ) -> Result<MobjId, GameError> {
        if mobj_type >= NUMMOBJTYPES {
            return Err(GameError::Invalid(format!(
                "spawn_mobj: bad mobj type {mobj_type}"
            )));
        }
        if self.level.is_none() {
            return Err(GameError::Invalid("spawn_mobj before level load".into()));
        }
        let info = &MOBJ_INFO[mobj_type];
        let state_id = info.spawn_state;
        let state = &STATES[state_id];
        let state_tics = self.state_tics(state_id);
        let reactiontime = if self.skill != Skill::Nightmare {
            info.reaction_time
        } else {
            0
        };
        let lastlook = self.rng.p_random() % MAXPLAYERS as i32;
        let mobj = Mobj {
            x,
            y,
            z: 0,
            angle: 0,
            sprite: state.sprite,
            frame: state.frame,
            subsector: SubSectorId(0),
            floorz: 0,
            ceilingz: 0,
            radius: info.radius,
            height: info.height,
            momx: 0,
            momy: 0,
            momz: 0,
            valid_count: 0,
            mobj_type,
            tics: state_tics,
            state: state_id,
            flags: info.flags,
            health: info.spawn_health,
            movedir: 0,
            movecount: 0,
            target: None,
            reactiontime,
            threshold: 0,
            player: None,
            lastlook,
            spawnpoint: empty_map_thing(),
            tracer: None,
            removed: false,
        };
        let id = MobjId(self.mobjs.len());
        self.mobjs.push(mobj);
        self.link_thing(id);

        let sector_id = self.sector_of(id);
        let (floorz, ceilingz) = {
            let level = self.level.as_ref().expect("level checked");
            let sector = &level.sectors[sector_id.index()];
            (sector.floor_height, sector.ceiling_height)
        };
        let height = self.mobjs[id.index()].height;
        let final_z = if z == ONFLOORZ {
            floorz
        } else if z == ONCEILINGZ {
            ceilingz.wrapping_sub(height)
        } else {
            z
        };
        {
            let mo = &mut self.mobjs[id.index()];
            mo.floorz = floorz;
            mo.ceilingz = ceilingz;
            mo.z = final_z;
        }
        self.thinkers.push(ThinkerEntry {
            kind: ThinkerKind::Mobj(id),
        });
        Ok(id)
    }

    fn sector_of(&self, id: MobjId) -> SectorId {
        let ss = self.mobjs[id.index()].subsector;
        self.level.as_ref().expect("level exists").subsectors[ss.index()].sector
    }

    /// `P_SetThingPosition`: link into sector and blockmap lists.
    pub fn link_thing(&mut self, id: MobjId) {
        let (x, y, flags) = {
            let mo = &self.mobjs[id.index()];
            (mo.x, mo.y, mo.flags)
        };
        let level = self.level.as_mut().expect("level exists");
        let ss = level.point_in_subsector(x, y);
        self.mobjs[id.index()].subsector = ss;

        if flags & MF_NOSECTOR == 0 {
            let sector = level.subsectors[ss.index()].sector;
            // C prepends to the sector thing list.
            level.sectors[sector.index()].thing_list.insert(0, id);
        }
        if flags & MF_NOBLOCKMAP == 0
            && let Some(block) = level.blockmap.block_index_for_xy(x, y)
        {
            level.blockmap.block_links[block].insert(0, id);
        }
    }

    /// `P_UnsetThingPosition`: unlink from sector and blockmap lists.
    pub fn unlink_thing(&mut self, id: MobjId) {
        let (x, y, flags, ss) = {
            let mo = &self.mobjs[id.index()];
            (mo.x, mo.y, mo.flags, mo.subsector)
        };
        let level = self.level.as_mut().expect("level exists");
        if flags & MF_NOSECTOR == 0 {
            let sector = level.subsectors[ss.index()].sector;
            level.sectors[sector.index()]
                .thing_list
                .retain(|&m| m != id);
        }
        if flags & MF_NOBLOCKMAP == 0
            && let Some(block) = level.blockmap.block_index_for_xy(x, y)
        {
            level.blockmap.block_links[block].retain(|&m| m != id);
        }
    }

    /// `P_RemoveMobj`: enqueue respawnable items, unlink, mark for lazy
    /// thinker removal.
    pub fn remove_mobj(&mut self, id: MobjId) {
        self.sound.stop_sound(Some(SoundOrigin::Mobj(id)));
        let (flags, mobj_type, spawnpoint, leveltime) = {
            let mo = &self.mobjs[id.index()];
            (mo.flags, mo.mobj_type, mo.spawnpoint, self.leveltime)
        };
        if flags & MF_SPECIAL != 0
            && flags & MF_DROPPED == 0
            && mobj_type != MT_INV
            && mobj_type != MT_INS
        {
            self.ique[self.ique_head] = Some((spawnpoint, leveltime));
            self.ique_head = (self.ique_head + 1) & (ITEM_QUEUE_SIZE - 1);
            if self.ique_head == self.ique_tail {
                self.ique_tail = (self.ique_tail + 1) & (ITEM_QUEUE_SIZE - 1);
            }
        }
        self.unlink_thing(id);
        self.mobjs[id.index()].removed = true;
    }

    /// `P_SetMobjState`. Returns false when the mobj was removed.
    pub fn set_mobj_state(&mut self, id: MobjId, state: StateId) -> bool {
        let mut next = state;
        loop {
            if next == S_NULL {
                self.mobjs[id.index()].state = S_NULL;
                self.remove_mobj(id);
                return false;
            }
            let st = &STATES[next];
            let tics = self.state_tics(next);
            {
                let mo = &mut self.mobjs[id.index()];
                mo.state = next;
                mo.tics = tics;
                mo.sprite = st.sprite;
                mo.frame = st.frame;
            }
            if st.action != Action::None {
                self.run_action(id, st.action);
                if self.mobjs[id.index()].removed {
                    return false;
                }
            }
            next = st.next_state;
            if self.mobjs[id.index()].tics != 0 {
                break;
            }
        }
        true
    }

    /// Dispatch a mobj state action function.
    fn run_action(&mut self, id: MobjId, action: Action) {
        self.run_mobj_action(id, action);
    }

    /// `P_MobjThinker` with XY/Z momentum movement and state cycling.
    pub fn mobj_thinker(&mut self, id: MobjId) {
        if self.mobjs[id.index()].removed {
            return;
        }
        let mo = &self.mobjs[id.index()];
        if mo.momx != 0 || mo.momy != 0 || (mo.flags & MF_SKULLFLY != 0) {
            self.xy_movement(id);
            if self.mobjs[id.index()].removed {
                return;
            }
        }
        let mo = &self.mobjs[id.index()];
        if mo.z != mo.floorz || mo.momz != 0 {
            self.z_movement(id);
            if self.mobjs[id.index()].removed {
                return;
            }
        }
        let tics = self.mobjs[id.index()].tics;
        if tics != -1 {
            self.mobjs[id.index()].tics = tics - 1;
            if self.mobjs[id.index()].tics == 0 {
                let next_state = STATES[self.mobjs[id.index()].state].next_state;
                let _ = self.set_mobj_state(id, next_state);
            }
        } else if self.mobjs[id.index()].flags & MF_COUNTKILL != 0 && self.respawn_monsters {
            let movecount = self.mobjs[id.index()].movecount.wrapping_add(1);
            self.mobjs[id.index()].movecount = movecount;
            if movecount >= 12 * 35 && self.leveltime & 31 == 0 && self.rng.p_random() <= 4 {
                self.nightmare_respawn(id);
            }
        }
    }

    /// `P_NightmareRespawn`.
    pub fn nightmare_respawn(&mut self, mobj_id: MobjId) {
        if self.mobjs[mobj_id.index()].removed {
            return;
        }
        let spawnpoint = self.mobjs[mobj_id.index()].spawnpoint;
        let x = Fixed::from(spawnpoint.x) << FRACBITS;
        let y = Fixed::from(spawnpoint.y) << FRACBITS;
        if !self.check_position(mobj_id, x, y) {
            return;
        }
        let (old_x, old_y, old_sector, mobj_type) = {
            let mo = &self.mobjs[mobj_id.index()];
            let ss = mo.subsector;
            let sector = self.level.as_ref().expect("level exists").subsectors[ss.index()].sector;
            (mo.x, mo.y, sector, mo.mobj_type)
        };
        let old_floor = self.level.as_ref().unwrap().sectors[old_sector.index()].floor_height;
        if let Ok(fog) = self.spawn_mobj(old_x, old_y, old_floor, MT_TFOG) {
            self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
        }
        let new_ss = self
            .level
            .as_ref()
            .expect("level exists")
            .point_in_subsector(x, y);
        let new_sector = self.level.as_ref().unwrap().subsectors[new_ss.index()].sector;
        let new_floor = self.level.as_ref().unwrap().sectors[new_sector.index()].floor_height;
        if let Ok(fog) = self.spawn_mobj(x, y, new_floor, MT_TFOG) {
            self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
        }
        let flags = MOBJ_INFO[mobj_type].flags;
        let z = if flags & MF_SPAWNCEILING != 0 {
            ONCEILINGZ
        } else {
            ONFLOORZ
        };
        if let Ok(new_mo) = self.spawn_mobj(x, y, z, mobj_type) {
            let turns = i32::from(spawnpoint.angle) / 45;
            let mo = &mut self.mobjs[new_mo.index()];
            mo.spawnpoint = spawnpoint;
            mo.angle = doom_core::angle::ANG45.wrapping_mul(turns as u32);
            if spawnpoint.options & MTF_AMBUSH != 0 {
                mo.flags |= MF_AMBUSH;
            }
            mo.reactiontime = 18;
        }
        self.remove_mobj(mobj_id);
    }

    /// `P_RunThinkers`: lazily drop removed thinkers and run live ones.
    pub fn run_thinkers(&mut self) {
        let mut i = 0;
        while i < self.thinkers.len() {
            let kind = self.thinkers[i].kind;
            let (removed, run) = match kind {
                ThinkerKind::Mobj(id) => (self.mobjs[id.index()].removed, true),
                ThinkerKind::Door(id) => (self.doors[id.index()].removed, true),
                ThinkerKind::Plat(id) => (self.plats[id.index()].removed, true),
                ThinkerKind::Floor(id) => (self.floors[id.index()].removed, true),
                ThinkerKind::Ceiling(id) => (self.ceilings[id.index()].removed, true),
                ThinkerKind::Light(id) => (self.lights[id.index()].removed, true),
            };
            if removed {
                self.thinkers.remove(i);
                continue;
            }
            if run {
                match kind {
                    ThinkerKind::Mobj(id) => self.mobj_thinker(id),
                    ThinkerKind::Door(id) => self.run_door(id),
                    ThinkerKind::Plat(id) => self.run_plat(id),
                    ThinkerKind::Floor(id) => self.run_floor(id),
                    ThinkerKind::Ceiling(id) => self.run_ceiling(id),
                    ThinkerKind::Light(id) => self.run_light(id),
                }
            }
            i += 1;
        }
    }

    /// `P_Ticker` subset: player thinking, thinkers, level time.
    pub fn tick(&mut self) {
        if self.paused {
            return;
        }
        if self.fast_init_pending && self.level.is_some() {
            // Savegame load (`G_InitFromSavegame` -> `G_InitNew`): reproduce
            // the saved game's effective fast/nightmare table state.
            self.apply_init_new_effects();
            self.fast_init_pending = false;
        }
        // C `G_Ticker` runs `ST_Ticker` after the previous tic's P_Ticker,
        // consuming one M_Random value. The oracle trace is emitted at the end
        // of P_Ticker, so consume the previous tic's status-bar random before
        // this tic's sound/game logic (but not before the very first tic).
        if self.leveltime > 0 {
            let _ = self.rng.m_random();
        }
        for player in 0..MAXPLAYERS {
            if self.player_in_game[player] {
                self.player_think(player);
            }
        }
        self.run_thinkers();
        self.update_specials();
        self.respawn_specials();
        self.leveltime += 1;
        self.gametic = self.gametic.wrapping_add(1);
        self.sound.gametic = self.gametic;
        let listener = self.listener_for_state();
        let origins = self.sound.active_origins();
        let points: Vec<(SoundOrigin, crate::sound::SoundPoint)> = origins
            .into_iter()
            .filter_map(|o| self.source_point_for_state(o).map(|p| (o, p)))
            .collect();
        self.sound.update_sounds_with(listener, &points);
    }
}
