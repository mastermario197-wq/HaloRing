//! Halo 4's Cortana terminals in place of Elden Ring's graces (user, 2026-11-11: "change graces to
//! halo 4 cortana terminals. theres little terminals in halo 4s game (with first person animations)
//! where chief takes the chip from behind his head and puts it in the terminal. I want terminals in
//! place of graces and for that animation to play when activating a grace").
//!
//! - Every grace the loaded maps place (CSWorldGeomMan parts named AEG099_060*) gets Halo 4's
//!   Forerunner Domain Terminal (pack world:h4_terminal) at its spot, at Chief's size.
//! - Activating a grace (Y to the game's prompt next to one) plays Chief pulling Cortana's chip from
//!   the back of his helmet and plugging it in (pack terminal:chief and terminal:chip: Requiem's tower
//!   scene, cin_m021_tower_010 shot 2), seen from his eyes: the camera rides his head bone. A grace
//!   not found yet gets Chief pressing the terminal's panel instead (shots 29 and 30, "touch").
//!
//! - The game's grace prompt ("Touch grace", "Rest at site of grace") is hidden and the HUD says
//!   "Press Y to upload Cortana" instead, in Halo's prompt style: the terminal model, drawn over the
//!   game's interface, covered the game's prompt box when Chief stood at it. Its action buttons get
//!   no text (ladder.rs `hide_action_texts`); the action stays.
//!
//! Game thread: `tick`, `on_interact`. Camera task: `camera`. Renderer: `draws`, `view`, `set_head`.
//! Test hook (settings file "terminaltest", read and deleted): "scan" logs the terminals near Chief,
//! "play" starts the sequence at the nearest one (a new grace's panel press; "playinsert": the upload), "banner [id]" shows the game's grace-found banner (or banner id)
//! ("TERMINAL ACTIVATED" with the mod's menu texts).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use eldenring::cs::{BlockId, CSWorldGeomIns, CSWorldGeomMan, PlayerIns};
use fromsoftware_shared::FromStatic;

use crate::combat::V3;
use crate::log;

/// The grace asset's map part name.
const GRACE_PREFIX: &str = "AEG099_060";
/// Terminals drawn within this distance (m).
const NEAR: f32 = 150.0;
/// Look for newly loaded graces this often (s).
const SCAN_SECS: f32 = 2.0;
/// A Y to the game's prompt this close to a terminal activates it (m).
const REACH: f32 = 4.0;
/// The upload's length when the data doesn't say: all of shot 2 (142 frames: Cortana switching on in
/// the slot at frame 100, then Chief's hand coming away and him stepping back). It stopped at 3.9 s
/// before, cutting that off under the fade (user, 2026-11-24: "they seem a bit glitchy and cut").
pub const INSERT_SECS: f32 = 142.0 / 30.0;
/// The upload's length: the pack's insert animation.
fn insert_secs() -> f32 {
    crate::viewmodel::terminal_anim_secs("insert").unwrap_or(INSERT_SECS)
}
/// The sequences' view, 96 degrees across: narrower than the mod's own wide gameplay camera (~121) and
/// wider than Halo 4's 78 (user, 2026-11-24: "its a bit too zoomed out", then at 78 "too zoomed in now";
/// the view also took in his chest armour below his eyes).
pub const FOV_H_DEG: f32 = 96.0;
/// The sequence camera's field of view (radians, top to bottom) at this aspect ratio.
pub fn fov(aspect: f32) -> f32 {
    2.0 * ((FOV_H_DEG.to_radians() * 0.5).tan() / aspect).atan()
}
/// Halo 4 Chief's eye height (wu), as the assassinations size him.
pub const EYE_WU: f32 = crate::sync::H4_EYE_WU;
/// The chip slot in the scene: this far ahead of Chief's first position (wu; the chip goes in at
/// frame 80, 0.60 wu ahead of his start). The sequence starts that far in front of the terminal.
const SLOT_AHEAD_WU: f32 = 0.60;
/// And this high above his feet then (wu; measured offline from terminal:chip's insert, frame 80:
/// 0.605 ahead, 0.417 up). He is raised or lowered so the chip meets the terminal's slot (user,
/// 2026-11-22: "sometimes chief inserts her a bit too low on the terminal": at his size the chip went
/// in about 1.03 m up, the plinth's slot is 1.2 m, the Domain Terminal's 1.27 m).
const SLOT_UP_WU: f32 = 0.417;
/// The sequence cuts in and out through black (s each way): the camera used to fly 0.35 s between the
/// player's view and Chief's eyes, through or around the terminal (user, 2026-11-14: "the halo 4 camera
/// being a bit funky with animations"; recordings touch1 / insert1).
const FADE_SECS: f32 = 0.3;
/// Black this long at the start before fading in (s).
const FADE_HOLD_SECS: f32 = 0.2;
/// The animation waits on its first frame while the view comes out of black, and holds its last while
/// it goes back in: the fades covered its start and end (Chief's hand going to the chip or the panel,
/// and coming away).
const LEAD_SECS: f32 = FADE_HOLD_SECS + FADE_SECS;
const TAIL_SECS: f32 = FADE_SECS;
/// When the last sequence ended (its fade back in).
static ENDED_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// Activations closer together than this are one (Y held, the game's own prompt repeating, and the
/// press handed on at the end).
const COOLDOWN_SECS: f32 = 6.0;
/// The Domain Terminal's interface: a niche in its concave front (model +X, the way it faces), this
/// far out from its centre and this high (m at Halo 4's size, scaled to Chief's; from renders of
/// its four sides: the front face is at +0.26 wu, the niche's middle about 0.5 wu up).
const NICHE_OUT_M: f32 = 0.45;
const NICHE_UP_M: f32 = 1.55;
/// The press handed to the game after the sequence lasts this long (s).
const INJECT_SECS: f32 = 0.25;
/// Pressing the panel: Halo 4's gameplay button push from Dawn (converter AddH4ButtonPush; user,
/// 2026-11-20: "the panel press is just all of his fingers touching the panel"), measured in Chief's
/// own frame from his start (root at the origin at frame 0): at the press (frames 24-32) his open left
/// hand's fingertips are this far ahead (wu; middle finger's last joint 0.312 + its tip), centred, so he
/// starts that far back from the interface; this high, so he is raised or lowered until they meet it;
/// his eyes (b_camera) at TOUCH_EYE_WU. Facing straight ahead (TOUCH_YAW_DEG 0; the tower scene's
/// pointing press, shots 29 / 30, faced 18 degrees off).
const TOUCH_AHEAD_WU: f32 = 0.322;
/// A lever's button: Halo 4's var3 push (user, 2026-11-22: "var3: fingertips"), measured the same way
/// (converter FINGER_DUMP_WORLD): the left index fingertip 0.334 wu ahead (+ its tip) and 0.401 up,
/// centred, held from frame 24 to 39.
const BUTTON_AHEAD_WU: f32 = 0.345;
const BUTTON_UP_WU: f32 = 0.401;
const TOUCH_UP_WU: f32 = 0.388;
const TOUCH_EYE_WU: f32 = 0.556;
pub const TOUCH_YAW_DEG: f32 = 0.0;
/// The press is well below his eyes (about 45 degrees down at arm's length): the view aims between
/// the hand (0) and level (1), so the hand comes up into the lower middle of the view as in Halo 4.
const TOUCH_GAZE_LEVEL: f32 = 0.3;
/// How far he may be raised (m) for an interface higher than his hand reaches (at Halo 4's size the
/// press is ~0.95 m up; the plinth's control ~1.45 m, the Domain Terminal's niche ~1.55 m).
const TOUCH_MAX_LIFT_M: f32 = 0.6;

