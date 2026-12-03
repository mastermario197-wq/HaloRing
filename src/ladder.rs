//! Halo-style ladders (user, 2026-10-31: "ladders glitch out when trying to climb them. can we make
//! them like halos ladder climbing? in halo you look up ladders and 'walk' up them").
//!
//! Elden Ring puts a character on a ladder with its own animations: walking up to it (28xxx),
//! getting on at the bottom or the top, rung by rung, getting off. The mod keeps getting on and off
//! and drives the climb itself, Halo's way: stick forward while looking up (or level) climbs, stick
//! forward while looking down goes down, pulling back does the opposite, at Halo's pace instead of
//! one rung at a time. Near the top or the bottom the stick goes back to the game, which plays its
//! getting-off animation. The gun stays in Chief's hands.
//!
//! The ladder module knows the ladder's ends (`top`, `bottom`, physics coordinates) once the game
//! has put the character on it. How far from them the climb runs (`lo`, `hi`) and the speed come
//! from the settings file "ladder" (read each time Chief gets on a ladder): `mode=game` gives the
//! climb back to Elden Ring, `speed=<m/s>`, `lo=<m above bottom>`, `hi=<m below top>`.
//!
//! Walking into a ladder grabs it, Halo's way: with the game's ladder action in reach, pushing the
//! stick toward a ladder (its map part within 1.5 m) presses the game's interact for the player
//! (`grab=y` in the settings asks for Y instead). The game's "Climb" / "Descend" prompts are hidden
//! then (user, 2026-11-11: "since ladders work automatically when you walk up to them can we remove
//! the prompt to climb a ladder?"): their action buttons get no text, which the game takes as no
//! prompt while keeping the action, and the mod reads the action in reach from the action button
//! manager. A on a ladder slides down it (Elden Ring has no
//! letting go: its B, with the stick down). After getting off, the stick has to be let go before
//! walking into a ladder grabs one again (holding on at the bottom looped on and off).
//!
//! Test hooks (settings file "laddertest", read and deleted): `scan` lists the ladders in the loaded
//! map blocks (the map's asset placement, MSB), `goto <n> [metres] [yaw] [far]` puts Chief in front
//! of ladder n facing it (`far`: on the highest surface there, from another map tile), `face <n>`
//! turns him toward it, `warp m60_XX_ZZ_I x y z [face_x face_z]` lands him on an overworld MSB
//! position (any tile size, from anywhere in the overworld).

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use eldenring::cs::{BlockId, CSWorldGeomIns, CSWorldGeomMan, LadderState, PlayerIns};
use fromsoftware_shared::FromStatic;

use crate::combat::V3;
use crate::log;

/// Climb speed at Chief's size (m/s; Elden Ring's rung-by-rung climb makes about 1.2).
const DEFAULT_SPEED: f32 = 2.6;
/// The climb runs from this far above the ladder's bottom to this far below its top (m), then the
/// stick goes to the game for its getting-off animation. Measured in game (see MODLOG).
const DEFAULT_LO: f32 = 0.0;
const DEFAULT_HI: f32 = 1.6;
/// After handing an end to the game, it gets this long to start getting off before the climb is ours
/// again (s).
const HANDOFF_SECS: f32 = 2.5;

#[derive(Clone, Copy, Debug)]
struct Settings {
    halo: bool,
    speed: f32,
    lo: f32,
    hi: f32,
    auto_grab: bool,
}

fn read_settings() -> Settings {
    let text = std::fs::read_to_string(crate::paths::settings("ladder")).unwrap_or_default();
    let get = |k: &str| {
        text.lines().find_map(|l| {
            let (a, b) = l.split_once('=')?;
            (a.trim() == k).then(|| b.trim().to_string())
        })
    };
    let num = |k: &str, d: f32| get(k).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(d);
    Settings {
        halo: get("mode").is_none_or(|m| !m.eq_ignore_ascii_case("game")),
        speed: num("speed", DEFAULT_SPEED).clamp(0.3, 10.0),
        lo: num("lo", DEFAULT_LO),
        hi: num("hi", DEFAULT_HI),
        auto_grab: get("grab").is_none_or(|m| !m.eq_ignore_ascii_case("y")),
    }
}