#[derive(Clone, Debug)]
struct Grace {
    block: BlockId,
    local: V3,
    yaw_deg: f32,
    name: String,
    /// A boss's grace (in its arena, named after it): Halo 4's big Domain Terminal; the others get
    /// the small Forerunner plinth (user, 2026-11-11: "big terminal at boss graces, small at regular").
    boss: bool,
    /// Its BonfireWarpParam row's block and position there (an open-world grace's own small tile).
    row: (BlockId, V3),
    /// A boss grace's flags (0: none): its row's "discovered" and "cleared" flags, and its boss's
    /// defeat flag (GameAreaParam, the nearest boss in its map). Its terminal waits for one of them.
    flags: [u32; 3],
}

/// "m60_43_37_00" -> that block.
fn parse_block(s: &str) -> Option<BlockId> {
    let mut it = s.trim_start_matches('m').split('_').map(|p| p.parse::<u8>().ok());
    let (a, b, c, d) = (it.next()??, it.next()??, it.next()??, it.next()??);
    Some(BlockId::from_parts(a, b, c, d))
}

/// The graces of boss arenas, by their name text id (PlaceName; the grace's BonfireWarpParam
/// text_id1): the first grace of each legacy dungeon is its boss's (Godrick, Margit, the Elden Throne
/// twice, Rennala's library, Rykard, Malenia, Maliketh, Placidusax, Astel, Mohg's cocoon, the
/// Dragonkin Soldier, the Mimic Tear, Fia's champions, the Elden Beast), and the overworld's named
/// after their boss (Radahn, the Fire Giant, Makar); Shadow of the Erdtree's Divine Beast and Midra.
const BOSS_GRACE_NAMES: [i32; 23] = [
    100000, 100001, 110000, 110500, 120100, 120201, 120300, 120400, 120500, 130000, 130001, 140000, 140001, 150000, 160000,
    190000, 390000, 640014, 650008, 200000, 280002, 6920000, 6920001,
];

/// The grace's name text id: its BonfireWarpParam row, found by its map area and position.
fn grace_name_id(block: BlockId, local: V3) -> Option<i32> {
    use eldenring::cs::{BonfireWarpParam, SoloParamRepository};
    let repo = unsafe { SoloParamRepository::instance() }.ok()?;
    let mut best: Option<(f32, i32)> = None;
    for (_, r) in repo.rows::<BonfireWarpParam>() {
        if r.area_no() != block.area() || r.grid_x_no() != block.block() || r.grid_z_no() != block.region() {
            continue;
        }
        let d = dist([r.pos_x(), r.pos_y(), r.pos_z()], local);
        if d < 4.0 && best.is_none_or(|b| d < b.0) {
            best = Some((d, r.text_id1()));
        }
    }
    best.map(|b| b.1)
}

/// A grace's row flags: (discovered, cleared) (BonfireWarpParam eventflag_id, cleared_event_flag_id).
fn grace_flags(block: BlockId, local: V3) -> Option<(u32, u32)> {
    use eldenring::cs::{BonfireWarpParam, SoloParamRepository};
    let repo = unsafe { SoloParamRepository::instance() }.ok()?;
    let mut best: Option<(f32, u32, u32)> = None;
    for (_, r) in repo.rows::<BonfireWarpParam>() {
        if r.area_no() != block.area() || r.grid_x_no() != block.block() || r.grid_z_no() != block.region() {
            continue;
        }
        let d = dist([r.pos_x(), r.pos_y(), r.pos_z()], local);
        if d < 4.0 && best.is_none_or(|b| d < b.0) {
            best = Some((d, r.eventflag_id(), r.cleared_event_flag_id()));
        }
    }
    best.map(|b| (b.1, b.2))
}

/// The defeat flag of the boss nearest a grace in its map (GameAreaParam: each boss's map and
/// position). Overworld tiles (256 m) are compared by world position, so an arena in the next tile
/// still counts; elsewhere the map must match.
fn boss_flag_near(block: BlockId, local: V3) -> Option<u32> {
    use eldenring::cs::{GameAreaParam, SoloParamRepository};
    const TILE: f32 = 256.0;
    let repo = unsafe { SoloParamRepository::instance() }.ok()?;
    let overworld = matches!(block.area(), 60 | 61);
    let world = |b: u8, m: u8, p: V3| [b as f32 * TILE + p[0], p[1], m as f32 * TILE + p[2]];
    let here = world(block.block(), block.region(), local);
    let mut best: Option<(f32, u32)> = None;
    for (_, r) in repo.rows::<GameAreaParam>() {
        let flag = r.defeat_boss_flag_id();
        if flag == 0 || r.boss_map_area_no() != block.area() {
            continue;
        }
        let boss = [r.boss_pos_x(), r.boss_pos_y(), r.boss_pos_z()];
        let d = if overworld {
            dist(world(r.boss_map_block_no(), r.boss_map_map_no(), boss), here)
        } else if r.boss_map_block_no() == block.block() && r.boss_map_map_no() == block.region() {
            dist(boss, local)
        } else {
            continue;
        };
        if d < 150.0 && best.is_none_or(|b| d < b.0) {
            best = Some((d, flag));
        }
    }
    best.map(|b| b.1)
}

/// A boss grace's terminal stands once the boss is beaten (Elden Ring lights the grace then; user,
/// 2026-11-13: "the boss terminals spawn before the boss is defeated"): any of its flags set, or
/// no flag known for it.
fn boss_terminal_ready(g: &Grace) -> bool {
    use eldenring::cs::CSEventFlagMan;
    if g.flags.iter().all(|&f| f == 0) {
        return true;
    }
    let Ok(man) = (unsafe { CSEventFlagMan::instance() }) else { return true };
    g.flags.iter().any(|&f| f != 0 && man.virtual_memory_flag.get_flag(f))
}

fn log_boss_graces() {
    use eldenring::cs::{BonfireWarpParam, CSEventFlagMan, SoloParamRepository};
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else { return };
    let Ok(man) = (unsafe { CSEventFlagMan::instance() }) else { return };
    let set = |f: u32| f != 0 && man.virtual_memory_flag.get_flag(f);
    for (id, r) in repo.rows::<BonfireWarpParam>() {
        if !BOSS_GRACE_NAMES.contains(&r.text_id1()) {
            continue;
        }
        let Some(block) = parse_block(&format!("m{:02}_{:02}_{:02}_00", r.area_no(), r.grid_x_no(), r.grid_z_no())) else { continue };
        let local = [r.pos_x(), r.pos_y(), r.pos_z()];
        let (found, cleared) = grace_flags(block, local).unwrap_or((0, 0));
        let boss = boss_flag_near(block, local).unwrap_or(0);
        let g = Grace { block, local, yaw_deg: 0.0, name: String::new(), boss: true, row: (block, local), flags: [found, cleared, boss] };
        log(&format!(
            "TERMINAL TEST: boss grace row {id} (name {}) m{:02}_{:02}_{:02}: discovered {found} {}, cleared {cleared} {}, boss {boss} {} -> {}",
            r.text_id1(), r.area_no(), r.grid_x_no(), r.grid_z_no(),
            set(found), set(cleared), set(boss),
            if boss_terminal_ready(&g) { "terminal up" } else { "waits" }
        ));
    }
}

/// A terminal to draw: where it stands (physics space), the way it faces, and which kind.
#[derive(Clone, Copy, Debug)]
pub struct Term {
    pub pos: V3,
    pub dir: V3,
    pub boss: bool,
}

#[derive(Default)]
struct State {
    last_scan: Option<Instant>,
    graces: Vec<Grace>,
    last_activation: Option<Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// The graces' action buttons ("Touch grace" 1800 and "Rest at site of grace" 1810: rows 6100 and
/// 6101 in 1.17.1), their prompts hidden.
static GRACE_ROWS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
const GRACE_TEXTS: [i32; 2] = [1800, 1810];

/// A grace's action is in reach (the Y goes to the game, or to the terminal first: input.rs).
pub fn grace_in_reach() -> bool {
    GRACE_IN_REACH.load(Ordering::Relaxed)
}
/// `grace_in_reach`, measured each frame on the game thread (input and the HUD run on others).
static GRACE_IN_REACH: AtomicBool = AtomicBool::new(false);

/// The HUD's prompt at a terminal.
pub fn prompt() -> Option<&'static str> {
    if !(grace_in_reach() && crate::input::in_gameplay() && !active() && !crate::restmenu::open() && !AT_ROUNDTABLE.load(Ordering::Relaxed)) {
        return None;
    }
    if REFUSED_AT.try_lock().ok().and_then(|r| *r).is_some_and(|t| t.elapsed().as_secs_f32() < REFUSED_SECS) {
        return Some("Enemies nearby: the terminal can't be used");
    }
    // A grace not found yet: Chief presses its panel (no upload).
    let rest = crate::ladder::action_in_reach().is_some_and(|a| REST_ROWS.lock().is_ok_and(|r| r.contains(&a)));
    Some(if rest { "Press Y to upload Cortana" } else { "Press Y to activate terminal" })
}

/// The "TERMINAL ACTIVATED" banner. Elden Ring's own (LOST GRACE DISCOVERED, its text the mod's) is
/// drawn into the frame before the mod's 3D pass, so the terminal model up close covered it (user,
/// 2026-11-20: "its hidden behind them"): gamesound.rs skips the game's and the HUD draws this one,
/// over the models, as the prompt already is.
static BANNER_AT: Mutex<Option<Instant>> = Mutex::new(None);
pub const BANNER_TEXT: &str = "TERMINAL ACTIVATED";
const BANNER_IN_SECS: f32 = 0.35;
const BANNER_HOLD_SECS: f32 = 3.2;
const BANNER_OUT_SECS: f32 = 1.0;

/// The game asked for its grace-found banner.
pub fn banner_shown() {
    if let Ok(mut b) = BANNER_AT.lock() {
        *b = Some(Instant::now());
    }
}

/// The banner's opacity while it shows (fades in, holds, fades out).
pub fn banner() -> Option<f32> {
    let t = BANNER_AT.try_lock().ok().and_then(|b| *b)?.elapsed().as_secs_f32();
    let a = if t < BANNER_IN_SECS {
        t / BANNER_IN_SECS
    } else if t < BANNER_HOLD_SECS {
        1.0
    } else {
        1.0 - (t - BANNER_HOLD_SECS) / BANNER_OUT_SECS
    };
    (a > 0.0).then_some(a.min(1.0))
}

/// The game refused the grace's Y (enemies about): when, for the prompt's message.
static REFUSED_AT: Mutex<Option<Instant>> = Mutex::new(None);
const REFUSED_SECS: f32 = 4.0;
/// Terminals to draw.
static DRAWS: Mutex<Vec<Term>> = Mutex::new(Vec::new());

#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Where Chief's first position is (feet, physics space) and the way he faces.
    pub origin: V3,
    pub fwd: V3,
    /// The chip slot the view looks at (physics space).
    pub slot: V3,
    /// The animation's time (s; 0..secs, held at either end through the fades).
    pub t: f32,
    /// The animation's length (s).
    pub secs: f32,
    /// Time since the sequence started (s; LEAD_SECS + secs + TAIL_SECS in all).
    pub clock: f32,
    pub id: u32,
    /// Chief takes Cortana's chip back (leaving the rest menu) instead of uploading her.
    pub take: bool,
    /// A grace not found yet: Chief presses the terminal's panel (Halo 4's "touch", then "touch_end")
    /// instead of uploading Cortana (user, 2026-11-14: "change the getting grace animation to halo 4s
    /// 'pushing fingers on a touchscreen panel' animation. once the grace has been activated it will
    /// resume to putting cortana in the terminal animation").
    pub touch: bool,
    /// A lever's button (lever.rs): Halo 4's var3 push ("button"), not the panel's open hand.
    pub button: bool,
    /// Where Cortana's hologram stands (the plinth's top; the Domain Terminal's niche).
    pub holo: V3,
}

struct Seq {
    start: Instant,
    view: View,
    /// Uploaded at "Rest at site of grace": the rest menu follows (restmenu.rs).
    rest: bool,
    /// A lever's button (lever.rs): the game took the Y at once, nothing is handed on at the end.
    lever: bool,
}

/// The graces' "Rest at site of grace" action buttons (row 6101 in 1.17.1).
static REST_ROWS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// Roundtable Hold (m11_10): its grace keeps Elden Ring's look, prompt and menu (user, 2026-11-11:
/// "get rid of roundtable holds terminal. thats the only grace i dont want a terminal at").
fn is_roundtable(b: BlockId) -> bool {
    b.area() == 11 && b.block() == 10
}
/// Chief is in Roundtable Hold (the game's grace prompts are shown there).
static AT_ROUNDTABLE: AtomicBool = AtomicBool::new(false);

/// The grace prompts' texts back (`show`: in Roundtable Hold) or hidden again.
fn show_grace_prompts(show: bool) {
    use eldenring::cs::{ActionButtonParam, SoloParamRepository};
    let Ok(repo) = (unsafe { SoloParamRepository::instance_mut() }) else { return };
    let rows = GRACE_ROWS.lock().map(|r| r.clone()).unwrap_or_default();
    let rest = REST_ROWS.lock().map(|r| r.clone()).unwrap_or_default();
    for id in rows {
        if let Some(r) = repo.get_mut::<ActionButtonParam>(id) {
            let text = if !show { -1 } else if rest.contains(&id) { GRACE_TEXTS[1] } else { GRACE_TEXTS[0] };
            r.set_text_id(text);
        }
    }
}