fn clock_ms() -> u64 {
    static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Until when (ms on our clock) the input hook presses the game's interact (auto grab).
static PRESS_Y_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Chief is climbing (the mod's part of the ladder): A slides.
static CLIMBING: AtomicBool = AtomicBool::new(false);
/// A ladder was grabbed (Y or walking into it) and the game is walking Chief onto it.
static GRAB_PENDING: AtomicBool = AtomicBool::new(false);
/// Test hook "prompt": the action buttons it changed, with their original texts.
static PROMPT_ROWS: Mutex<Vec<(u32, i32)>> = Mutex::new(Vec::new());
/// The ladders' action buttons (ActionButtonParam rows showing "Climb" at the bottom, text 3300, row
/// 5000, and "Descend" at the top, text 3301, row 5010, in 1.17.1), whose prompts the mod hides.
static LADDER_ROWS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
const LADDER_TEXTS: [i32; 2] = [3300, 3301];

/// The action button in reach (its ActionButtonParam row), whether or not the game shows its prompt.
/// CSActionButtonManImp +0x20 points at it (null when none) and holds the row id at +0x8; +0x2C is
/// the prompt's text (-1 with none). Found 2026-11-11 at Rykard's grace: 6101 with the prompt up and
/// with its text taken away, null away from it.
pub fn action_in_reach() -> Option<u32> {
    let abm = unsafe { eldenring::cs::CSActionButtonManImp::instance() }.ok()?;
    let entry = unsafe { *((abm as *const _ as usize + 0x20) as *const usize) };
    if entry == 0 {
        return None;
    }
    read_u32(entry + 8)
}

/// A u32 of the game's memory, without trusting the address: ReadProcessMemory on our own process
/// fails cleanly on a bad one. It replaced a VirtualQuery check that took up to 21 ms per call (on the
/// game's large heap regions), twice a frame whenever a prompt was in reach: frames dropped at every
/// terminal and door (user, 2026-11-11: "still slight frame drops at the terminal"; PERF: terminal
/// 12.8 ms + movement 12.7 ms per frame there).
fn read_u32(addr: usize) -> Option<u32> {
    use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows::Win32::System::Threading::GetCurrentProcess;
    if addr < 0x10000 || addr > 0x7FFF_FFFF_FFFF {
        return None;
    }
    let mut v = 0u32;
    let mut n = 0usize;
    unsafe { ReadProcessMemory(GetCurrentProcess(), addr as *const _, &mut v as *mut u32 as *mut _, 4, Some(&mut n)) }.ok()?;
    (n == 4).then_some(v)
}

/// A ladder can be grabbed here (the game's ladder action is in reach, its prompt hidden or not).
pub fn ladder_in_reach() -> bool {
    LADDER_IN_REACH.load(Ordering::Relaxed)
}
/// `ladder_in_reach`, measured each frame on the game thread (input and the HUD run on others).
static LADDER_IN_REACH: AtomicBool = AtomicBool::new(false);

/// Takes the texts off the action buttons showing any of `texts` (the game then shows no prompt but
/// keeps the action) and keeps their rows in `rows`; the rows newly hidden. The parameters live in
/// memory only (nothing is saved), so callers check every few seconds.
pub(crate) fn hide_action_texts(texts: &[i32], rows: &Mutex<Vec<u32>>) -> Vec<u32> {
    use eldenring::cs::{ActionButtonParam, SoloParamRepository};
    let Ok(repo) = (unsafe { SoloParamRepository::instance_mut() }) else { return Vec::new() };
    // Also rows whose text the all-prompts pass took first (by their original text), not yet kept.
    let known: Vec<u32> = rows.lock().map(|r| r.clone()).unwrap_or_default();
    let taken: Vec<u32> = ALL_PROMPTS
        .lock()
        .map(|a| a.iter().filter(|(id, t)| texts.contains(t) && !known.contains(id)).map(|(id, _)| *id).collect())
        .unwrap_or_default();
    let ids: Vec<u32> = repo
        .rows::<ActionButtonParam>()
        .filter(|(id, r)| texts.contains(&r.text_id()) || taken.contains(id))
        .map(|(id, _)| id)
        .collect();
    let Ok(mut kept) = rows.lock() else { return Vec::new() };
    for &id in &ids {
        if let Some(r) = repo.get_mut::<ActionButtonParam>(id) {
            r.set_text_id(-1);
            if !kept.contains(&id) {
                kept.push(id);
            }
        }
    }
    ids
}

/// The action button in reach is one of `rows` (its prompt hidden or not).
pub(crate) fn in_reach_of(rows: &Mutex<Vec<u32>>) -> bool {
    let Some(id) = action_in_reach() else { return false };
    rows.lock().is_ok_and(|r| r.contains(&id))
}

/// Every action button's prompt off (user, 2026-11-14: "i wanna get rid of all elden ring "y" prompts
/// and pop-up prompts. I only want halo prompts which i will make as i think of them"): each row
/// gets no text, which the game takes as no prompt while keeping the action (doors, items, people,
/// graces still answer Y). The rows' texts as they were stay in `ALL_PROMPTS` (a test hook could
/// put them back). Settings: elden_prompts=1 in halomod_hud.txt keeps them.
static ALL_PROMPTS: Mutex<Vec<(u32, i32)>> = Mutex::new(Vec::new());

pub(crate) fn hide_all_prompts() -> usize {
    use eldenring::cs::{ActionButtonParam, SoloParamRepository};
    let Ok(repo) = (unsafe { SoloParamRepository::instance_mut() }) else { return 0 };
    let ids: Vec<(u32, i32)> = repo.rows::<ActionButtonParam>().filter(|(_, r)| r.text_id() != -1).map(|(id, r)| (id, r.text_id())).collect();
    let Ok(mut kept) = ALL_PROMPTS.lock() else { return 0 };
    for &(id, text) in &ids {
        if let Some(r) = repo.get_mut::<ActionButtonParam>(id) {
            r.set_text_id(-1);
            if !kept.iter().any(|(k, _)| *k == id) {
                kept.push((id, text));
            }
        }
    }
    // The fog gates: every button with fog gate 10000's text ("Traverse the mist").
    if !ids.is_empty() {
        if let Some(fog_text) = kept.iter().find(|(id, _)| *id == FOG_GATE_ROW).map(|(_, t)| *t) {
            let rows: Vec<u32> = kept.iter().filter(|(_, t)| *t == fog_text).map(|(id, _)| *id).collect();
            if let Ok(mut f) = FOG_ROWS.lock() {
                if *f != rows {
                    log(&format!("PROMPT: fog gate buttons {rows:?} (text {fog_text}): \"{FOG_PROMPT}\""));
                    *f = rows;
                }
            }
        } else {
            static MISSING: AtomicBool = AtomicBool::new(false);
            if !MISSING.swap(true, Ordering::Relaxed) {
                log(&format!("PROMPT: no action button {FOG_GATE_ROW}: no fog gate prompt"));
            }
        }
    }
    ids.len()
}

/// The Halo prompt at a fog gate (user, 2026-11-14: "i just need a "push y to travese fog gate"
/// added"), with Elden Ring's own prompts hidden. Fog gates are the action buttons sharing the text of
/// row 10000, the boss fog gates' button in the game's events ("Traverse the mist").
const FOG_GATE_ROW: u32 = 10000;
const FOG_PROMPT: &str = "Push Y to traverse fog gate";
static FOG_ROWS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// More Halo prompts, by the game's own text for the action (ActionButtonText, menu msgbnd): the white
/// light at a dungeon's end that takes you back out (user, 2026-11-21: "i also notice that the white
/// wisp that lets you teleport out of some sights arent working", "csn we make a prompt that lets
/// players teleport out"), and doors (user, 2026-11-21: "can we make a custom prompt to open doors?
/// doors have no prompt right now"): 3100 "Open", 9640 / 9730 "Open door", 3101 "Close", and the
/// game's reasons a door won't open, which it shows as the prompt itself; chests (user: "add a prompt
/// for chests too"): 2030 "Search treasure chest".
const HALO_PROMPTS: &[(i32, &str)] = &[
    (9290, "Push Y to return to entrance"),
    (2030, "Push Y to open chest"),
    (3100, "Push Y to open door"),
    (9640, "Push Y to open door"),
    (9730, "Push Y to open door"),
    (3101, "Push Y to close door"),
    (4010, "Door does not open from this side"),
    (4020, "Door is locked"),
    (4073, "Door is blocked shut"),
    (4080, "Door is blocked shut"),
    (4081, "Door is blocked shut"),
    (4082, "Door is blocked shut"),
    (4083, "Door is blocked shut"),
    (4084, "Door is blocked shut"),
    (4085, "Door is blocked shut"),
    (4086, "Door is blocked shut"),
];

/// The game's original text of an action button whose prompt the mod took away.
pub(crate) fn original_text(id: u32) -> Option<i32> {
    ALL_PROMPTS.try_lock().ok()?.iter().find(|(k, _)| *k == id).map(|(_, t)| *t)
}

/// The Halo prompt for the action in reach: a fog gate, or one of HALO_PROMPTS (doors, the dungeon
/// exit light; the HUD's prompts, lib.rs).
pub fn fog_gate_prompt() -> Option<&'static str> {
    if FOG_ROWS.try_lock().is_ok_and(|f| !f.is_empty()) && in_reach_of(&FOG_ROWS) {
        return Some(FOG_PROMPT);
    }
    let t = original_text(action_in_reach()?)?;
    HALO_PROMPTS.iter().find(|(x, _)| *x == t).map(|(_, p)| *p)
}

/// The ladders' "Climb" / "Descend" prompts off.
fn hide_climb_prompts() {
    let ids = hide_action_texts(&LADDER_TEXTS, &LADDER_ROWS);
    if !ids.is_empty() {
        log(&format!("LADDER: the game's Climb / Descend prompts hidden (action buttons {ids:?}); walking into a ladder grabs it"));
    }
}
/// The game gets this long to put Chief on the ladder after the grab (s).
const GRAB_SECS: f32 = 2.0;

/// The game is taking Chief onto a ladder (movement.rs gives it the turn).
pub fn grab_pending() -> bool {
    GRAB_PENDING.load(Ordering::Relaxed)
}

/// The input hook presses Y for the game now (walking into a ladder).
pub fn press_y() -> bool {
    clock_ms() < PRESS_Y_UNTIL.load(Ordering::Relaxed)
}

/// A on the ladder goes to the game as its slide (B).
pub fn a_slides() -> bool {
    CLIMBING.load(Ordering::Relaxed)
}

/// What the input hook gives the game for the left stick's up axis while on a ladder
/// (i32::MIN = the real stick).
static STICK: AtomicI32 = AtomicI32::new(i32::MIN);

/// The left stick's vertical value for the game while Chief is on a ladder, if the mod sets it.
pub fn stick_override() -> Option<i16> {
    match STICK.load(Ordering::Relaxed) {
        i32::MIN => None,
        v => Some(v.clamp(-32767, 32767) as i16),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    /// The mod moves Chief along the ladder.
    Climb,
    /// The stick goes to the game at an end (+1 top, -1 bottom) so it plays getting off; since when.
    Handoff(i8, Instant),
}

struct State {
    settings: Option<Settings>,
    mode: Mode,
    last_state: Option<LadderState>,
    last_log: Option<Instant>,
    /// Lowest and highest feet height seen on this ladder relative to its bottom and top, while
    /// the game climbed (measures `lo` / `hi`).
    seen: Option<(f32, f32)>,
    on_since: Option<Instant>,
    last_poll: Option<Instant>,
    ladders: Vec<Ladder>,
    /// Ladders within 30 m (physics positions), refreshed every second for the auto grab.
    nearby: Vec<V3>,
    nearby_at: Option<Instant>,
    /// When Y was last pressed for an auto grab.
    /// A grab the game hasn't finished yet (since when), and whether Y was held last frame.
    pending: Option<Instant>,
    y_was: bool,
    grabbed_at: Option<Instant>,
    grab_setting: Option<bool>,
    /// When the ladders' prompts were last checked (hidden while the auto grab is on).
    prompt_checked: Option<Instant>,
    /// The ladder action button in reach last frame (logged as it changes).
    ladder_action: Option<u32>,
    /// Off a ladder: no auto grab until the stick is let go.
    need_release: bool,
    /// Got on from the bottom (+1) or the top (-1): the push that carried Chief on keeps going that
    /// way until the stick is let go (from the top, looking level, it climbed straight back off).
    entry: Option<i8>,
    /// This ladder's ends (bottom, top), kept in step with the physics space: the game re-centres
    /// it as you travel and leaves the ladder module's ends where they were (2026-11-01: 31 m down
    /// in the middle of a 13 m ladder, after which the climb ran on 31 m into the sky).
    ends: Option<(V3, V3)>,
    /// Where Chief's feet were after the last step (a jump past it is a re-centring).
    last_feet: Option<V3>,
}

static STATE: Mutex<State> = Mutex::new(State {
    settings: None,
    mode: Mode::Climb,
    last_state: None,
    last_log: None,
    seen: None,
    on_since: None,
    last_poll: None,
    ladders: Vec::new(),
    nearby: Vec::new(),
    nearby_at: None,
    pending: None,
    y_was: false,
    grabbed_at: None,
    grab_setting: None,
    prompt_checked: None,
    ladder_action: None,
    need_release: false,
    entry: None,
    ends: None,
    last_feet: None,
});

/// Where the mod puts Chief next (test hook), facing where, and whether to land on the highest
/// surface there (its height from another map tile can be far off), taken by movement.rs.
static TELEPORT: Mutex<Option<(V3, V3, bool)>> = Mutex::new(None);

pub fn take_teleport() -> Option<(V3, V3, bool)> {
    TELEPORT.try_lock().ok()?.take()
}

/// Puts Chief at `to` (physics), facing `face` (other test hooks: lever.rs).
pub(crate) fn set_teleport(to: V3, face: V3, far: bool) {
    if let Ok(mut t) = TELEPORT.lock() {
        *t = Some((to, face, far));
    }
}

/// Climbing (the mod drives the character up and down the ladder).
fn ours(s: LadderState) -> bool {
    use LadderState::*;
    matches!(s, UpRight | UpLeft | DownRight | DownLeft | IdleRight | IdleLeft)
}

/// Sliding down (the game's, while A is held).
fn sliding(s: LadderState) -> bool {
    use LadderState::*;
    matches!(s, CoastStart | CoastRight | CoastLeft | CoastStop | CoastLanding)
}

fn v3(p: &fromsoftware_shared::F32Vector4) -> V3 {
    [p.0, p.1, p.2]
}

/// Game thread (movement tick), every frame: logs ladder states and the game's ladder requests,
/// and runs the test hooks.
pub fn observe(player: &PlayerIns) {
    let Ok(mut st) = STATE.lock() else { return };
    let now = Instant::now();
    let chr = &player.chr_ins;
    let lad = &chr.modules.ladder;
    let state = lad.state;
    let pos = {
        let p = &chr.modules.physics.position;
        [p.0, p.1, p.2]
    };
    if st.last_state != Some(state) {
        let ta = &chr.modules.time_act;
        let anim = ta.anim_queue[ta.read_idx as usize % ta.anim_queue.len()].anim_id;
        if state == LadderState::None {
            if let Some((lo, hi)) = st.seen.take() {
                log(&format!("LADDER: off (climbed from {lo:+.2} m above the bottom to {hi:+.2} m from the top)"));
            } else {
                log(&format!("LADDER: off (animation {anim})"));
            }
            // Got off a ladder (not the first frame in the world): let go of the stick first.
            st.need_release |= st.on_since.is_some();
            st.on_since = None;
            CLIMBING.store(false, Ordering::Relaxed);
        } else {
            let (t, b) = (v3(&lad.top), v3(&lad.bottom));
            log(&format!(
                "LADDER: {state:?} (animation {anim}) feet ({:.2}, {:.2}, {:.2}); bottom ({:.2}, {:.2}, {:.2}), top ({:.2}, {:.2}, {:.2}), {:.2} m tall; handle {:?}",
                pos[0], pos[1], pos[2], b[0], b[1], b[2], t[0], t[1], t[2], t[1] - b[1], lad.ladder_handle
            ));
            if st.on_since.is_none() {
                crate::input::end_talk_mode();
                st.on_since = Some(now);
                st.settings = Some(read_settings());
                st.mode = Mode::Climb;
                log(&format!("LADDER: on; settings {:?}", st.settings));
                log_ladder_geom(player, lad.ladder_handle, b, t);
            }
        }
        st.last_state = Some(state);
        st.last_log = Some(now);
    } else if state != LadderState::None && st.last_log.is_none_or(|t| now.duration_since(t).as_secs_f32() >= 0.5) {
        let (t, b) = (v3(&lad.top), v3(&lad.bottom));
        log(&format!(
            "LADDER: {state:?} feet y {:.2} ({:+.2} above the bottom, {:+.2} from the top), x/z ({:.2}, {:.2}), mode {:?}",
            pos[1],
            pos[1] - b[1],
            pos[1] - t[1],
            pos[0],
            pos[2],
            st.mode
        ));
        st.last_log = Some(now);
    }
    if ours(state) {
        let (t, b) = (v3(&lad.top), v3(&lad.bottom));
        let (lo, hi) = (pos[1] - b[1], pos[1] - t[1]);
        st.seen = Some(st.seen.map_or((lo, hi), |(a, c)| (a.min(lo), c.max(hi))));
    }

    if st.last_poll.is_none_or(|t| now.duration_since(t).as_secs_f32() >= 0.5) {
        st.last_poll = Some(now);
        poll_tests(player, &mut st);
    }
    let action = action_in_reach().filter(|id| LADDER_ROWS.lock().is_ok_and(|rows| rows.contains(id)));
    LADDER_IN_REACH.store(action.is_some(), Ordering::Relaxed);
    if action != st.ladder_action {
        log(&format!("LADDER: ladder action in reach: {action:?} (feet {:.2}, {:.2}, {:.2})", pos[0], pos[1], pos[2]));
        st.ladder_action = action;
    }
    if st.prompt_checked.is_none_or(|t| now.duration_since(t).as_secs_f32() >= 5.0) {
        st.prompt_checked = Some(now);
        if *st.grab_setting.get_or_insert_with(|| read_settings().auto_grab) {
            hide_climb_prompts();
        }
    }
    if state == LadderState::None && crate::movement::driving() {
        auto_grab(player, &mut st, now);
    } else {
    }
    // Y at a ladder's prompt by hand: the same wait for the game to put Chief on.
    let y = crate::input::interact_held();
    if y && !st.y_was && state == LadderState::None && st.pending.is_none() && ladder_in_reach() {
        let near = st.nearby.iter().any(|q| (q[0] - pos[0]).hypot(q[2] - pos[2]) < 1.6);
        if near {
            st.pending = Some(now);
            log("LADDER: Y at a ladder: the game takes Chief onto it");
        }
    }
    st.y_was = y;
    if state != LadderState::None {
        st.pending = None;
    } else if st.pending.is_some_and(|t| now.duration_since(t).as_secs_f32() > GRAB_SECS) {
        st.pending = None;
        log("LADDER: the game didn't take Chief onto the ladder; Halo movement back");
    }
    GRAB_PENDING.store(st.pending.is_some(), Ordering::Relaxed);
}

/// Halo's ladders have no button: pushing toward a ladder with the game's ladder action in reach
/// presses its interact (the game then walks Chief on, from the bottom or the top).
fn auto_grab(player: &PlayerIns, st: &mut State, now: Instant) {
    if !*st.grab_setting.get_or_insert_with(|| read_settings().auto_grab) {
        return;
    }
    let input = crate::input::movement_input();
    let mag = (input.forward * input.forward + input.right * input.right).sqrt();
    if st.need_release {
        if mag < 0.3 {
            st.need_release = false;
        }
        return;
    }
    if st.nearby_at.is_none_or(|t| now.duration_since(t).as_secs_f32() >= 1.0) {
        st.nearby_at = Some(now);
        let p = &player.chr_ins.modules.physics.position;
        let me = [p.0, p.1, p.2];
        st.nearby = scan(player).into_iter().filter_map(|l| l.phys).filter(|q| (q[0] - me[0]).hypot(q[2] - me[2]) < 30.0).collect();
    }
    if st.nearby.is_empty() || !ladder_in_reach() {
        return;
    }
    if st.grabbed_at.is_some_and(|t| now.duration_since(t).as_secs_f32() < 2.0) {
        return;
    }
    let Some(cam) = crate::combat::camera_snap() else { return };
    let flat = |v: V3| {
        let l = (v[0] * v[0] + v[2] * v[2]).sqrt();
        (l > 1e-4).then(|| [v[0] / l, 0.0, v[2] / l])
    };
    let (Some(f), Some(r)) = (flat(cam.fwd), flat(cam.right)) else { return };
    let Some(dir) = flat([f[0] * input.forward + r[0] * input.right, 0.0, f[2] * input.forward + r[2] * input.right]) else {
        return;
    };
    let p = &player.chr_ins.modules.physics.position;
    let feet = [p.0, p.1, p.2];
    // The nearest ladder within reach (its height left out: map tiles differ in their height
    // reference, so a ladder's height from another tile can be far off).
    let near = st.nearby.iter().copied().min_by(|a, b| {
        let d = |q: &V3| (q[0] - feet[0]).hypot(q[2] - feet[2]);
        d(a).total_cmp(&d(b))
    });
    // Not from right over it (where getting off at the top leaves Chief: any push would count).
    let toward = near.and_then(|q| {
        let h = (q[0] - feet[0]).hypot(q[2] - feet[2]);
        (0.25..1.5).contains(&h).then(|| flat([q[0] - feet[0], 0.0, q[2] - feet[2]])).flatten()
    });
    let pushing = mag > 0.5 && toward.is_some_and(|t| t[0] * dir[0] + t[2] * dir[2] > 0.6);
    if !pushing {
        return;
    }
    // At once: from the top the prompt only shows near the edge, and a moment's wait at running
    // speed walked Chief off it.
    st.grabbed_at = Some(now);
    st.pending = Some(now);
    PRESS_Y_UNTIL.store(clock_ms() + 150, Ordering::Relaxed);
    crate::input::note_interaction();
    log(&format!("LADDER: walked into a ladder: grabbing it (the game's action button {:?})", action_in_reach()));
}

/// Game thread (movement tick) while the game has Chief on a ladder: Halo's climb. `dt` seconds.
pub fn climb(player: &mut PlayerIns, dt: f32) {
    let Ok(mut st) = STATE.lock() else { return };
    let now = Instant::now();
    let set = *st.settings.get_or_insert_with(read_settings);
    let state = player.chr_ins.modules.ladder.state;
    // The ladder's ends: from the ladder module when Chief gets on, then moved with the physics
    // space (a jump of the feet by more than 3 m in a frame that the mod didn't make).
    let feet = {
        let p = &player.chr_ins.modules.physics.position;
        [p.0, p.1, p.2]
    };
    if state == LadderState::None {
        st.ends = None;
        st.last_feet = None;
    } else {
        if st.ends.is_none() {
            let l = &player.chr_ins.modules.ladder;
            st.ends = Some((v3(&l.bottom), v3(&l.top)));
        }
        if let (Some(last), Some((b, t))) = (st.last_feet, st.ends) {
            let d = [feet[0] - last[0], feet[1] - last[1], feet[2] - last[2]];
            if (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > 3.0 {
                st.ends = Some(([b[0] + d[0], b[1] + d[1], b[2] + d[2]], [t[0] + d[0], t[1] + d[1], t[2] + d[2]]));
                log(&format!("LADDER: the physics space moved by ({:.1}, {:.1}, {:.1}); the ladder's ends moved with it", d[0], d[1], d[2]));
            }
        }
        st.last_feet = Some(feet);
    }
    CLIMBING.store(set.halo && (ours(state) || sliding(state)), Ordering::Relaxed);
    // Sliding: the game keeps going while its B and the stick stay down (A held).
    if set.halo && sliding(state) {
        STICK.store(if crate::input::a_held() { -32767 } else { i32::MIN }, Ordering::Relaxed);
        return;
    }
    // Walking onto the ladder and getting on: the game does it, with the stick at rest (held, it
    // walked Chief off a ledge, and queued a rung of Elden Ring's climb right after getting on).
    if set.halo && matches!(state, LadderState::None | LadderState::StartBottom | LadderState::StartTop) {
        match state {
            LadderState::StartBottom => st.entry = Some(1),
            LadderState::StartTop => st.entry = Some(-1),
            _ => {}
        }
        STICK.store(0, Ordering::Relaxed);
        return;
    }
    if !set.halo || !ours(state) {
        // Getting on or off, attacks, sliding, damage: the game's, with the real stick.
        STICK.store(i32::MIN, Ordering::Relaxed);
        if !ours(state) && matches!(st.mode, Mode::Handoff(..)) && matches!(state, LadderState::EndTop | LadderState::EndBottom) {
            st.mode = Mode::Climb;
        }
        return;
    }
    let Some((bottom, top)) = st.ends else {
        STICK.store(i32::MIN, Ordering::Relaxed);
        return;
    };
    let tall = top[1] - bottom[1];
    if !(tall.is_finite() && tall > 0.5 && tall < 200.0) {
        STICK.store(i32::MIN, Ordering::Relaxed);
        return;
    }
    // Never steer Chief from outside the ladder's span (the ends can't be trusted then): the game's
    // own climb.
    if feet[1] < bottom[1] - 2.0 || feet[1] > top[1] + 2.0 {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            log(&format!(
                "LADDER: feet at {:.2}, outside the ladder ({:.2} to {:.2}): Elden Ring's own climb",
                feet[1], bottom[1], top[1]
            ));
        }
        STICK.store(i32::MIN, Ordering::Relaxed);
        return;
    }
    // Halo's rule: the stick moves Chief along the ladder by where he looks.
    let input = crate::input::movement_input();
    let pitch_sin = crate::combat::camera_snap().map_or(0.0, |c| c.fwd[1].clamp(-1.0, 1.0));
    // Level or up climbs; from about 12 degrees down it goes down, full speed from about 24.
    let mut along = ((pitch_sin + 0.2) * 5.0).clamp(-1.0, 1.0);
    if let Some(dir) = st.entry {
        if (input.forward * input.forward + input.right * input.right).sqrt() < 0.3 {
            st.entry = None;
        } else {
            along = dir as f32;
        }
    }
    let intent = (input.forward * along).clamp(-1.0, 1.0);
    let lo = bottom[1] + set.lo;
    let hi = (top[1] - set.hi).max(lo + 0.1);
    let phys = &mut player.chr_ins.modules.physics;
    let y = phys.position.1;

    // A held: the game's slide (its B, which the input hook sends for A, with the stick down).
    if crate::input::a_held() {
        STICK.store(-32767, Ordering::Relaxed);
        return;
    }
    match st.mode {
        Mode::Handoff(dir, since) => {
            // Back the other way, or the game didn't take it: the climb is ours again.
            let back = (dir > 0 && intent < -0.2) || (dir < 0 && intent > 0.2);
            if back || now.duration_since(since).as_secs_f32() > HANDOFF_SECS {
                log(&format!("LADDER: climb ours again ({})", if back { "turned back" } else { "the game didn't get off" }));
                st.mode = Mode::Climb;
            } else {
                STICK.store(dir as i32 * 32767, Ordering::Relaxed);
                return;
            }
        }
        Mode::Climb => {}
    }
    if intent > 0.2 && y >= hi - 0.01 {
        log(&format!("LADDER: at the top ({:+.2} m from it): the game gets off", y - top[1]));
        st.mode = Mode::Handoff(1, now);
        STICK.store(32767, Ordering::Relaxed);
        return;
    }
    if intent < -0.2 && y <= lo + 0.01 {
        log(&format!("LADDER: at the bottom ({:+.2} m above it): the game gets off", y - bottom[1]));
        st.mode = Mode::Handoff(-1, now);
        STICK.store(-32767, Ordering::Relaxed);
        return;
    }
    // The game holds still on the rungs; Chief moves.
    STICK.store(0, Ordering::Relaxed);
    let ny = (y + intent * set.speed * crate::movement::size_factor() * dt).clamp(lo.min(y), hi.max(y));
    if (ny - y).abs() > 1e-5 {
        phys.position.1 = ny;
        phys.chr_proxy_pos_update_requested = true;
        st.last_feet = Some([feet[0], ny, feet[2]]);
    }
}

/// Not on a ladder (or the game's turn for another reason): the real stick.
pub fn off() {
    STICK.store(i32::MIN, Ordering::Relaxed);
    CLIMBING.store(false, Ordering::Relaxed);
}

// ------------------------------------------------------------------------------- map ladders

/// A ladder placed in the map: its asset name, block, and position and rotation in the block (the
/// MSB part's, read from the loaded map data) and the same position in physics coordinates.
#[derive(Clone, Debug)]
struct Ladder {
    name: String,
    block: BlockId,
    local: V3,
    rot: V3,
    phys: Option<V3>,
}

/// The MSB part's position, rotation (degrees) and scale: nine floats after its name, type and
/// model fields (MSBE layout: name 0x00, ids 0x08-0x17, sib path 0x18, position 0x20).
/// A breakable map asset (its asset param has HP: pots, barrels, crates, fences).
pub(crate) struct Breakable {
    pub dist: f32,
    pub name: String,
    pub hp: i32,
    pub defense: i32,
    /// Where it stands (physics space; its placement point, at its foot).
    pub pos: V3,
}

/// The breakable map assets within `range` of `at`, nearest first (melee in combat.rs breaks the
/// one in front; the "breakables" test lists them).
pub(crate) fn breakables_near(player: &PlayerIns, at: V3, range: f32) -> Vec<Breakable> {
    let mut found = Vec::new();
    if let Ok(man) = unsafe { CSWorldGeomMan::instance() } {
        for pair in man.blocks.iter() {
            let (block, data) = (&pair.first, &pair.second);
            for geom in data.geom_ins_vector.iter() {
                let geom: &CSWorldGeomIns = geom;
                let param = unsafe { geom.info.asset_geometry_param.as_ref() };
                if param.hp() <= 0 {
                    continue;
                }
                let Some((name, f)) = msb_transform(geom) else { continue };
                let Some(q) = block_to_phys(player, *block, [f[0], f[1], f[2]]) else { continue };
                let d = dist(q, at);
                if d <= range {
                    found.push(Breakable { dist: d, name, hp: param.hp() as i32, defense: param.defense() as i32, pos: q });
                }
            }
        }
    }
    found.sort_by(|a, b| a.dist.total_cmp(&b.dist));
    found
}

pub(crate) fn msb_transform(geom: &CSWorldGeomIns) -> Option<(String, [f32; 9])> {
    let parts = &geom.info.msb_parts_geom.msb_parts;
    let raw: *const u8 = unsafe { std::ptr::read(std::ptr::addr_of!(parts.msb_part) as *const *const u8) };
    if raw.is_null() {
        return None;
    }
    let name_ptr: *const u16 = unsafe { std::ptr::read(raw as *const *const u16) };
    let name = if name_ptr.is_null() {
        String::new()
    } else {
        let mut n = 0;
        while n < 64 && unsafe { *name_ptr.add(n) } != 0 {
            n += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name_ptr, n) })
    };
    let f: [f32; 9] = std::array::from_fn(|i| unsafe { std::ptr::read_unaligned(raw.add(0x20 + 4 * i) as *const f32) });
    f.iter().all(|v| v.is_finite()).then_some((name, f))
}