static SEQ: Mutex<Option<Seq>> = Mutex::new(None);
/// After the sequence: the grace's Y goes to the game until then.
static INJECT_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
/// The press handed to the game: when, and how many times again. If the game hasn't started its grace
/// animation (a000_06xxxx) this long after, and the grace is still in reach, it is pressed again (user,
/// 2026-11-11: "didnt even activate that time", then "just worked").
static INJECT_CHECK: Mutex<Option<(Instant, u8)>> = Mutex::new(None);
const INJECT_RETRY_SECS: f32 = 1.2;
const INJECT_RETRIES: u8 = 2;
static COUNT: AtomicU32 = AtomicU32::new(0);
/// Chief's head in the sequence (renderer -> camera): (sequence id, eye position, forward, up).
static HEAD: Mutex<Option<(u32, V3, V3, V3)>> = Mutex::new(None);

fn dist(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn scan() -> Vec<Grace> {
    let mut out = Vec::new();
    let Ok(man) = (unsafe { CSWorldGeomMan::instance() }) else { return out };
    for pair in man.blocks.iter() {
        let (block, data) = (&pair.first, &pair.second);
        for geom in data.geom_ins_vector.iter() {
            let geom: &CSWorldGeomIns = geom;
            let Some((name, f)) = crate::ladder::msb_transform(geom) else { continue };
            // The open world's parts are named after their own small tile and kept in a big one
            // ("m60_43_37_00-AEG099_060_9000" in m60_10_09_02): Limgrave had no terminals (user,
            // 2026-11-11: "limgrave is missing its terminals").
            let (own, part) = match name.split_once('-') {
                Some((tile, part)) => (parse_block(tile), part),
                None => (None, name.as_str()),
            };
            if part.starts_with(GRACE_PREFIX) && !is_roundtable(*block) {
                let local = [f[0], f[1], f[2]];
                // Its grace's row is by its own tile: the position moved into that tile's frame.
                let (row_block, row_local) = match own.zip(crate::ladder::tile_centre(*block)).and_then(|(t, c)| Some((t, c, crate::ladder::tile_centre(t)?))) {
                    Some((t, big, small)) => (t, [local[0] + big[0] - small[0], local[1], local[2] + big[1] - small[1]]),
                    None => (*block, local),
                };
                let boss = grace_name_id(row_block, row_local).is_some_and(|id| BOSS_GRACE_NAMES.contains(&id));
                let flags = if boss {
                    let (found, cleared) = grace_flags(row_block, row_local).unwrap_or((0, 0));
                    [found, cleared, boss_flag_near(row_block, row_local).unwrap_or(0)]
                } else {
                    [0; 3]
                };
                out.push(Grace { block: *block, local, yaw_deg: f[4], name: name.clone(), boss, row: (row_block, row_local), flags });
            }
        }
    }
    out
}

/// Every frame (game thread): finds the graces and places their terminals.
/// The grace's own light off, so only the terminal shows (user, 2026-11-11: "can we get rid of the
/// grace model and only show a terminal in place?"): the grace asset's model effects
/// (AssetModelSfxParam rows named after AEG099_060) and the unlit graces' glow (BonfireWarpParam
/// no-ignition effects). In memory, before the maps load: graces placed after this have no light.
static LIGHT_HIDDEN: AtomicBool = AtomicBool::new(false);

/// AssetModelSfxParam rows that belong to the grace asset (99060, or 99060 followed by digits).
fn is_grace_sfx_row(id: u32) -> bool {
    id == 99060 || id / 10 == 99060 || id / 100 == 99060 || id / 1000 == 99060
}

fn sfx_ids(r: &eldenring::param::ASSET_MODEL_SFX_PARAM_ST) -> [i32; 8] {
    [r.sfx_id_0(), r.sfx_id_1(), r.sfx_id_2(), r.sfx_id_3(), r.sfx_id_4(), r.sfx_id_5(), r.sfx_id_6(), r.sfx_id_7()]
}

fn hide_grace_light() {
    use eldenring::cs::{AssetModelSfxParam, BonfireWarpParam, SoloParamRepository};
    if LIGHT_HIDDEN.load(Ordering::Relaxed) {
        return;
    }
    let Ok(repo) = (unsafe { SoloParamRepository::instance_mut() }) else { return };
    let rows: Vec<u32> = repo.rows::<AssetModelSfxParam>().map(|(id, _)| id).filter(|&id| is_grace_sfx_row(id)).collect();
    let warps: Vec<u32> = repo.rows::<BonfireWarpParam>().map(|(id, _)| id).collect();
    if warps.is_empty() {
        return; // params not loaded yet
    }
    let mut cleared = Vec::new();
    for id in rows {
        if let Some(r) = repo.get_mut::<AssetModelSfxParam>(id) {
            cleared.push(format!("{id} {:?}", sfx_ids(r)));
            r.set_sfx_id_0(-1);
            r.set_sfx_id_1(-1);
            r.set_sfx_id_2(-1);
            r.set_sfx_id_3(-1);
            r.set_sfx_id_4(-1);
            r.set_sfx_id_5(-1);
            r.set_sfx_id_6(-1);
            r.set_sfx_id_7(-1);
        }
    }
    let mut unlit = 0;
    for id in warps {
        if let Some(r) = repo.get_mut::<BonfireWarpParam>(id) {
            if r.no_ignition_sfx_id_0() > 0 || r.no_ignition_sfx_id_1() > 0 {
                r.set_no_ignition_sfx_id_0(-1);
                r.set_no_ignition_sfx_id_1(-1);
                unlit += 1;
            }
        }
    }
    LIGHT_HIDDEN.store(true, Ordering::Relaxed);
    log(&format!(
        "TERMINAL: the graces' own light off: asset effects {} ; unlit glow of {unlit} grace(s)",
        if cleared.is_empty() { "(no AssetModelSfxParam row for AEG099_060)".to_string() } else { cleared.join(", ") }
    ));
}

/// Test hook "sfx": AssetModelSfxParam rows whose id has 9906 in it, with their effects.
fn log_sfx_rows() {
    use eldenring::cs::{AssetModelSfxParam, SoloParamRepository};
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else { return };
    let all: Vec<String> = repo
        .rows::<AssetModelSfxParam>()
        .filter(|(id, _)| id.to_string().contains("9906"))
        .map(|(id, r)| format!("{id} {:?}", sfx_ids(r)))
        .collect();
    log(&format!("TERMINAL TEST: AssetModelSfxParam rows with 9906: {}", all.join(", ")));
}

pub fn tick() {
    hide_grace_light();
    let Ok(mut guard) = STATE.try_lock() else { return };
    let st = guard.get_or_insert_with(State::default);
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else {
        if let Ok(mut d) = DRAWS.lock() {
            d.clear();
        }
        GRACE_IN_REACH.store(false, Ordering::Relaxed);
        return;
    };
    GRACE_IN_REACH.store(crate::ladder::in_reach_of(&GRACE_ROWS), Ordering::Relaxed);
    if let Ok(mut c) = INJECT_CHECK.try_lock() {
        if let Some((at, tries)) = *c {
            let anim = crate::movement::current_anim_id();
            if (60000..70000).contains(&anim) {
                *c = None; // the game took it
            } else if at.elapsed().as_secs_f32() >= INJECT_RETRY_SECS {
                if tries < INJECT_RETRIES && grace_in_reach() {
                    log(&format!("TERMINAL: the game didn't take the grace's Y (animation {anim}): pressing again"));
                    if let Ok(mut i) = INJECT_UNTIL.lock() {
                        *i = Some(Instant::now() + std::time::Duration::from_secs_f32(INJECT_SECS));
                    }
                    *c = Some((Instant::now(), tries + 1));
                } else {
                    // Still not taken with the grace in reach: Elden Ring refuses graces with enemies
                    // about (user, 2026-11-15: the panel press played again and again in a fight).
                    if grace_in_reach() {
                        log(&format!("TERMINAL: the game refused the grace (animation {anim}): enemies nearby?"));
                        if let Ok(mut r) = REFUSED_AT.lock() {
                            *r = Some(Instant::now());
                        }
                    }
                    *c = None;
                }
            }
        }
    }
    let now = Instant::now();
    if st.last_scan.is_none_or(|t| now.duration_since(t).as_secs_f32() >= SCAN_SECS) {
        st.last_scan = Some(now);
        let found = scan();
        if found.len() != st.graces.len() {
            log(&format!("TERMINAL: {} grace(s) in the loaded maps get Cortana terminals", found.len()));
        }
        st.graces = found;
        let at_rt = is_roundtable(player.current_block_id);
        if at_rt != AT_ROUNDTABLE.swap(at_rt, Ordering::Relaxed) {
            show_grace_prompts(at_rt);
            log(&format!("TERMINAL: {}", if at_rt { "Roundtable Hold: its grace keeps Elden Ring's prompt and menu" } else { "left Roundtable Hold: grace prompts hidden again" }));
        }
        let mut hidden = if at_rt { Vec::new() } else { crate::ladder::hide_action_texts(&GRACE_TEXTS[..1], &GRACE_ROWS) };
        let rest = if at_rt { Vec::new() } else { crate::ladder::hide_action_texts(&GRACE_TEXTS[1..], &GRACE_ROWS) };
        if !rest.is_empty() {
            if let Ok(mut r) = REST_ROWS.lock() {
                r.extend(rest.iter().copied());
            }
        }
        hidden.extend(rest);
        if !hidden.is_empty() {
            log(&format!("TERMINAL: the game's grace prompts hidden (action buttons {hidden:?}); the HUD shows Upload Cortana"));
        }
    }
    let p = &player.chr_ins.modules.physics.position;
    let me = [p.0, p.1, p.2];
    let mut draws = Vec::new();
    for g in &st.graces {
        if g.boss && !boss_terminal_ready(g) {
            continue;
        }
        if let Some(pos) = crate::ladder::block_to_phys_any(&player, g.block, g.local) {
            if dist(pos, me) <= NEAR {
                let yaw = g.yaw_deg.to_radians();
                draws.push(Term { pos, dir: [yaw.sin(), 0.0, yaw.cos()], boss: g.boss });
            }
        }
    }

    // Test hook.
    let path = crate::paths::settings("terminaltest");
    if let Ok(text) = std::fs::read_to_string(&path) {
        let _ = std::fs::remove_file(&path);
        match text.trim() {
            // The game's "LOST GRACE DISCOVERED" banner (the mod's text: "TERMINAL ACTIVATED"), or with a
            // number any of its banners ("banner 4": ENEMY FELLED, 1/2/3 the others, 22 GOD SLAIN: the
            // mod's THREAT NEUTRALIZED / FIGHT FINISHED).
            t if t == "banner" || t.starts_with("banner ") => {
                let id = t[6..].trim().parse::<i32>().unwrap_or(eldenring::cs::STATUS_MESSAGE_LOST_GRACE_DISCOVERED);
                if let Ok(mm) = unsafe { eldenring::cs::CSMenuManImp::instance_mut() } {
                    let shown = mm.display_status_message(id);
                    log(&format!("TERMINAL TEST: banner {id} shown: {shown}"));
                }
            }
            "sfx" => log_sfx_rows(),
            // The nearest grace forgotten (its discovered flag cleared), to find it again: the
            // new-terminal press and its banner.
            "forget" => {
                let near = st.graces.iter().filter_map(|g| Some((dist(crate::ladder::block_to_phys_any(&player, g.block, g.local)?, me), g))).min_by(|a, b| a.0.total_cmp(&b.0));
                match near.and_then(|(d, g)| Some((d, grace_flags(g.block, g.local)?))) {
                    Some((d, (flag, _))) if flag != 0 => {
                        if let Ok(flags) = unsafe { eldenring::cs::CSEventFlagMan::instance_mut() } {
                            flags.virtual_memory_flag.set_flag(flag, false);
                            log(&format!("TERMINAL TEST: grace {d:.1} m away forgotten (flag {flag} cleared)"));
                        }
                    }
                    _ => log("TERMINAL TEST: no grace with a discovered flag near Chief"),
                }
            }
            // Every boss grace in the game's table: the flags its terminal waits for, and whether set.
            "bosses" => log_boss_graces(),
            "play" => match nearest(&draws, me) {
                Some(t) => start(me, t, false, true),
                None => log("TERMINAL TEST: no terminal near Chief"),
            },
            // The upload (chip) sequence, as at a found grace.
            "playinsert" => match nearest(&draws, me) {
                Some(t) => start(me, t, false, false),
                None => log("TERMINAL TEST: no terminal near Chief"),
            },
            // Every map object within 40 m of Chief, by name (what a grace is called where none was found).
            "near" => {
                let Ok(man) = (unsafe { CSWorldGeomMan::instance() }) else { return };
                let mut found = Vec::new();
                for pair in man.blocks.iter() {
                    let (block, data) = (&pair.first, &pair.second);
                    for geom in data.geom_ins_vector.iter() {
                        let geom: &CSWorldGeomIns = geom;
                        let Some((name, f)) = crate::ladder::msb_transform(geom) else { continue };
                        if let Some(q) = crate::ladder::block_to_phys_any(&player, *block, [f[0], f[1], f[2]]) {
                            let d = dist(q, me);
                            if d < 40.0 {
                                found.push((d, format!("{name} in m{:02}_{:02}_{:02}_{:02} {d:.1} m", block.area(), block.block(), block.region(), block.index())));
                            }
                        }
                    }
                }
                found.sort_by(|a, b| a.0.total_cmp(&b.0));
                log(&format!("TERMINAL TEST: {} objects within 40 m", found.len()));
                for (_, s) in found.iter().take(60) {
                    log(&format!("TERMINAL TEST:   {s}"));
                }
            }
            _ => {
                log(&format!("TERMINAL TEST: {} grace(s) loaded, {} within {NEAR:.0} m", st.graces.len(), draws.len()));
                // The player's block: its origin from his block position, and the game's block centre.
                let pb = player.current_block_id;
                let bp = &player.block_position;
                log(&format!(
                    "TERMINAL TEST: Chief in m{:02}_{:02}_{:02}_{:02}: block origin ({:.1}, {:.1}, {:.1}), game's block centre {:?}",
                    pb.area(),
                    pb.block(),
                    pb.region(),
                    pb.index(),
                    p.0 - bp.x,
                    p.1 - bp.y,
                    p.2 - bp.z,
                    crate::ladder::block_centre(pb)
                ));
                for g in &st.graces {
                    let pos = crate::ladder::block_to_phys_any(&player, g.block, g.local);
                    log(&format!(
                        "TERMINAL TEST: {}{} (name id {:?}) in m{:02}_{:02}_{:02}_{:02} (block centre {:?}) at ({:.1}, {:.1}, {:.1}) yaw {:.0}{}",
                        g.name,
                        if g.boss { format!(" BOSS flags {:?} {}", g.flags, if boss_terminal_ready(g) { "(up)" } else { "(waits for the boss)" }) } else { String::new() },
                        grace_name_id(g.row.0, g.row.1),
                        g.block.area(),
                        g.block.block(),
                        g.block.region(),
                        g.block.index(),
                        crate::ladder::block_centre(g.block),
                        g.local[0],
                        g.local[1],
                        g.local[2],
                        g.yaw_deg,
                        pos.map_or(String::new(), |q| format!(", {:.1} m away", dist(q, me)))
                    ));
                }
            }
        }
    }
    if let Ok(mut d) = DRAWS.lock() {
        *d = draws;
    }
}

fn nearest(draws: &[Term], me: V3) -> Option<Term> {
    draws.iter().copied().min_by(|a, b| dist(a.pos, me).total_cmp(&dist(b.pos, me)))
}

/// The terminals to draw (renderer).
pub fn draws() -> Vec<Term> {
    DRAWS.try_lock().map(|d| d.clone()).unwrap_or_default()
}

/// The plinth (regular graces) is drawn this much over Chief's size, so its top is where the upload
/// animation brings the chip (its own height: 1.205 m at Halo 4's size).
pub const PLINTH_SCALE: f32 = 1.25;
const PLINTH_TOP_M: f32 = 1.205;

/// Where Cortana's chip goes in: the Domain Terminal's niche, or the top of the plinth.
/// And where Cortana's hologram stands: the plinth's m_top_stand marker (its top's centre), or the
/// Domain Terminal's niche.
fn slot_of(t: Term, sf: f32) -> (V3, V3) {
    if t.boss || !crate::viewmodel::has_pack_entry("world:h4_plinth") {
        let s = [t.pos[0] + t.dir[0] * NICHE_OUT_M * sf, t.pos[1] + NICHE_UP_M * sf, t.pos[2] + t.dir[2] * NICHE_OUT_M * sf];
        (s, s)
    } else {
        // The plinth's m_control marker: its interface, on its -X face near the top (the plinth is
        // drawn with -X towards Chief; viewmodel.rs). User, 2026-11-11: "i also seem to be inserting
        // cortana at the wrong side of the terminal".
        let k = PLINTH_SCALE * sf;
        let slot = [t.pos[0] + t.dir[0] * PLINTH_SLOT_OUT_M * k, t.pos[1] + PLINTH_SLOT_UP_M * k, t.pos[2] + t.dir[2] * PLINTH_SLOT_OUT_M * k];
        (slot, [t.pos[0], t.pos[1] + PLINTH_TOP_M * k, t.pos[2]])
    }
}
/// The plinth's markers (m at Halo 4's size): m_control (-0.128, 0, 0.382 wu), m_top_stand (0, 0, 0.397).
const PLINTH_SLOT_OUT_M: f32 = 0.389;
const PLINTH_SLOT_UP_M: f32 = 1.166;

/// Y for the game's interact prompt (input.rs): next to a terminal, that is activating its grace
/// (touching a new one, or resting). Returns true when the sequence starts: the press is held back
/// and handed to the game at its end (`inject_y`).
pub fn on_interact() -> bool {
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return false };
    let p = &player.chr_ins.modules.physics.position;
    let me = [p.0, p.1, p.2];
    let draws = draws();
    let Some(term) = nearest(&draws, me).filter(|t| dist(t.pos, me) <= REACH) else { return false };
    // Only for the grace itself: with another of the game's actions in reach (a boss's fog wall a few
    // metres from its grace, a door, a person), Y is that action's (user, 2026-11-14: "i found a
    // problem enetring boss fog walls"; Y within REACH of a terminal started Cortana's upload).
    if let Some(action) = crate::ladder::action_in_reach() {
        let grace = GRACE_ROWS.lock().is_ok_and(|r| r.contains(&action)) || REST_ROWS.lock().is_ok_and(|r| r.contains(&action));
        if !grace {
            log(&format!("TERMINAL: Y is for the game's action {action} in reach (not the grace): no upload"));
            return false;
        }
    }
    {
        let Ok(mut guard) = STATE.lock() else { return false };
        let st = guard.get_or_insert_with(State::default);
        if st.last_activation.is_some_and(|t| t.elapsed().as_secs_f32() < COOLDOWN_SECS) {
            return false;
        }
        st.last_activation = Some(Instant::now());
    }
    let rest = crate::ladder::action_in_reach().is_some_and(|a| REST_ROWS.lock().is_ok_and(|r| r.contains(&a)));
    start(me, term, rest, true);
    true
}