/// Centre of an overworld tile (x, z metres): small tiles (index 0) are 256 m apart, index 1 tiles
/// cover 2 x 2 of them, index 2 tiles 4 x 4 (block = x, region = z).
pub(crate) fn tile_centre(b: BlockId) -> Option<[f32; 2]> {
    let n = match b.index() {
        0 => 1.0,
        1 => 2.0,
        2 => 4.0,
        _ => return None,
    };
    let c = |i: u8| (i as f32 * n + (n - 1.0) * 0.5) * 256.0;
    Some([c(b.block()), c(b.region())])
}

/// Physics coordinates of a point in a block, through the player's own block position. Same block,
/// or overworld tiles of the same area; any other loaded block (a legacy dungeon next to the
/// overworld, the overworld seen from one) through the game's own block centres.
pub(crate) fn block_to_phys(player: &PlayerIns, block: BlockId, local: V3) -> Option<V3> {
    block_to_phys_with(player, block, local, false)
}

/// block_to_phys, plus any other loaded block (terminals; the ladders keep the tested rule).
pub(crate) fn block_to_phys_any(player: &PlayerIns, block: BlockId, local: V3) -> Option<V3> {
    block_to_phys_with(player, block, local, true)
}

/// Terminals: the player's block-to-physics offset, held while Chief is in the air. The game's block
/// position doesn't follow a jump the way the physics position does, so their difference changed
/// mid-jump and the terminals rose and fell with Chief (user, 2026-11-13: "the terminal bounces
/// with me").
static HELD_DELTA: Mutex<Option<(BlockId, V3)>> = Mutex::new(None);
/// The offset's height on foot: riding Torrent, the physics position is Chief up in the saddle but
/// the block position isn't, so the offset gained the seat's height and the terminals floated that
/// much higher (user, 2026-11-14: "the terminal at gatefront floats when im on the mongoose").
/// Overworld tiles share their height origin, so the height on foot holds across them.
static FOOT_DY: Mutex<Option<f32>> = Mutex::new(None);