/// The grace's Y goes to the game now (input.rs presses it): the sequence just ended.
pub fn inject_y() -> bool {
    INJECT_UNTIL.try_lock().ok().and_then(|g| *g).is_some_and(|t| Instant::now() < t)
}

/// Starts Chief's side: he stands in front of the terminal's face (`facing`: the way its front points),
/// SLOT_AHEAD_WU (at his size) back from its interface, facing it.
fn start(me: V3, term: Term, rest: bool, allow_touch: bool) {
    let (terminal, facing) = (term.pos, term.dir);
    let l = [terminal[0] - me[0], terminal[2] - me[2]];
    let l = l[0].hypot(l[1]);
    let fwd = [-facing[0], 0.0, -facing[2]];
    let k = crate::viewmodel::eye_height().unwrap_or(1.55) / EYE_WU;
    let sf = crate::movement::size_factor().clamp(0.5, 1.2);
    let ground = terminal[1];
    let (slot, holo) = slot_of(term, sf);
    // A new grace: the panel press, when the data has it (Setup's Halo 4 step).
    // ("touch_end" was the tower scene's second shot; Dawn's push is one animation.)
    let touch_secs = (!rest && allow_touch)
        .then(|| Some(crate::viewmodel::terminal_anim_secs("touch")? + crate::viewmodel::terminal_anim_secs("touch_end").unwrap_or(0.0)))
        .flatten();
    let touch = touch_secs.is_some();
    let secs = touch_secs.unwrap_or_else(insert_secs);
    let back = if touch { TOUCH_AHEAD_WU } else { SLOT_AHEAD_WU } * k;
    let mut origin = [slot[0] - fwd[0] * back, ground, slot[2] - fwd[2] * back];
    // The view looks at the slot; pressing the panel, part way between his hand and level.
    let mut slot = slot;
    if touch {
        let drop = (TOUCH_UP_WU * k - (slot[1] - ground)).clamp(-TOUCH_MAX_LIFT_M, 0.7);
        origin[1] = ground - drop;
        slot[1] = origin[1] + TOUCH_UP_WU * k + (TOUCH_EYE_WU - TOUCH_UP_WU) * k * TOUCH_GAZE_LEVEL;
    } else {
        // The chip meets the slot (the view still looks at the slot).
        let drop = (SLOT_UP_WU * k - (slot[1] - ground)).clamp(-TOUCH_MAX_LIFT_M, 0.7);
        origin[1] = ground - drop;
    }
    let id = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    log(&format!(
        "TERMINAL: Chief {} ({:.1} m from the terminal, {secs:.1} s): feet ({:.1}, {:.1}, {:.1}), terminal ({:.1}, {:.1}, {:.1}), slot ({:.1}, {:.1}, {:.1}), start ({:.1}, {:.1}, {:.1})",
        if touch { "presses the terminal's panel (a new grace)" } else { "uploads Cortana" },
        l, me[0], me[1], me[2], terminal[0], terminal[1], terminal[2], slot[0], slot[1], slot[2], origin[0], origin[1], origin[2]
    ));
    if let Ok(mut s) = SEQ.lock() {
        *s = Some(Seq { start: Instant::now(), view: View { origin, fwd, slot, t: 0.0, secs, clock: 0.0, id, take: false, touch, button: false, holo }, rest, lever: false });
    }
}