fn block_to_phys_with(player: &PlayerIns, block: BlockId, local: V3, any: bool) -> Option<V3> {
    let pb = player.current_block_id;
    let bp = &player.block_position;
    let p = &player.chr_ins.modules.physics.position;
    let mut delta = [p.0 - bp.x, p.1 - bp.y, p.2 - bp.z];
    let ride = &player.chr_ins.modules.ride;
    // Riding: the block position follows Torrent, not Chief (up in the saddle, or left behind while the
    // Banshee flies): the offset from Torrent's position (it equals the on-foot one: -144.0 both,
    // 2026-11-14).
    let anchor = if ride.is_mounted || ride.is_mounting { crate::warthog::ride_anchor() } else { None };
    if let Some(a) = anchor {
        delta = [a[0] - bp.x, a[1] - bp.y, a[2] - bp.z];
    }
    if let Ok(mut dy) = FOOT_DY.lock() {
        if ride.is_mounted || ride.is_mounting {
            // Riding: what the offset is made of, every few seconds.
            static LAST: Mutex<Option<Instant>> = Mutex::new(None);
            if let Ok(mut last) = LAST.try_lock() {
                if last.is_none_or(|t| t.elapsed().as_secs_f32() > 3.0) {
                    *last = Some(Instant::now());
                    log(&format!(
                        "TERMINAL RIDE: physics ({:.1}, {:.1}, {:.1}), Torrent {:?}, block position ({:.1}, {:.1}, {:.1}), offset ({:.1}, {:.1}, {:.1}), on foot dy {:?}",
                        p.0, p.1, p.2, anchor.map(|a| a.map(|v| (v * 10.0).round() / 10.0)), bp.x, bp.y, bp.z, delta[0], delta[1], delta[2], *dy
                    ));
                }
            }
            // Without Torrent's position (the vehicles off): the on-foot height.
            if let (None, Some(h)) = (anchor, *dy) {
                delta[1] = h;
            }
        } else {
            *dy = Some(delta[1]);
        }
    }
    if any {
        let grounded = crate::movement::legs_state().map_or(true, |(_, g, _)| g);
        if let Ok(mut held) = HELD_DELTA.lock() {
            match *held {
                // In the air, same block, no rebase of the physics space (a jump moves < 4 m).
                Some((b, d)) if !grounded && b == pb && (0..3).all(|i| (d[i] - delta[i]).abs() < 4.0) => delta = d,
                _ => *held = Some((pb, delta)),
            }
        }
    }
    let tile = if block == pb {
        [0.0, 0.0, 0.0]
    } else if block.is_overworld() && block.area() == pb.area() {
        let (a, b) = (tile_centre(block)?, tile_centre(pb)?);
        [a[0] - b[0], 0.0, a[1] - b[1]]
    } else if any {
        // The game's record of each loaded block: WorldBlockInfo.physics_center, where the block's
        // origin is in physics space. Taken relative to the player's own block's (so a constant
        // offset between that record and the player's block position cancels out). Graces in Stormveil
        // or Leyndell seen from the overworld had no terminal without this (2026-11-11).
        let (a, b) = (block_centre(block)?, block_centre(pb)?);
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    } else {
        return None;
    };
    Some([local[0] + delta[0] + tile[0], local[1] + delta[1] + tile[1], local[2] + delta[2] + tile[2]])
}

/// A loaded block's centre in physics space (the game's WorldBlockInfo).
pub(crate) fn block_centre(block: BlockId) -> Option<V3> {
    let fa = unsafe { eldenring::cs::FieldArea::instance() }.ok()?;
    let info = &fa.world_info_owner.world_res.world_info;
    let b = info.world_block_info_by_map(&block)?;
    let c = &b.physics_center;
    [c.0, c.1, c.2].iter().all(|v| v.is_finite()).then_some([c.0, c.1, c.2])
}

fn scan(player: &PlayerIns) -> Vec<Ladder> {
    let mut out = Vec::new();
    let Ok(man) = (unsafe { CSWorldGeomMan::instance() }) else { return out };
    for pair in man.blocks.iter() {
        let (block, data) = (&pair.first, &pair.second);
        for geom in data.geom_ins_vector.iter() {
            let geom: &CSWorldGeomIns = geom;
            let param = unsafe { geom.info.asset_geometry_param.as_ref() };
            if !param.is_ladder() {
                continue;
            }
            let Some((name, f)) = msb_transform(geom) else { continue };
            let local = [f[0], f[1], f[2]];
            out.push(Ladder { name, block: *block, local, rot: [f[3], f[4], f[5]], phys: block_to_phys(player, *block, local) });
        }
    }
    let p = &player.chr_ins.modules.physics.position;
    let me = [p.0, p.1, p.2];
    let d = |l: &Ladder| l.phys.map_or(f32::MAX, |q| dist(q, me));
    out.sort_by(|a, b| d(a).total_cmp(&d(b)));
    out
}