/// A Halo 4 button pressed (lever.rs): Chief's press, his hand meeting `press` on a panel facing
/// `facing`, standing on `ground`, seen from his eyes as at a new grace: Halo 4's button push (var3)
/// at a lever's button, the panel's open hand (`panel`: a waygate). The game has the Y already (its
/// lever pulls, its waygate takes him, under the sequence), so nothing is handed on at the end. False
/// when the press isn't in the data or a sequence is under way.
pub fn start_press(me: V3, press: V3, facing: V3, ground: f32, panel: bool) -> bool {
    // Halo 4's button push (var3, "button") when the data has it, else the panel's open hand.
    let button_secs = if panel { None } else { crate::viewmodel::terminal_anim_secs("button") };
    let (button, secs, ahead, up) = match button_secs {
        Some(s) => (true, s, BUTTON_AHEAD_WU, BUTTON_UP_WU),
        None => match crate::viewmodel::terminal_anim_secs("touch") {
            Some(s) => (false, s, TOUCH_AHEAD_WU, TOUCH_UP_WU),
            None => return false,
        },
    };
    if SEQ.try_lock().map_or(true, |s| s.is_some()) {
        return false;
    }
    let f = norm([facing[0], 0.0, facing[2]]);
    let fwd = [-f[0], 0.0, -f[2]];
    let k = crate::viewmodel::eye_height().unwrap_or(1.55) / EYE_WU;
    let back = ahead * k;
    let drop = (up * k - (press[1] - ground)).clamp(-TOUCH_MAX_LIFT_M, 0.7);
    let origin = [press[0] - fwd[0] * back, ground - drop, press[2] - fwd[2] * back];
    let slot = [press[0], origin[1] + up * k + (TOUCH_EYE_WU - up) * k * TOUCH_GAZE_LEVEL, press[2]];
    let id = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    log(&format!(
        "TERMINAL: Chief presses {} ({:.1} m away, {secs:.1} s): at ({:.2}, {:.2}, {:.2}), start ({:.2}, {:.2}, {:.2}), raised {:.2} m",
        if panel { "into a waygate" } else { "a lever's button" },
        dist(me, press), press[0], press[1], press[2], origin[0], origin[1], origin[2], -drop
    ));
    let Ok(mut s) = SEQ.lock() else { return false };
    *s = Some(Seq { start: Instant::now(), view: View { origin, fwd, slot, t: 0.0, secs, clock: 0.0, id, take: false, touch: true, button, holo: press }, rest: false, lever: true });
    true
}

/// Leaving the rest menu: Chief takes Cortana's chip out of the terminal and puts it back in his
/// helmet: the upload played backwards (viewmodel.rs terminal_draw), where he uploaded her.
pub fn start_take(origin: V3, fwd: V3, slot: V3) {
    let secs = insert_secs();
    let id = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    log(&format!("TERMINAL: Chief takes Cortana back ({secs:.1} s)"));
    if let Ok(mut s) = SEQ.lock() {
        *s = Some(Seq { start: Instant::now(), view: View { origin, fwd, slot, t: 0.0, secs, clock: 0.0, id, take: true, touch: false, button: false, holo: slot }, rest: false, lever: false });
    }
    if let Ok(mut g) = STATE.lock() {
        if let Some(st) = g.as_mut() {
            st.last_activation = Some(Instant::now());
        }
    }
}

/// The sequence showing now, if any.
pub fn view() -> Option<View> {
    let mut st = SEQ.try_lock().ok()?;
    let s = st.as_mut()?;
    let clock = s.start.elapsed().as_secs_f32();
    if clock >= LEAD_SECS + s.view.secs + TAIL_SECS {
        let (v, rest, lever) = (s.view, s.rest, s.lever);
        *st = None;
        if let Ok(mut e) = ENDED_AT.lock() {
            *e = Some(Instant::now());
        }
        if lever {
            log("TERMINAL: press over (a lever's button or a waygate)");
            return None;
        }
        if v.take {
            log("TERMINAL: Cortana is back with Chief");
            return None;
        }
        log(if v.touch { "TERMINAL: panel pressed (the grace is found)" } else { "TERMINAL: Cortana uploaded" });
        if let Ok(mut i) = INJECT_UNTIL.lock() {
            *i = Some(Instant::now() + std::time::Duration::from_secs_f32(INJECT_SECS));
        }
        if let Ok(mut c) = INJECT_CHECK.lock() {
            *c = Some((Instant::now(), 0));
        }
        if rest {
            crate::restmenu::begin(v.origin, v.fwd, v.slot, v.holo);
        }
        return None;
    }
    Some(at(s.view, clock))
}

/// The sequence `clock` seconds in: the animation held on its first frame through the fade in and on
/// its last through the fade out.
fn at(v: View, clock: f32) -> View {
    View { clock, t: (clock - LEAD_SECS).clamp(0.0, v.secs), ..v }
}

/// The sequence as the camera placed it this frame (renderer): Chief's body is drawn at the very time
/// the camera put his eyes at, so the view and his arms don't drift a frame apart.
pub fn frame_view() -> Option<View> {
    let v = view()?;
    let cam = FRAME_CLOCK.try_lock().ok().and_then(|c| *c).filter(|c| c.0 == v.id);
    Some(cam.map_or(v, |c| at(v, c.1)))
}