fn dist(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn block_name(b: BlockId) -> String {
    format!("m{:02}_{:02}_{:02}_{:02}", b.area(), b.block(), b.region(), b.index())
}

/// The ladder Chief got on, as the map places it, next to the ladder module's ends.
fn log_ladder_geom(player: &PlayerIns, handle: eldenring::cs::FieldInsHandle, bottom: V3, top: V3) {
    let Ok(man) = (unsafe { CSWorldGeomMan::instance() }) else { return };
    for pair in man.blocks.iter() {
        let (block, data) = (&pair.first, &pair.second);
        for geom in data.geom_ins_vector.iter() {
            let geom: &CSWorldGeomIns = geom;
            if geom.field_ins_handle != handle {
                continue;
            }
            let Some((name, f)) = msb_transform(geom) else {
                log("LADDER: its map part has no placement data");
                return;
            };
            let phys = block_to_phys(player, *block, [f[0], f[1], f[2]]);
            log(&format!(
                "LADDER: map part {name} in {}: position ({:.2}, {:.2}, {:.2}), rotation ({:.1}, {:.1}, {:.1}), scale ({:.2}, {:.2}, {:.2}); in physics {}; bottom - part {}",
                block_name(*block),
                f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8],
                phys.map_or("?".into(), |q| format!("({:.2}, {:.2}, {:.2})", q[0], q[1], q[2])),
                phys.map_or("?".into(), |q| format!("({:+.2}, {:+.2}, {:+.2}) top - part ({:+.2}, {:+.2}, {:+.2})",
                    bottom[0] - q[0], bottom[1] - q[1], bottom[2] - q[2], top[0] - q[0], top[1] - q[1], top[2] - q[2])),
            ));
            return;
        }
    }
    log(&format!("LADDER: no loaded map part has handle {handle:?}"));
}

/// Sets every grace's event flag from the game's own grace table (BonfireWarpParam). Returns
/// (newly unlocked, already unlocked, Ashen Capital graces skipped). The game saves them as usual.
fn unlock_graces(include_ashen: bool) -> Option<(u32, u32, u32)> {
    use eldenring::cs::{BonfireWarpParam, CSEventFlagMan, SoloParamRepository};
    let repo = unsafe { SoloParamRepository::instance() }.ok()?;
    let flags = unsafe { CSEventFlagMan::instance_mut() }.ok()?;
    let (mut set, mut had, mut skipped) = (0, 0, 0);
    for (_, row) in repo.rows::<BonfireWarpParam>() {
        let flag = row.eventflag_id();
        if flag == 0 {
            continue;
        }
        // The Ashen Capital is map m11_05: its graces' entities are 1105xxxx.
        if !include_ashen && row.bonfire_entity_id() / 10000 == 1105 {
            skipped += 1;
            continue;
        }
        if flags.virtual_memory_flag.get_flag(flag) {
            had += 1;
        } else {
            flags.virtual_memory_flag.set_flag(flag, true);
            set += 1;
        }
    }
    Some((set, had, skipped))
}

/// Clears the defeated flag of each boss in the game's own boss table (GameAreaParam) that is here
/// (`all`: everywhere). Returns the bosses' maps and row ids.
fn respawn_bosses(player: &PlayerIns, all: bool) -> Option<Vec<String>> {
    use eldenring::cs::{CSEventFlagMan, GameAreaParam, SoloParamRepository};
    let repo = unsafe { SoloParamRepository::instance() }.ok()?;
    let flags = unsafe { CSEventFlagMan::instance_mut() }.ok()?;
    let here = player.current_block_id;
    let mut out = Vec::new();
    for (id, row) in repo.rows::<GameAreaParam>() {
        let flag = row.defeat_boss_flag_id();
        if flag == 0 {
            continue;
        }
        let (a, b, m) = (row.boss_map_area_no(), row.boss_map_block_no(), row.boss_map_map_no());
        let near = if here.area() == 60 || here.area() == 61 {
            // Overworld tiles m60_XX_YY: this one and its neighbours.
            a == here.area() && (b as i32 - here.block() as i32).abs() <= 1 && (m as i32 - here.region() as i32).abs() <= 1
        } else {
            a == here.area() && b == here.block()
        };
        if !(all || near) || !flags.virtual_memory_flag.get_flag(flag) {
            continue;
        }
        flags.virtual_memory_flag.set_flag(flag, false);
        out.push(format!("m{a:02}_{b:02}_{m:02} (boss {id}, flag {flag})"));
    }
    Some(out)
}

fn poll_tests(player: &PlayerIns, st: &mut State) {
    let path = crate::paths::request("laddertest");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["scan", ..] => {
                st.ladders = scan(player);
                let p = &player.chr_ins.modules.physics.position;
                let bp = &player.block_position;
                log(&format!(
                    "LADDER TEST: {} ladders in the loaded blocks; you are in {} at ({:.1}, {:.1}, {:.1}) (physics ({:.1}, {:.1}, {:.1}))",
                    st.ladders.len(),
                    block_name(player.current_block_id),
                    bp.x, bp.y, bp.z, p.0, p.1, p.2
                ));
                for (i, l) in st.ladders.iter().enumerate().take(40) {
                    let me = [p.0, p.1, p.2];
                    log(&format!(
                        "LADDER TEST: [{i}] {} in {} at ({:.1}, {:.1}, {:.1}) rot ({:.0}, {:.0}, {:.0}){}",
                        l.name,
                        block_name(l.block),
                        l.local[0], l.local[1], l.local[2], l.rot[0], l.rot[1], l.rot[2],
                        l.phys.map_or(" (other block)".into(), |q| format!(", {:.0} m away", dist(q, me)))
                    ));
                }
            }
            // "prompt <text> rows" lists the action buttons showing a text (3300: the ladder's "Climb",
            // 1800 / 1810: the grace's); "prompt <text> text <id>" / "prompt <text> box <type>" change
            // them (found again by their original text), to find how to hide a prompt.
            ["prompt", t, rest @ ..] => {
                use eldenring::cs::{ActionButtonParam, SoloParamRepository};
                let Ok(repo) = (unsafe { SoloParamRepository::instance_mut() }) else { continue };
                let t: i32 = t.parse().unwrap_or(3300);
                let Ok(mut changed) = PROMPT_ROWS.lock() else { continue };
                let ids: Vec<u32> = repo
                    .rows::<ActionButtonParam>()
                    .filter(|(id, r)| r.text_id() == t || changed.iter().any(|(c, o)| c == id && *o == t))
                    .map(|(id, _)| id)
                    .collect();
                for id in ids {
                    let Some(r) = repo.get_mut::<ActionButtonParam>(id) else { continue };
                    if !changed.iter().any(|(c, _)| *c == id) {
                        changed.push((id, t));
                    }
                    match rest {
                        ["text", v] => r.set_text_id(v.parse().unwrap_or(t)),
                        ["box", v] => r.set_text_box_type(v.parse().unwrap_or(0)),
                        _ => {}
                    }
                    log(&format!(
                        "PROMPT TEST: action button {id}: text {} box {} category {} region {} radius {:.2}",
                        r.text_id(),
                        r.text_box_type(),
                        r.category(),
                        r.region_type(),
                        r.radius()
                    ));
                }
            }
            // Test helpers: "graces list <area>" logs an area's Sites of Grace (BonfireWarpParam: row,
            // entity, map, unlocked); "warpgrace <entity> [offset]" warps there through the game's own
            // map move (GameMan: the target block, the entity to stand at, the warp request; what
            // EMEVD WarpPlayer sets), standing at entity + offset.
            ["graces", "list", area] => {
                use eldenring::cs::{BonfireWarpParam, CSEventFlagMan, SoloParamRepository};
                let want: u8 = area.parse().unwrap_or(0);
                let (Ok(repo), Ok(flags)) = (unsafe { SoloParamRepository::instance() }, unsafe { CSEventFlagMan::instance() }) else {
                    log("GRACES: param table not found");
                    continue;
                };
                for (id, row) in repo.rows::<BonfireWarpParam>() {
                    if row.area_no() != want || row.bonfire_entity_id() == 0 {
                        continue;
                    }
                    log(&format!(
                        "GRACES: row {id} entity {} m{:02}_{:02}_{:02} at ({:.1}, {:.1}, {:.1}) text {} {}",
                        row.bonfire_entity_id(),
                        row.area_no(),
                        row.grid_x_no(),
                        row.grid_z_no(),
                        row.pos_x(),
                        row.pos_y(),
                        row.pos_z(),
                        row.text_id1(),
                        if row.eventflag_id() != 0 && flags.virtual_memory_flag.get_flag(row.eventflag_id()) { "unlocked" } else { "locked" }
                    ));
                }
            }
            // "tpgrace <entity>": a grace in the map Chief is in, by its map position (teleport).
            ["tpgrace", entity] => {
                use eldenring::cs::{BonfireWarpParam, SoloParamRepository};
                let want: u32 = entity.parse().unwrap_or(0);
                let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else { continue };
                let Some((_, row)) = repo.rows::<BonfireWarpParam>().find(|(_, r)| r.bonfire_entity_id() == want) else {
                    log(&format!("WARP: no grace with entity {want}"));
                    continue;
                };
                let block = BlockId::from_parts(row.area_no(), row.grid_x_no(), row.grid_z_no(), 0);
                if block.area() != player.current_block_id.area() || block.block() != player.current_block_id.block() {
                    log(&format!("WARP: grace {want} is in {}, Chief in {}", block_name(block), block_name(player.current_block_id)));
                    continue;
                }
                let p = &player.chr_ins.modules.physics.position;
                let bp = &player.block_position;
                let to = [row.pos_x() - bp.x + p.0, row.pos_y() - bp.y + p.1 + 1.0, row.pos_z() - bp.z + p.2];
                log(&format!("WARP: to grace {want} at map ({:.1}, {:.1}, {:.1}) = physics ({:.1}, {:.1}, {:.1})", row.pos_x(), row.pos_y(), row.pos_z(), to[0], to[1], to[2]));
                // The ground right under the grace (not the highest surface: Elphael's roofs).
                if let Ok(mut t) = TELEPORT.lock() {
                    *t = Some((to, [0.0, 0.0, 1.0], false));
                }
            }
            ["warpgrace", entity, rest @ ..] => {
                use eldenring::cs::{BonfireWarpParam, GameMan, SoloParamRepository};
                let want: u32 = entity.parse().unwrap_or(0);
                let offset: i64 = rest.first().and_then(|o| o.parse().ok()).unwrap_or(0);
                let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else { continue };
                let Some((_, row)) = repo.rows::<BonfireWarpParam>().find(|(_, r)| r.bonfire_entity_id() == want) else {
                    log(&format!("WARP: no grace with entity {want}"));
                    continue;
                };
                let block = BlockId::from_parts(row.area_no(), row.grid_x_no(), row.grid_z_no(), 0);
                let Ok(gm) = (unsafe { GameMan::instance_mut() }) else { continue };
                gm.move_map_target = block;
                gm.initial_area_entity_id = (want as i64 + offset) as u32;
                gm.warp_requested = true;
                log(&format!("WARP: to grace {want} in {} (standing at entity {})", block_name(block), want as i64 + offset));
            }
            // Every Site of Grace on the loaded character (user, 2026-11-10: "give my 5x the pain
            // character all the graces so i can warp wherever i need to"); "graces all" also unlocks the
            // Ashen Capital's, which come after Leyndell burns in the story.
            ["graces", rest @ ..] => {
                let all = rest.contains(&"all");
                match unlock_graces(all) {
                    Some((set, had, skipped)) => {
                        log(&format!(
                            "GRACES: {set} unlocked, {had} already were{}; warp from the map",
                            if skipped > 0 { format!(", {skipped} Ashen Capital graces left locked ('graces all' unlocks them)") } else { String::new() }
                        ));
                        crate::tester::say(format!("{set} graces unlocked ({had} already were): warp from the map"));
                    }
                    None => {
                        log("GRACES: no character loaded, or the game's grace table / event flags weren't found");
                        crate::tester::say("Graces: load a character first");
                    }
                }
            }
            ["bosses", rest @ ..] => {
                let all = rest.contains(&"all");
                match respawn_bosses(player, all) {
                    Some(list) if list.is_empty() => {
                        log(&format!("BOSSES: no defeated boss {} to bring back", if all { "on this character" } else { "around here" }));
                        crate::tester::say(format!("No defeated boss {} to bring back", if all { "on this character" } else { "around here" }));
                    }
                    Some(list) => {
                        log(&format!(
                            "BOSSES: {} will be back when the area loads again (warp to or rest at a grace): {}",
                            list.len(),
                            list.join(", ")
                        ));
                        crate::tester::say(format!("{} boss(es) will be back: rest at or warp to a grace", list.len()));
                    }
                    None => {
                        log("BOSSES: no character loaded, or the game's boss table / event flags weren't found");
                        crate::tester::say("Bosses: load a character first");
                    }
                }
            }
            ["goto", n, rest @ ..] => {
                let Some(l) = n.parse::<usize>().ok().and_then(|i| st.ladders.get(i)) else {
                    log("LADDER TEST: goto needs a ladder number from scan");
                    continue;
                };
                let Some(at) = l.phys else {
                    log("LADDER TEST: that ladder is in another block");
                    continue;
                };
                let far = rest.contains(&"far");
                let rest: Vec<&str> = rest.iter().copied().filter(|w| *w != "far").collect();
                let metres = rest.first().and_then(|m| m.parse::<f32>().ok()).unwrap_or(1.6);
                // The ladder's front: the part's yaw + 90 degrees (measured at the Highway Lookout
                // Tower: yaw 2 is climbed from -x).
                let yaw = rest.get(1).and_then(|a| a.parse::<f32>().ok()).unwrap_or(l.rot[1] + 90.0).to_radians();
                let front = [-yaw.sin(), 0.0, -yaw.cos()];
                let to = [at[0] + front[0] * metres, at[1] + 0.3, at[2] + front[2] * metres];
                let face = [-front[0], 0.0, -front[2]];
                log(&format!("LADDER TEST: to {} ({:.1} m in front, yaw {:.0}): ({:.2}, {:.2}, {:.2})", l.name, metres, yaw.to_degrees(), to[0], to[1], to[2]));
                if let Ok(mut t) = TELEPORT.lock() {
                    *t = Some((to, face, far));
                }
            }
            // warp m60_13_13_02 <x> <y> <z> [face_x face_z]: an overworld MSB position (any tile
            // size); Chief lands on the highest surface there once it has loaded (2026-11-06,
            // used to reach the Fire Giant).
            ["warp", tile, x, y, z, rest @ ..] => {
                let parts: Vec<u8> = tile.trim_start_matches('m').split('_').filter_map(|p| p.parse().ok()).collect();
                let local: Vec<f32> = [x, y, z].iter().filter_map(|v| v.parse().ok()).collect();
                let ([area, block, region, index], [lx, ly, lz]) = (parts.as_slice(), local.as_slice()) else {
                    log("LADDER TEST: warp needs m60_XX_ZZ_I x y z");
                    continue;
                };
                let id = BlockId::from_parts(*area, *block, *region, *index);
                let Some(to) = block_to_phys(player, id, [*lx, *ly, *lz]) else {
                    log(&format!("LADDER TEST: can't place {tile} from {} (overworld only)", block_name(player.current_block_id)));
                    continue;
                };
                let face: Vec<f32> = rest.iter().filter_map(|v| v.parse().ok()).collect();
                let face = match face.as_slice() {
                    [fx, fz] => {
                        let d = [fx - lx, 0.0, fz - lz];
                        let l = d[0].hypot(d[2]).max(1e-3);
                        [d[0] / l, 0.0, d[2] / l]
                    }
                    _ => [0.0, 0.0, 1.0],
                };
                let p = &player.chr_ins.modules.physics.position;
                log(&format!(
                    "LADDER TEST: warp to {tile} ({lx:.1}, {ly:.1}, {lz:.1}) = physics ({:.1}, {:.1}, {:.1}), {:.0} m from here",
                    to[0], to[1], to[2], dist(to, [p.0, p.1, p.2])
                ));
                if let Ok(mut t) = TELEPORT.lock() {
                    *t = Some((to, face, true));
                }
            }
            ["face", n] => {
                let Some(at) = n.parse::<usize>().ok().and_then(|i| st.ladders.get(i)).and_then(|l| l.phys) else {
                    log("LADDER TEST: face needs a ladder number from scan (same block)");
                    continue;
                };
                let p = &player.chr_ins.modules.physics.position;
                let d = [at[0] - p.0, 0.0, at[2] - p.2];
                let l = d[0].hypot(d[2]).max(1e-3);
                crate::look::aim_at([d[0] / l, 0.0, d[2] / l], 0.0);
                log(&format!("LADDER TEST: facing ladder {n} ({l:.2} m away)"));
            }
            // erl3: one press of Elden Ring's own crouch; diag: heights and the game's slope.
            // The breakable map assets near Chief (their asset param has HP): name, HP, defence and
            // where they stand, nearest first (for testing what shots and blasts break).
            ["breakables", rest @ ..] => {
                let range = rest.first().and_then(|r| r.parse::<f32>().ok()).unwrap_or(40.0);
                let p = &player.chr_ins.modules.physics.position;
                let found = breakables_near(player, [p.0, p.1, p.2], range);
                log(&format!("BREAKABLES: {} within {range:.0} m", found.len()));
                for b in found.iter().take(25) {
                    log(&format!(
                        "BREAKABLES: {} at {:.1} m, hp {}, defence {}, physics ({:.2}, {:.2}, {:.2})",
                        b.name, b.dist, b.hp, b.defense, b.pos[0], b.pos[1], b.pos[2]
                    ));
                }
            }
            ["god", rest @ ..] => {
                let on = !rest.contains(&"off");
                crate::TEST_GOD.store(on, std::sync::atomic::Ordering::Relaxed);
                log(&format!("LADDER TEST: god {}", if on { "on: blows do Chief no harm" } else { "off" }));
                crate::tester::say(if on { "God mode on: nothing hurts you" } else { "God mode off" });
            }
            ["holo", rest @ ..] => crate::abilities::holo_test(rest),
            ["skyfall"] => crate::movement::test_skyfall(),
            ["erl3", rest @ ..] => crate::movement::test_game_crouch(rest.contains(&"hold")),
            ["diag", rest @ ..] => crate::movement::request_diag(rest.first().copied().unwrap_or("once")),
            _ => log(&format!("LADDER TEST: unknown command {line:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tile centres as measured at the Highway Lookout Tower: a ladder part in m60_19_21_01 at
    /// (-4.6, _, -8.8) sits at (123.4, _, 119.2) in m60_38_42_00 (2 m from Chief standing at
    /// (123.8, _, 117.7) there, in game).
    #[test]
    fn overworld_tile_centres() {
        let small = tile_centre(BlockId::from_parts(60, 38, 42, 0)).unwrap();
        let medium = tile_centre(BlockId::from_parts(60, 19, 21, 1)).unwrap();
        let x = -4.6 + medium[0] - small[0];
        let z = -8.8 + medium[1] - small[1];
        assert!((x - 123.4).abs() < 0.01 && (z - 119.2).abs() < 0.01, "({x}, {z})");
        let large = tile_centre(BlockId::from_parts(60, 9, 10, 2)).unwrap();
        assert_eq!(large, [9.0 * 1024.0 + 384.0, 10.0 * 1024.0 + 384.0]);
        assert!(tile_centre(BlockId::from_parts(60, 1, 1, 3)).is_none());
    }
}