/// The camera's sequence time this frame: (sequence id, clock).
static FRAME_CLOCK: Mutex<Option<(u32, f32)>> = Mutex::new(None);

pub fn active() -> bool {
    view().is_some()
}

/// How black the screen is for the sequence's cuts (0..1): out of black as it starts, into black for
/// its last FADE_SECS, out of black again once the game's view is back. None when clear.
pub fn cover() -> Option<f32> {
    let a = match view() {
        Some(v) => {
            // Black until the renderer has measured his eyes (a few frames: the view is still the
            // player's until then), then a short hold and the fade in.
            let ready = HEAD.try_lock().ok().and_then(|h| *h).is_some_and(|h| h.0 == v.id);
            // (Never more than a second: with nothing drawn, the player's own view.)
            let a_in = if ready || v.clock > 1.0 { 1.0 - (v.clock - FADE_HOLD_SECS) / FADE_SECS } else { 1.0 };
            a_in.max((v.clock - (LEAD_SECS + v.secs)) / TAIL_SECS)
        }
        None => 1.0 - ENDED_AT.try_lock().ok().and_then(|e| *e).map_or(f32::MAX, |e| e.elapsed().as_secs_f32()) / FADE_SECS,
    };
    (a > 0.0).then(|| a.min(1.0))
}

/// The renderer's measure of Chief's eyes this frame (camera position, forward, up).
pub fn set_head(id: u32, eye: V3, fwd: V3, up: V3) {
    if let Ok(mut h) = HEAD.try_lock() {
        *h = Some((id, eye, fwd, up));
    }
}

struct Cam {
    id: u32,
    from_eye: V3,
    from_fwd: V3,
}

static CAM: Mutex<Option<Cam>> = Mutex::new(None);

/// The sequence camera: `rows` is the game camera's matrix (right, up, forward, position), replaced
/// by Chief's eyes as the renderer last measured them, eased in from where the view was and back.
pub fn camera(v: &View, rows: &mut [V3; 4]) {
    let Ok(mut cam) = CAM.try_lock() else { return };
    let game_fwd = norm(rows[2]);
    let hand = if dot(cross([0.0, 1.0, 0.0], game_fwd), rows[0]) >= 0.0 { 1.0 } else { -1.0 };
    if cam.as_ref().is_none_or(|c| c.id != v.id) {
        *cam = Some(Cam { id: v.id, from_eye: rows[3], from_fwd: game_fwd });
    }
    let Some(c) = cam.as_ref() else { return };
    // His eyes at this frame's time (it used the renderer's last frame: the view trailed his body by a
    // frame, and his arms jittered against it), and the body drawn at the same time (frame_view).
    if let Ok(mut f) = FRAME_CLOCK.try_lock() {
        *f = Some((v.id, v.clock));
    }
    crate::viewmodel::terminal_measure(v, hand);
    let head = HEAD.try_lock().ok().and_then(|h| *h).filter(|h| h.0 == v.id);
    // His eyes, looking at the slot his hand brings the chip to (Halo 4's first-person sequences
    // keep the view on the panel; his head bone turns away from it).
    let (eye, look, head_up) = match head {
        Some((_, e, _, _)) => (e, gaze(v, e), [0.0, 1.0, 0.0]),
        None => (c.from_eye, c.from_fwd, [0.0, 1.0, 0.0]),
    };
    // Straight to his eyes and straight back: the cuts happen in black (cover()).
    let e = 1.0;
    let eye = lerp(c.from_eye, eye, e);
    let fwd = norm(lerp(c.from_fwd, look, e));
    // Once per sequence, a moment in (where the camera is, for checking against the terminal).
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    if v.clock >= 1.0 && LOGGED.swap(v.id, Ordering::Relaxed) != v.id {
        log(&format!(
            "TERMINAL: camera at ({:.2}, {:.2}, {:.2}) looking ({:.2}, {:.2}, {:.2}), head {}",
            eye[0], eye[1], eye[2], fwd[0], fwd[1], fwd[2], if head.is_some() { "measured" } else { "not yet" }
        ));
    }
    let up_hint = norm(lerp([0.0, 1.0, 0.0], head_up, e * 0.5));
    let r = norm(cross(up_hint, fwd));
    let right = [r[0] * hand, r[1] * hand, r[2] * hand];
    let mut up = norm(cross(fwd, right));
    if up[1] < 0.0 {
        up = [-up[0], -up[1], -up[2]];
    }
    *rows = [right, up, fwd, eye];
}

/// Where the view looks from `eye`: at the slot.
pub fn gaze(v: &View, eye: V3) -> V3 {
    norm([v.slot[0] - eye[0], v.slot[1] - eye[1], v.slot[2] - eye[2]])
}

fn lerp(a: V3, b: V3, t: f32) -> V3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(v: V3) -> V3 {
    let l = dot(v, v).sqrt();
    if l < 1e-6 { [0.0, 0.0, 1.0] } else { [v[0] / l, v[1] / l, v[2] / l] }
}

/// Test hook: Chief's eyes as the renderer last reported them (position, forward, up).
#[cfg(test)]
pub fn test_head() -> Option<(V3, V3, V3)> {
    HEAD.lock().ok().and_then(|h| *h).map(|(_, e, f, u)| (e, f, u))
}

/// Test hook (viewmodel.rs offline render): the sequence at a fixed time, Chief at the origin facing +x.
#[cfg(test)]
pub fn test_view(t: f32) -> View {
    let k = 1.55 / EYE_WU;
    let origin = [-2.0, -1.55, 3.0];
    // VMTEST_TERMINAL_TOUCH=1: a new grace's panel press at a plinth, placed as start() places it.
    if std::env::var("VMTEST_TERMINAL_TOUCH").is_ok() {
        let ground = origin[1];
        let hand = [origin[0] + TOUCH_AHEAD_WU * k, ground + PLINTH_SLOT_UP_M * PLINTH_SCALE, origin[2]];
        let drop = (TOUCH_UP_WU * k - (hand[1] - ground)).clamp(-TOUCH_MAX_LIFT_M, 0.7);
        let o = [origin[0], ground - drop, origin[2]];
        let slot = [hand[0], o[1] + TOUCH_UP_WU * k + (TOUCH_EYE_WU - TOUCH_UP_WU) * k * TOUCH_GAZE_LEVEL, hand[2]];
        println!("terminal touch: plinth control at {hand:.2?}, Chief raised {:.2} m", -drop);
        return View { origin: o, fwd: [1.0, 0.0, 0.0], slot, t, secs: 2.2, clock: t + LEAD_SECS, id: 1, take: false, touch: true, button: false, holo: hand };
    }
    let slot = [origin[0] + SLOT_AHEAD_WU * k, origin[1] + NICHE_UP_M * 0.8, origin[2]];
    View { origin, fwd: [1.0, 0.0, 0.0], slot, t, secs: INSERT_SECS, clock: t + LEAD_SECS, id: 1, take: false, touch: false, button: false, holo: slot }
}
