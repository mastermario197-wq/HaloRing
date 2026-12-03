//! Torrent as Halo 2's Warthog. Riding Torrent draws the Warthog in its place (the viewmodel pass
//! draws the model, its chaingun and Chief at the wheel from `snapshot`), with Halo 2's engine,
//! horn and crash sounds and a chase camera behind it. Torrent itself is hidden and can't jump.
//!
//! D-pad up calls it: the mod selects the Spectral Steed Whistle in the quick items and presses
//! "use item" for a moment, then puts the previous selection back. The whistle is kept in the quick
//! items (put in a free slot, else over a flask: Elden Ring's items are off). Clicking the left
//! stick while driving sounds the horn (Halo 2's control).
//!
//! The ride ends when the game's ride flags say riding but Chief isn't on Torrent (Torrent gone, or
//! far from Chief, or "getting on" for too long): the flags once stayed on after the whistle was
//! blown during the getting-on animation, and the Warthog froze where it was with the camera on
//! it and Chief's guns off while enemies killed him (user, 2026-10-31: "the warthog will freeze
//! and the player will randomly die out of nowhere").
//!
//! The vehicle menu (user, 2026-11-14: "instead of making a 2nd one why dont we when you press up on
//! the dpad a menu pops up letting players choose a vehicle (example being a ghost from ce, a warhog
//! from halo 2, a mongoose from halo 3, a banshee from reach with flying capabilities)"): D-pad up
//! (H) opens it over the game; left / right choose, A calls, B or D-pad up closes. Torrent comes
//! as the chosen vehicle, each from its own game with Halo 3 Chief at the controls (Halo 2 Chief
//! in the Warthog) and its own engine sounds. Riding, the menu swaps to another vehicle on the spot
//! or gets off. A vehicle whose game isn't set up (no model in the packs) is greyed out.
//!
//! The Banshee flies, with Halo 3's and Reach's controls (user, 2026-11-14: "can we give the banshee
//! halo banshee controls?"): while riding it the mod moves Torrent itself, the game's gravity off:
//! the left stick flies toward where you look (look up to climb, down to dive; back slows and
//! reverses, sideways strafes), LT (or B) boosts, A with the stick left / right does a barrel roll
//! and with it back a flip (Reach's own trick animations); let go and it hovers. It never touches
//! down (it hovers just above the ground), walls stop it.
//!
//! Settings: C:\Users\Public\halomod_warthog.txt, `enabled=0` turns it off (Torrent as normal),
//! `camera_distance=<m>`, `camera_height=<m>` (the Warthog's chase camera), and
//! `<ghost|mongoose|banshee>_camera_distance=<m>`, `..._camera_height=<m>` for the others.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use eldenring::cs::{ChrIns, ChrSet, EquipDataItem, FieldInsHandle, ItemCategory, ItemId, PlayerIns, WorldChrMan};
use fromsoftware_shared::FromStatic;

use crate::log;

type V3 = [f32; 3];

fn settings_path() -> String {
    crate::paths::settings("warthog")
}
/// The Spectral Steed Whistle (EquipParamGoods 130).
const WHISTLE_GOODS_ID: u32 = 130;
/// How long the mod holds "use item" for the whistle, and when it restores the quick item.
const USE_PRESS_MS: u64 = 160;
const RESTORE_AFTER_MS: u64 = 1500;

pub struct Settings {
    pub enabled: bool,
    /// Each vehicle's chase camera (KINDS order): distance behind and height (m).
    pub camera: [(f32, f32); 4],
}

/// Which vehicle Torrent is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Ghost,
    Warthog,
    Mongoose,
    Banshee,
}

/// The vehicle menu's order (by game).
pub const KINDS: [Kind; 4] = [Kind::Ghost, Kind::Warthog, Kind::Mongoose, Kind::Banshee];

impl Kind {
    pub fn index(self) -> usize {
        KINDS.iter().position(|k| *k == self).unwrap_or(1)
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Ghost => "ghost",
            Kind::Warthog => "warthog",
            Kind::Mongoose => "mongoose",
            Kind::Banshee => "banshee",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Ghost => "Ghost",
            Kind::Warthog => "Warthog",
            Kind::Mongoose => "Mongoose",
            Kind::Banshee => "Banshee",
        }
    }
    pub fn game(self) -> &'static str {
        match self {
            Kind::Ghost => "Halo: Combat Evolved",
            Kind::Warthog => "Halo 2",
            Kind::Mongoose => "Halo 3",
            Kind::Banshee => "Halo: Reach",
        }
    }
    /// Its model in the packs (Setup builds each from its own game).
    pub fn model(self) -> &'static str {
        match self {
            Kind::Ghost => "vehicle:ghost",
            Kind::Warthog => "vehicle:warthog",
            Kind::Mongoose => "vehicle:mongoose",
            Kind::Banshee => "vehicle:banshee",
        }
    }
    pub fn flies(self) -> bool {
        self == Kind::Banshee
    }
    /// It has a horn (L3).
    fn horn(self) -> bool {
        matches!(self, Kind::Warthog | Kind::Mongoose)
    }
    /// The ground probes for the lean: half the wheelbase and half the track (m).
    fn probes(self) -> (f32, f32) {
        match self {
            Kind::Ghost => (1.1, 0.9),
            Kind::Warthog => (1.3, 0.9),
            Kind::Mongoose => (0.85, 0.5),
            Kind::Banshee => (1.5, 1.5),
        }
    }
    /// Half its length and half its width (m): who it runs over (combat.rs).
    pub fn half_size(self) -> (f32, f32) {
        match self {
            Kind::Ghost => (1.4, 1.0),
            Kind::Warthog => (2.4, 1.2),
            Kind::Mongoose => (1.1, 0.6),
            Kind::Banshee => (2.0, 2.4),
        }
    }
    fn default_camera(self) -> (f32, f32) {
        match self {
            Kind::Ghost => (5.2, 2.0),
            Kind::Warthog => (6.5, 2.2),
            Kind::Mongoose => (4.6, 1.8),
            Kind::Banshee => (8.5, 2.8),
        }
    }
}

/// The vehicle out now (or the last one called): its KINDS index.
static KIND: AtomicU8 = AtomicU8::new(1);

pub fn kind() -> Kind {
    KINDS.get(KIND.load(Ordering::Relaxed) as usize).copied().unwrap_or(Kind::Warthog)
}

fn set_kind(k: Kind) {
    KIND.store(k.index() as u8, Ordering::Relaxed);
}

/// The vehicle's model is in the packs (Setup built its game), or the packs can't tell yet.
pub fn available(k: Kind) -> bool {
    k == Kind::Warthog || !crate::viewmodel::pack_ready() || crate::viewmodel::has_pack_entry(k.model())
}

/// A sound of the vehicle out: its own, else the Warthog's (its game's sounds not set up).
fn sound_key(what: &str) -> String {
    let own = format!("vehicle:{}:{what}", kind().name());
    if crate::sound::has(&own) { own } else { format!("vehicle:warthog:{what}") }
}

pub fn settings() -> &'static Settings {
    static S: OnceLock<Settings> = OnceLock::new();
    S.get_or_init(|| {
        let mut s = Settings { enabled: true, camera: KINDS.map(|k| k.default_camera()) };
        if let Ok(text) = std::fs::read_to_string(settings_path()) {
            for line in text.lines() {
                let Some((k, v)) = line.split_once('=') else { continue };
                let (k, v) = (k.trim(), v.trim());
                if k == "enabled" {
                    s.enabled = v != "0";
                    continue;
                }
                let (who, what) = match k.split_once('_') {
                    Some((w, rest)) if KINDS.iter().any(|x| x.name() == w) => (w, rest),
                    _ => ("warthog", k),
                };
                let Some(i) = KINDS.iter().position(|x| x.name() == who) else { continue };
                let Ok(val) = v.parse::<f32>() else { continue };
                match what {
                    "camera_distance" => s.camera[i].0 = val,
                    "camera_height" => s.camera[i].1 = val,
                    _ => {}
                }
            }
        }
        s
    })
}

/// What the renderer draws this frame.
#[derive(Clone, Copy, Debug)]
pub struct Snap {
    /// Torrent's feet (ground under the Warthog).
    pub pos: V3,
    /// Heading in the ground plane (unit).
    pub fwd: V3,
    /// Nose up and left side up (radians), from the ground under the wheels.
    pub pitch: f32,
    pub roll: f32,
    /// Forward speed (m/s, negative reversing) and turn rate (rad/s, positive toward
    /// cross(world up, fwd)).
    pub speed: f32,
    pub turn: f32,
    /// Distance driven (m, backwards negative): the wheels turn by it.
    pub distance: f32,
    /// Seconds since Chief got in (the enter animation plays first).
    pub since_mount: f32,
    pub kind: Kind,
    /// A Banshee trick under way: its animation and the seconds since it began.
    pub trick: Option<(&'static str, f32)>,
}

static SNAP: Mutex<Option<Snap>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The game's ride flags are on but Chief isn't on Torrent: movement and weapons ignore them.
static RIDE_STUCK: AtomicBool = AtomicBool::new(false);
/// How long the ride flags may disagree with where Chief is before the ride is called off.
const STUCK_SECS: f32 = 0.6;
/// "Getting on" (mounting without mounted) longer than this is stuck (the animation takes ~1.5 s).
const MOUNTING_MAX_SECS: f32 = 4.0;
/// Chief farther than this from Torrent isn't riding it (he sits ~1.5 m above its feet).
const RIDER_MAX_DISTANCE: f32 = 4.0;
/// A call asked for (the vehicle menu): 0 none, 1 + a KINDS index, or GET_OFF.
static SUMMON: AtomicU8 = AtomicU8::new(0);
const GET_OFF: u8 = 99;
/// A whistle call in progress (D-pad up until Torrent comes or the game refuses): movement.rs gives
/// the game Chief meanwhile.
static CALLING: AtomicBool = AtomicBool::new(false);
/// How long the game gets to let Chief use an item, and to bring Torrent after the whistle (s).
const CALL_READY_SECS: f32 = 1.5;
const CALL_MAX_SECS: f32 = 4.0;
static HORN: AtomicBool = AtomicBool::new(false);
/// Until when (ms on our clock) the input hook presses X (use item) for the whistle.
static FORCE_USE_UNTIL: AtomicU64 = AtomicU64::new(0);
/// The game registered the whistle's "use item" (its action request), since the last whistle.
static WHISTLE_SEEN: AtomicBool = AtomicBool::new(false);
/// Presses of the current whistle so far, and when the last one began (ms).
static WHISTLE_PRESSES: AtomicU32 = AtomicU32::new(0);
static WHISTLE_PRESSED_AT: AtomicU64 = AtomicU64::new(0);
/// A missed press goes again this often (ms: the press, then a release), this many times at most.
/// (User, 2026-11-15: "i cant summon a vehicle": a single press at 0.17 s, while the game took no
/// actions at all, was never registered, and nothing pressed again.)
const WHISTLE_REPRESS_MS: u64 = 300;
const WHISTLE_MAX_PRESSES: u32 = 6;
static MESSAGE: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn clock_ms() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Riding (or getting on): the Warthog is out.
pub fn active() -> bool {
    settings().enabled && ACTIVE.load(Ordering::Relaxed)
}

/// The whistle is being blown: the game has Chief (Halo movement keeps the game's gravity off, and
/// to the game he is falling: no items then. User, 2026-10-31: "so that summoning the warthog is
/// always possible").
pub fn calling() -> bool {
    CALLING.load(Ordering::Relaxed)
}

/// The game's ride flags are stale (Chief isn't on Torrent): movement.rs doesn't hand Chief to the
/// game for them.
pub fn ride_stuck() -> bool {
    RIDE_STUCK.load(Ordering::Relaxed)
}

/// Where Torrent is while it's ridden (its physics position, which the game's block position follows
/// while Chief's lags in the saddle or the air): ladder.rs places map things from it.
pub fn ride_anchor() -> Option<V3> {
    SNAP.try_lock().ok().and_then(|s| s.map(|s| s.pos)).filter(|_| ACTIVE.load(Ordering::Relaxed))
}

pub fn snapshot() -> Option<Snap> {
    if !active() {
        return None;
    }
    *SNAP.try_lock().ok()?
}

/// Calls this vehicle (or swaps to it while riding).
pub fn request_summon(k: Kind) {
    if settings().enabled {
        SUMMON.store(k.index() as u8 + 1, Ordering::Relaxed);
    }
}

/// Sends Torrent away (the menu's "Get off").
pub fn request_get_off() {
    SUMMON.store(GET_OFF, Ordering::Relaxed);
}

/// The vehicle menu.
struct Menu {
    sel: usize,
    opened: Instant,
}
static MENU: Mutex<Option<Menu>> = Mutex::new(None);
static MENU_OPEN: AtomicBool = AtomicBool::new(false);

/// The vehicle menu is up: it has the pad (input.rs) and Chief stands still (movement.rs).
pub fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

/// The menu's entries: the vehicles, then "Get off" while riding.
fn menu_entries() -> Vec<Option<Kind>> {
    let mut v: Vec<Option<Kind>> = KINDS.iter().map(|k| Some(*k)).collect();
    if ACTIVE.load(Ordering::Relaxed) {
        v.push(None);
    }
    v
}

fn entry_enabled(e: Option<Kind>) -> bool {
    match e {
        None => true,
        Some(k) => available(k) && !(ACTIVE.load(Ordering::Relaxed) && k == kind()),
    }
}

/// Input thread: D-pad up in normal play opens the menu.
pub fn open_menu() {
    if !settings().enabled {
        return;
    }
    let entries = menu_entries();
    // On the vehicle last called (riding: on "Get off").
    let sel = if ACTIVE.load(Ordering::Relaxed) { entries.len() - 1 } else { kind().index() };
    let sel = if entry_enabled(entries[sel]) { sel } else { entries.iter().position(|e| entry_enabled(*e)).unwrap_or(0) };
    if let Ok(mut m) = MENU.lock() {
        *m = Some(Menu { sel, opened: Instant::now() });
    }
    MENU_OPEN.store(true, Ordering::Relaxed);
    log("WARTHOG: vehicle menu");
}

fn close_menu() {
    if let Ok(mut m) = MENU.lock() {
        *m = None;
    }
    MENU_OPEN.store(false, Ordering::Relaxed);
}

/// Input thread: a press while the menu is up.
pub fn menu_input(b: crate::pausemenu::Btn) {
    use crate::pausemenu::Btn;
    let entries = menu_entries();
    let Ok(mut m) = MENU.lock() else { return };
    let Some(menu) = m.as_mut() else { return };
    // The press that opened it is no answer.
    if menu.opened.elapsed().as_millis() < 120 {
        return;
    }
    let n = entries.len();
    menu.sel = menu.sel.min(n - 1);
    match b {
        Btn::Left | Btn::Right => {
            let step = if b == Btn::Left { n - 1 } else { 1 };
            let mut i = menu.sel;
            for _ in 0..n {
                i = (i + step) % n;
                if entry_enabled(entries[i]) {
                    break;
                }
            }
            menu.sel = i;
        }
        Btn::Select => {
            let e = entries[menu.sel];
            if !entry_enabled(e) {
                return;
            }
            *m = None;
            MENU_OPEN.store(false, Ordering::Relaxed);
            match e {
                Some(k) => {
                    log(&format!("WARTHOG: menu: {}", k.label()));
                    request_summon(k);
                }
                None => {
                    log("WARTHOG: menu: get off");
                    request_get_off();
                }
            }
        }
        Btn::Back | Btn::Up => {
            *m = None;
            MENU_OPEN.store(false, Ordering::Relaxed);
        }
        Btn::Down => {}
    }
}

/// An entry as drawn.
pub struct MenuItem {
    pub title: &'static str,
    pub game: &'static str,
    pub enabled: bool,
    /// Why it's greyed (its game not set up, or riding it now).
    pub note: Option<&'static str>,
}

pub struct MenuView {
    pub items: Vec<MenuItem>,
    pub selected: usize,
    pub alpha: f32,
}

pub fn menu_view() -> Option<MenuView> {
    let m = MENU.try_lock().ok()?;
    let menu = m.as_ref()?;
    let riding = ACTIVE.load(Ordering::Relaxed);
    let items = menu_entries()
        .into_iter()
        .map(|e| match e {
            Some(k) => MenuItem {
                title: k.label(),
                game: k.game(),
                enabled: entry_enabled(e),
                note: if !available(k) {
                    Some("RUN SETUP.BAT")
                } else if riding && k == kind() {
                    Some("RIDING")
                } else {
                    None
                },
            },
            None => MenuItem { title: "Get off", game: "", enabled: true, note: None },
        })
        .collect();
    Some(MenuView { items, selected: menu.sel, alpha: (menu.opened.elapsed().as_secs_f32() / 0.12).min(1.0) })
}

/// Until when (our clock) the game's crouch (L3) is pressed: Elden Ring's dismount. It gets Chief off
/// where the whistle in the saddle is refused (on slopes, after the mod has flown Torrent: four
/// whistles refused after a Banshee landing, 2026-11-14).
static DISMOUNT_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Input hook: press the game's crouch now (the dismount).
pub fn press_dismount() -> bool {
    clock_ms() < DISMOUNT_UNTIL.load(Ordering::Relaxed)
}

/// Gets Chief off Torrent: the game's dismount (its crouch, L3) for the first tries, then the whistle.
fn get_off(player: &mut PlayerIns, st: &mut State, ms: u64, try_no: u8, allowed: bool) {
    if try_no <= 2 {
        log(&format!("WARTHOG: getting off (the game's dismount, try {try_no})"));
        DISMOUNT_UNTIL.store(ms + 200, Ordering::Relaxed);
    } else {
        blow_whistle(player, st, ms, allowed, 0.0);
    }
}

/// Until when (our clock) the game's stick is pushed forward: Torrent's step after a landing.
static NUDGE_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Input hook: the stick forward for the game now (Torrent's step after a landing).
pub fn nudge() -> bool {
    clock_ms() < NUDGE_UNTIL.load(Ordering::Relaxed)
}

/// Flying the Banshee: the game sees no stick, jump or dash (input.rs).
static FLYING: AtomicBool = AtomicBool::new(false);

pub fn flying() -> bool {
    FLYING.load(Ordering::Relaxed)
}

/// The camera's view direction (the chase camera, every frame while riding): where the Banshee flies.
static VIEW_FWD: Mutex<Option<V3>> = Mutex::new(None);

/// Input thread: the horn button (left stick click) while driving.
pub fn set_horn(down: bool) {
    HORN.store(down, Ordering::Relaxed);
}

/// Input hook: press "use item" now (the whistle).
pub fn force_use_item() -> bool {
    clock_ms() < FORCE_USE_UNTIL.load(Ordering::Relaxed)
}

/// A line for the HUD (no whistle in the quick items), for a few seconds.
pub fn message() -> Option<String> {
    let m = MESSAGE.try_lock().ok()?;
    let (text, at) = m.as_ref()?;
    (at.elapsed().as_secs_f32() < 4.0).then(|| text.clone())
}

fn say(text: &str) {
    log(&format!("WARTHOG: {text}"));
    if let Ok(mut m) = MESSAGE.lock() {
        *m = Some((text.to_string(), Instant::now()));
    }
}

struct State {
    /// Last time the ride module said mounted or mounting.
    ride_seen: Option<Instant>,
    /// A whistle use in progress: (quick slot we selected, slot to put back, when).
    restore: Option<(i32, i32, u64)>,
    last: Option<(V3, V3, Instant)>,
    speed: f32,
    turn: f32,
    pitch: f32,
    roll: f32,
    spin: f32,
    mounted_at: Option<Instant>,
    /// Which local axis of Torrent's orientation is its nose: scores for +Z, -Z, +X, -X, and the
    /// chosen one once riding has shown it.
    axis_score: [f32; 4],
    axis: Option<usize>,
    engine: Vec<u64>,
    horn: Option<u64>,
    horn_down: bool,
    logged: bool,
    /// Since when "getting on" (mounting, not yet mounted) has been on.
    mounting_since: Option<Instant>,
    /// Since when the ride flags have disagreed with where Chief is.
    off_since: Option<Instant>,
    /// D-pad up seen (since when), and when the whistle was blown for it.
    call: Option<(Instant, Option<Instant>)>,
    /// When the whistle was last checked in the quick items, and whether a problem was logged.
    whistle_checked: Option<Instant>,
    whistle_logged: bool,
    /// The Banshee in the air: its velocity, heading, pitch and bank, and Torrent's own gravity.
    flight: Option<Flight>,
    /// "Get off" while flying: the Banshee comes down first (since when), and once it stands on the
    /// ground the whistle goes at this time. Sent away hovering, Torrent couldn't be called again
    /// (2026-11-14: every call refused after a Banshee dismissed in the air).
    landing: Option<Instant>,
    off_at: Option<Instant>,
    /// The get-off whistle went (when): no flying again while the game takes Chief off (taking
    /// off again turned Torrent's gravity off mid-dismount and the ride never ended, 2026-11-14).
    getting_off: Option<(Instant, u8)>,
    /// The call is a second try (the first whistle brought no Torrent).
    call_retried: bool,
    /// A Banshee trick: its animation, when it began, how long it lasts (s).
    trick: Option<(&'static str, Instant, f32)>,
    /// A presses counted so far (input.rs): a new one starts a trick.
    jumps_seen: u32,
    /// Seconds the learned nose has disagreed with the direction of travel.
    axis_doubt: f32,
    /// A quick slot lent to a goods use (use_goods): the slot, what it held, when to put it back.
    borrowed: Option<(usize, EquipDataItem, u64)>,
    /// And the game's item id for that slot as it was (quick_item_raw).
    borrowed_raw: Option<u32>,
    /// A goods use's press in progress: (goods id, when pressed, presses so far).
    goods_press: Option<(u32, u64, u8)>,
    /// The game has Chief for a goods use until then (clock ms): the item's animation plays out.
    goods_until: u64,
    /// Chief lifted for this goods use (so the game lands him).
    goods_lifted: bool,
}

#[derive(Clone, Copy)]
struct Flight {
    vel: V3,
    heading: V3,
    pitch: f32,
    roll: f32,
    gravity: f32,
    /// Chief's physics position from Torrent's at takeoff (his seat): the game doesn't carry the
    /// rider along when the mod moves Torrent (2026-11-14: Chief stayed on the ground, y 12 -> 1.3,
    /// while the Banshee climbed 108 m), so the mod moves him too.
    rider: Option<V3>,
}

static STATE: Mutex<State> = Mutex::new(State {
    ride_seen: None,
    restore: None,
    last: None,
    speed: 0.0,
    turn: 0.0,
    pitch: 0.0,
    roll: 0.0,
    spin: 0.0,
    mounted_at: None,
    axis_score: [0.0; 4],
    axis: None,
    engine: Vec::new(),
    horn: None,
    horn_down: false,
    logged: false,
    mounting_since: None,
    off_since: None,
    call: None,
    whistle_checked: None,
    whistle_logged: false,
    flight: None,
    landing: None,
    off_at: None,
    getting_off: None,
    call_retried: false,
    trick: None,
    jumps_seen: 0,
    axis_doubt: 0.0,
    borrowed: None,
    borrowed_raw: None,
    goods_press: None,
    goods_until: 0,
    goods_lifted: false,
});

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn flat_norm(a: V3) -> Option<V3> {
    let l = (a[0] * a[0] + a[2] * a[2]).sqrt();
    (l > 1e-4 && l.is_finite()).then(|| [a[0] / l, 0.0, a[2] / l])
}

/// v rotated by the quaternion (x, y, z, w).
fn rotate(q: (f32, f32, f32, f32), v: V3) -> V3 {
    let u = [q.0, q.1, q.2];
    let w = q.3;
    let t = scale(cross(u, v), 2.0);
    add(add(v, scale(t, w)), cross(u, t))
}

/// Game thread, every frame.
pub fn tick() {
    if !settings().enabled {
        return;
    }
    let Ok(mut st) = STATE.lock() else { return };
    let now = Instant::now();
    let ms = clock_ms();
    let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else {
        ACTIVE.store(false, Ordering::Relaxed);
        stop_sounds(&mut st);
        return;
    };

    // While "use item" is pressed for the whistle: what the game makes of it (once per press).
    {
        static SEEN: AtomicBool = AtomicBool::new(false);
        if force_use_item() {
            let ar = &player.chr_ins.modules.action_request;
            if ar.action_requests.use_item() {
                WHISTLE_SEEN.store(true, Ordering::Relaxed);
            }
            if ar.action_requests.use_item() && !SEEN.swap(true, Ordering::Relaxed) {
                let ta = &player.chr_ins.modules.time_act;
                let anim = ta.anim_queue[ta.read_idx as usize % ta.anim_queue.len()].anim_id;
                log(&format!(
                    "WARTHOG: the game sees use-item (allowed now: {}, disabled: {}; animation {anim}, allowed inputs {:?})",
                    ar.possible_action_inputs.use_item(),
                    ar.disabled_action_inputs.use_item(),
                    ar.possible_action_inputs
                ));
            }
        } else {
            SEEN.store(false, Ordering::Relaxed);
        }
    }

    // Put the quick item back after a whistle use.
    if let Some((ours, prev, at)) = st.restore {
        if ms >= at {
            let items = unsafe { &mut player.player_game_data.as_mut().equipment.equip_item_data };
            if items.selected_quick_slot == ours {
                items.selected_quick_slot = prev;
            }
            st.restore = None;
            // A slot lent to a goods use gets its own item back.
            if let Some((slot, old, _)) = st.borrowed.take() {
                if slot < items.quick_slots.len() {
                    items.quick_slots[slot] = old;
                    if let Some(raw) = st.borrowed_raw.take() {
                        set_quick_item_raw(player, slot, raw);
                    }
                }
            }
        }
    }

    // A goods use asked for (co-op: Seamless Co-op's item, coop.rs): through a quick slot, as the
    // whistle is used.
    // Only once the game allows items (just after a menu closes it doesn't, and the press was lost:
    // the co-op options, 2026-11-20); a press the game didn't take goes again, as the whistle's.
    let want = USE_GOODS.load(Ordering::Relaxed);
    let asked_at = USE_GOODS_AT.load(Ordering::Relaxed);
    // Halo movement keeps the game's gravity off, so to the game Chief is in the air: it allows him
    // nothing until it lands him (its landing, x202000, the whistle's window). Handed over standing
    // right on the ground he never lands (actions all off for seconds, 2026-11-20): lifted a little
    // once the game has him, he drops and lands.
    if want != 0 && !st.goods_lifted && ms.saturating_sub(asked_at) > 200 && calling() {
        st.goods_lifted = true;
        player.chr_ins.modules.physics.position.1 += GOODS_LIFT_M;
        log(&format!("ITEMS: Chief lifted {GOODS_LIFT_M} m for the game to land him (goods {want})"));
    }
    if want == 0 {
        st.goods_lifted = false;
    }
    if want != 0 && ms.saturating_sub(asked_at) > USE_GOODS_WAIT_MS {
        USE_GOODS.store(0, Ordering::Relaxed);
        log(&format!("ITEMS: goods {want} not used: the game didn't allow items for {:.1} s", USE_GOODS_WAIT_MS as f32 / 1000.0));
    } else if want != 0 && crate::input::in_gameplay() && st.restore.is_none() && goods_ready(player, ms.saturating_sub(asked_at)) {
        USE_GOODS.store(0, Ordering::Relaxed);
        match place_goods(player, want) {
            Ok((slot, borrowed, old_raw)) => {
                st.borrowed_raw = old_raw;
                let items = unsafe { &mut player.player_game_data.as_mut().equipment.equip_item_data };
                let prev = items.selected_quick_slot;
                items.selected_quick_slot = slot as i32;
                FORCE_USE_UNTIL.store(ms + USE_PRESS_MS, Ordering::Relaxed);
                WHISTLE_SEEN.store(false, Ordering::Relaxed);
                st.goods_press = Some((want, ms, 1));
                st.goods_until = ms + GOODS_HANDOVER_MS;
                st.restore = Some((slot as i32, prev, ms + RESTORE_AFTER_MS));
                st.borrowed = borrowed.map(|old| (slot, old, ms + RESTORE_AFTER_MS));
                log(&format!("ITEMS: goods {want} used from quick slot {slot}{}", if st.borrowed.is_some() { " (lent for it)" } else { "" }));
            }
            Err(e) => {
                log(&format!("ITEMS: goods {want} not used: {e}"));
                // Seamless Co-op's items come when the character rests at a grace.
                if (8_380_000..8_381_000).contains(&want) && e.contains("inventory") {
                    say("Rest at a terminal first: Seamless Co-op hands out its co-op items there");
                }
            }
        }
    }
    // The goods' press not seen by the game: again (3 presses at most).
    if let Some((id, at, n)) = st.goods_press {
        if WHISTLE_SEEN.load(Ordering::Relaxed) {
            st.goods_press = None;
        } else if ms.saturating_sub(at) > USE_PRESS_MS + 250 {
            if n >= 3 {
                st.goods_press = None;
                log(&format!("ITEMS: goods {id}: the game never took the press"));
            } else {
                FORCE_USE_UNTIL.store(ms + USE_PRESS_MS, Ordering::Relaxed);
                st.goods_press = Some((id, ms, n + 1));
                st.goods_until = ms + GOODS_HANDOVER_MS;
                if let Some(r) = st.restore.as_mut() {
                    r.2 = r.2.max(ms + RESTORE_AFTER_MS);
                }
                if let Some(b) = st.borrowed.as_mut() {
                    b.2 = b.2.max(ms + RESTORE_AFTER_MS);
                }
                log(&format!("ITEMS: goods {id}: pressed again ({})", n + 1));
            }
        }
    }

    // The whistle stays in the quick items (checked once a second).
    if st.whistle_checked.is_none_or(|t| now.duration_since(t).as_secs_f32() >= 1.0) && crate::input::in_gameplay() {
        st.whistle_checked = Some(now);
        ensure_whistle(player, &mut st);
    }

    // D-pad up: blow the whistle. Not while getting on: blown during the getting-on animation, it
    // left the game's ride flags on with Chief on foot (the frozen Warthog).
    let getting_on = {
        let r = &player.chr_ins.modules.ride;
        (r.is_mounting && !r.is_mounted && !RIDE_STUCK.load(Ordering::Relaxed))
            || st.mounted_at.is_some_and(|t| now.duration_since(t).as_secs_f32() < 1.5)
    };
    // The menu closes out of normal play (a menu of the game's, a cutscene).
    if menu_open() && !crate::input::in_gameplay() {
        close_menu();
    }
    if getting_on && SUMMON.load(Ordering::Relaxed) != 0 {
        SUMMON.store(0, Ordering::Relaxed);
        log("WARTHOG: still getting in; the menu's choice is ignored");
    }
    let asked = SUMMON.swap(0, Ordering::Relaxed);
    if asked != 0 && crate::input::in_gameplay() && st.restore.is_none() && st.call.is_none() {
        let mounted = player.chr_ins.modules.ride.is_mounted;
        if asked == GET_OFF {
            if mounted && st.flight.is_some() {
                log("WARTHOG: getting off: the Banshee lands first");
                st.landing = Some(now);
            } else if mounted {
                st.getting_off = Some((now, 1));
                get_off(player, &mut st, ms, 1, true);
            }
        } else if let Some(&want) = KINDS.get(asked as usize - 1) {
            if !available(want) {
                say(&format!("The {} needs {}: run Setup.bat again", want.label(), want.game()));
            } else if mounted && ACTIVE.load(Ordering::Relaxed) {
                if want != kind() {
                    // Riding: the menu swaps the vehicle on the spot.
                    log(&format!("WARTHOG: {} -> {}", kind().label(), want.label()));
                    stop_sounds(&mut st);
                    land(player, &mut st);
                    set_kind(want);
                    if let Some(s) = SNAP.try_lock().ok().and_then(|s| *s) {
                        crate::sound::play(&sound_key("start"), crate::sound::At::World { pos: s.pos, near: 4.0, far: 60.0 }, 0.9);
                    }
                }
            } else if !mounted && !has_whistle(player) {
                // Before Melina gives the whistle there's no Torrent to bring (user, 2026-11-21: "make
                // the message read 'you havent unlocked vehicles yet'").
                say(NO_VEHICLES);
                log("WARTHOG: no Spectral Steed Whistle yet: no vehicles");
            } else if !mounted {
                set_kind(want);
                log(&format!("WARTHOG: calling the {}", want.label()));
                st.call = Some((now, None));
                st.call_retried = false;
            }
        }
    }
    // The call: the game gets Chief, the whistle goes once it lets him use an item (on the ground),
    // and the call ends when Torrent comes (or the game doesn't bring it).
    if let Some((since, blown)) = st.call {
        let r = &player.chr_ins.modules.ride;
        // Stale flags (the ride called off) don't count as Torrent coming.
        let coming = (r.is_mounting || r.is_mounted) && !RIDE_STUCK.load(Ordering::Relaxed);
        let waited = now.duration_since(since).as_secs_f32();
        if coming || waited > CALL_MAX_SECS || !crate::input::in_gameplay() {
            if blown.is_some() && !coming && waited > CALL_MAX_SECS {
                log("WARTHOG: no Torrent after the whistle (the game refused it here?)");
                if let Some(chr) = torrent_mut(player, None) {
                    let p = &chr.modules.physics.position;
                    let d = sub([p.0, p.1, p.2], pos_now(player));
                    log(&format!(
                        "WARTHOG: Torrent: npc {}, hp {}/{}, {:.1} m away ({:.1} m above), gravity off {} x{:.2}, drawn {}",
                        chr.npc_id,
                        chr.modules.data.hp,
                        chr.modules.data.max_hp,
                        dot(d, d).sqrt(),
                        d[1],
                        chr.modules.physics.gravity_disabled,
                        chr.modules.physics.gravity_multiplier,
                        chr.chr_flags1c5.enable_render()
                    ));
                }
            }
            st.call = None;
            if blown.is_some() && !coming && waited > CALL_MAX_SECS && !st.call_retried && crate::input::in_gameplay() {
                log("WARTHOG: calling again");
                st.call_retried = true;
                st.call = Some((now, None));
            } else if blown.is_some() && !coming && waited > CALL_MAX_SECS {
                // Elden Ring wouldn't bring Torrent (somewhere it can't come, or the game took no
                // presses): say so rather than nothing.
                say("The vehicle can't come here");
            }
        } else if blown.is_some() {
            // Blown but not registered by the game: press again (the quick item kept selected).
            let presses = WHISTLE_PRESSES.load(Ordering::Relaxed);
            if !WHISTLE_SEEN.load(Ordering::Relaxed)
                && presses < WHISTLE_MAX_PRESSES
                && ms >= WHISTLE_PRESSED_AT.load(Ordering::Relaxed) + WHISTLE_REPRESS_MS
            {
                WHISTLE_PRESSES.store(presses + 1, Ordering::Relaxed);
                WHISTLE_PRESSED_AT.store(ms, Ordering::Relaxed);
                FORCE_USE_UNTIL.store(ms + USE_PRESS_MS, Ordering::Relaxed);
                if let Some(r) = st.restore.as_mut() {
                    r.2 = r.2.max(ms + RESTORE_AFTER_MS);
                }
                log(&format!("WARTHOG: the game didn't take the whistle: pressing again ({})", presses + 1));
            }
        } else if blown.is_none() {
            // Only once the game lets Chief use an item: blown while it doesn't (its animation
            // 202000 after Halo movement hands Chief over, the falls a000_004xxx), the whistle brings
            // no Torrent.
            let allowed = player.chr_ins.modules.action_request.possible_action_inputs.use_item();
            // Or settled: out of 202000 and the falls (standing still the game often doesn't flag items
            // allowed, and its whistle works then: animation 0, 2026-11-14).
            let ta = &player.chr_ins.modules.time_act;
            let anim = ta.anim_queue[ta.read_idx as usize % ta.anim_queue.len()].anim_id;
            // By the animation within its group: the id carries the weapon style's group (a012: 12202000
            // is the hand-over, 2026-11-20); compared whole, Chief counted as settled at once, the
            // whistle went at 0.17 s mid hand-over and the game refused it (the 11-15 "no Torrent after
            // the whistle" calls).
            let sub = anim.rem_euclid(1_000_000);
            let settled = waited > 0.15 && sub != 202000 && !(4000..5000).contains(&sub);
            if allowed || settled || waited > CALL_READY_SECS {
                st.call = Some((since, Some(now)));
                blow_whistle(player, &mut st, ms, allowed, waited);
            }
        }
    }
    // A goods use too (co-op: Seamless Co-op's items): while Halo movement has Chief the game allows
    // him nothing (its actions all off, 2026-11-20), so movement.rs hands him over as for the whistle.
    let goods_busy = USE_GOODS.load(Ordering::Relaxed) != 0 || ms < st.goods_until;
    CALLING.store(st.call.is_some() || goods_busy, Ordering::Relaxed);

    let ride = &player.chr_ins.modules.ride;
    let flags = ride.is_mounted || ride.is_mounting;
    let (is_mounted, is_mounting) = (ride.is_mounted, ride.is_mounting);
    // Getting on flips "mounting" off a moment before "mounted" comes on: ride through the gap.
    if flags {
        st.ride_seen = Some(now);
    }
    if is_mounting && !is_mounted {
        st.mounting_since.get_or_insert(now);
    } else {
        st.mounting_since = None;
    }
    let mut riding = st.ride_seen.is_some_and(|t| now.duration_since(t).as_secs_f32() < 0.5);
    let mount_pos = {
        let p = &ride.mount_data.mount_position;
        [p.0, p.1, p.2]
    };
    let pos_player = {
        let p = &player.chr_ins.modules.physics.position;
        [p.0, p.1, p.2]
    };

    // Torrent: hidden (the Warthog is drawn instead); where it is and which way it faces.
    let torrent = (if riding { torrent_mut(player, Some(mount_pos)) } else { None }).map(|chr| {
        hide(chr);
        let ph = &chr.modules.physics;
        let q = &ph.orientation;
        ([ph.position.0, ph.position.1, ph.position.2], (q.0, q.1, q.2, q.3))
    });

    // Is Chief really on Torrent? The flags alone once stayed on with him on foot.
    if !flags {
        if RIDE_STUCK.swap(false, Ordering::Relaxed) {
            log("WARTHOG: the game's ride flags are off again");
        }
        st.off_since = None;
    } else {
        let away = torrent.map(|(tp, _)| dot(sub(tp, pos_player), sub(tp, pos_player)).sqrt());
        let why = if st.mounting_since.is_some_and(|t| now.duration_since(t).as_secs_f32() > MOUNTING_MAX_SECS) {
            Some("he has been getting on for too long")
        } else {
            match away {
                None => Some("Torrent is gone"),
                Some(d) if d > RIDER_MAX_DISTANCE => Some("Chief is away from Torrent"),
                _ => None,
            }
        };
        match why {
            None => {
                st.off_since = None;
                // Really riding again (the game took Chief onto Torrent after a stale call-off).
                if is_mounted && RIDE_STUCK.swap(false, Ordering::Relaxed) {
                    log("WARTHOG: riding again");
                }
            }
            Some(_) if RIDE_STUCK.load(Ordering::Relaxed) => {}
            Some(w) => {
                let since = *st.off_since.get_or_insert(now);
                if now.duration_since(since).as_secs_f32() >= STUCK_SECS {
                    RIDE_STUCK.store(true, Ordering::Relaxed);
                    log(&format!(
                        "WARTHOG: the game says riding (mounted {is_mounted}, mounting {is_mounting}) but {w} (Torrent {:.1} m from Chief): the ride is over",
                        away.unwrap_or(-1.0)
                    ));
                }
            }
        }
    }
    if RIDE_STUCK.load(Ordering::Relaxed) {
        riding = false;
    }

    if !riding {
        land(player, &mut st);
        st.landing = None;
        st.off_at = None;
        st.getting_off = None;
        if ACTIVE.swap(false, Ordering::Relaxed) {
            log("WARTHOG: out");
            stop_sounds(&mut st);
            crate::sound::play(&sound_key("stop"), crate::sound::At::Head, 0.6);
            crate::sound::play("vehicle:warthog:exit", crate::sound::At::Head, 0.8);
        }
        st.mounted_at = None;
        st.last = None;
        return;
    }
    // Without Torrent's character, the rider's record of where it is (never the rider: that's up on its back).
    let mount_ok = mount_pos.iter().all(|v| v.is_finite()) && (mount_pos[0] != 0.0 || mount_pos[2] != 0.0) && dot(sub(mount_pos, pos_player), sub(mount_pos, pos_player)) < 25.0;
    let (mut pos, q) = torrent.unwrap_or((if mount_ok { mount_pos } else { add(pos_player, [0.0, -1.6, 0.0]) }, (0.0, 0.0, 0.0, 1.0)));
    // The Banshee flies: the mod moves Torrent (once Chief is in the saddle).
    if kind().flies() && is_mounted && torrent.is_some() && st.off_at.is_none() && st.getting_off.is_none() {
        let dt = st.last.map_or(0.0, |(_, _, t)| now.duration_since(t).as_secs_f32()).clamp(0.0, 0.1);
        let fwd0 = st.last.map(|(_, f, _)| f).unwrap_or([0.0, 0.0, 1.0]);
        let landing = st.landing.is_some();
        if let Some(chr) = torrent_mut(player, Some(pos)) {
            // Chief's seat, from where he sits now (once, as the flight begins).
            let seat = sub(pos_now(player), pos);
            let (next, grounded) = fly(&mut st, chr, pos, fwd0, dt, landing);
            pos = next;
            if let Some(f) = st.flight.as_mut() {
                let rider = *f.rider.get_or_insert(if seat[1].abs() < 3.0 && dot(seat, seat) < 9.0 { seat } else { [0.0, 1.3, 0.0] });
                let ph = &mut player.chr_ins.modules.physics;
                let at = add(next, rider);
                ph.position.0 = at[0];
                ph.position.1 = at[1];
                ph.position.2 = at[2];
                ph.chr_proxy_pos_update_requested = true;
            }
            // Down: its gravity back, it settles, then the whistle (a few seconds at most).
            if landing && (grounded || st.landing.is_some_and(|t| now.duration_since(t).as_secs_f32() > 8.0)) {
                land(player, &mut st);
                st.landing = None;
                // The game walks Torrent a step first: after the mod has moved it, the game refuses
                // the whistle in the saddle until it has moved Torrent itself (2026-11-14: four
                // whistles refused after a landing; one taken after a short drive).
                NUDGE_UNTIL.store(clock_ms() + 600, Ordering::Relaxed);
                st.off_at = Some(now + std::time::Duration::from_millis(1100));
                log("WARTHOG: the Banshee is down (the game walks it a step)");
            }
        }
        player.chr_ins.modules.fall.fall_timer = 0.0;
    } else if st.flight.is_some() {
        land(player, &mut st);
    }
    // The get-off whistle, once the game lets Chief use an item (or after 1.5 s); while he's still
    // in the saddle, again every 1.5 s (a press the game didn't take was lost: the Banshee took off
    // again, 2026-11-14), four times at most.
    let item_ok = player.chr_ins.modules.action_request.possible_action_inputs.use_item();
    if let Some(t) = st.off_at.filter(|t| now >= *t) {
        if !is_mounted {
            st.off_at = None;
        } else if (item_ok || now.duration_since(t).as_secs_f32() > 1.5) && st.restore.is_none() {
            st.off_at = None;
            st.getting_off = Some((now, 1));
            get_off(player, &mut st, ms, 1, item_ok);
        }
    }
    if let Some((at, n)) = st.getting_off {
        if !is_mounted {
            st.getting_off = None;
        } else if now.duration_since(at).as_secs_f32() > 1.5 && st.restore.is_none() {
            if n < 4 {
                log(&format!("WARTHOG: still in the saddle: again ({})", n + 1));
                st.getting_off = Some((now, n + 1));
                get_off(player, &mut st, ms, n + 1, item_ok);
            } else {
                log("WARTHOG: the game wouldn't take Chief off");
                // As in Elden Ring: no getting off without room to step down (against a wall, in brush).
                say("No room to get off here");
                st.getting_off = None;
            }
        }
    }
    FLYING.store(st.flight.is_some(), Ordering::Relaxed);
    if !ACTIVE.swap(true, Ordering::Relaxed) {
        log(&format!(
            "WARTHOG: in ({}){}",
            kind().label(),
            if torrent.is_some() { "" } else if mount_ok { " (Torrent's character not found; using the mount position)" } else { " (Torrent not found; below Chief)" }
        ));
        st.mounted_at = Some(now);
        crate::sound::play("vehicle:warthog:enter", crate::sound::At::Head, 0.8);
        crate::sound::play(&sound_key("start"), crate::sound::At::World { pos, near: 4.0, far: 60.0 }, 0.9);
    }

    // Motion: velocity from the feet, heading from Torrent's orientation.
    let dt = st.last.map_or(0.0, |(_, _, t)| now.duration_since(t).as_secs_f32()).clamp(0.0, 0.1);
    let vel = match st.last {
        Some((p, _, _)) if dt > 1e-4 => scale(sub(pos, p), 1.0 / dt),
        _ => [0.0; 3],
    };
    // Torrent's own axes when its character was found (else none: the heading comes from travel).
    let cands = if torrent.is_some() {
        [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]].map(|a| flat_norm(rotate(q, a)))
    } else {
        [None; 4]
    };
    let flat_speed = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let ground_run = torrent.is_some() && st.flight.is_none() && !kind().flies() && flat_speed > 3.0 && flat_speed < 40.0;
    if let (true, Some(a)) = (ground_run, st.axis) {
        let vd = [vel[0] / flat_speed, 0.0, vel[2] / flat_speed];
        let agree = cands[a].map_or(1.0, |c| dot(c, vd));
        st.axis_doubt = if agree < 0.3 { st.axis_doubt + dt } else { (st.axis_doubt - dt).max(0.0) };
        if st.axis_doubt > 1.5 {
            log(&format!("WARTHOG: Torrent runs away from its nose (axis {}): learning it again", ["+Z", "-Z", "+X", "-X"][a]));
            st.axis = None;
            st.axis_score = [0.0; 4];
            st.axis_doubt = 0.0;
        }
    }
    if ground_run && st.axis.is_none() {
        let vd = [vel[0] / flat_speed, 0.0, vel[2] / flat_speed];
        for (i, c) in cands.iter().enumerate() {
            st.axis_score[i] += c.map_or(0.0, |c| dot(c, vd)) * dt;
        }
        let (best, score) = st.axis_score.iter().enumerate().fold((0, f32::MIN), |b, (i, s)| if *s > b.1 { (i, *s) } else { b });
        if score > 1.5 {
            st.axis = Some(best);
            log(&format!("WARTHOG: Torrent's nose is local axis {}", ["+Z", "-Z", "+X", "-X"][best]));
        }
    }
    let fwd = if let Some(f) = st.flight {
        f.heading
    } else {
        st.axis
            .and_then(|a| cands[a])
            .or_else(|| if flat_speed > 1.0 { flat_norm(vel) } else { None })
            .or(st.last.map(|(_, f, _)| f))
            .or(cands[0])
            .unwrap_or([0.0, 0.0, 1.0])
    };
    let side = cross([0.0, 1.0, 0.0], fwd);
    let k = (dt * 6.0).min(1.0);
    let speed = dot(vel, fwd);
    st.speed += (if speed.abs() < 40.0 { speed } else { 0.0 } - st.speed) * k;
    let turn = match st.last {
        Some((_, f, _)) if dt > 1e-4 => dot(sub(fwd, f), side) / dt,
        _ => 0.0,
    };
    st.turn += (turn.clamp(-4.0, 4.0) - st.turn) * k;
    st.spin += st.speed * dt;

    // Lean with the ground under the wheels.
    let h = |p: V3| crate::combat::ground_below(p).map(|g| g[1]);
    let (half_base, half_track) = kind().probes();
    let (front, back) = (h(add(pos, scale(fwd, half_base))), h(add(pos, scale(fwd, -half_base))));
    let (left, right) = (h(add(pos, scale(side, half_track))), h(add(pos, scale(side, -half_track))));
    let pitch = match (front, back) {
        (Some(f), Some(b)) => ((f - b) / (2.0 * half_base)).atan().clamp(-0.6, 0.6),
        _ => 0.0,
    };
    let roll = match (left, right) {
        (Some(l), Some(r)) => ((l - r) / (2.0 * half_track)).atan().clamp(-0.5, 0.5),
        _ => 0.0,
    };
    let kk = (dt * 8.0).min(1.0);
    let (pitch, roll) = match st.flight {
        Some(f) => (f.pitch, f.roll),
        None => (pitch, roll),
    };
    st.pitch += (pitch - st.pitch) * kk;
    st.roll += (roll - st.roll) * kk;
    st.last = Some((pos, fwd, now));

    // Engine (left and right tracks), pitched by speed; horn while the stick is held in.
    if st.engine.is_empty() {
        for side_off in [-0.6f32, 0.6] {
            let at = add(pos, scale(side, side_off));
            if let Some(id) = crate::sound::play_loop_index(&sound_key("engine"), if side_off < 0.0 { 0 } else { 1 }, crate::sound::At::World { pos: at, near: 4.0, far: 70.0 }, 0.8) {
                st.engine.push(id);
            } else {
                break;
            }
        }
    }
    let pitch_ratio = 0.85 + (st.speed.abs() / 20.0).min(1.0) * 0.6;
    for (i, id) in st.engine.iter().enumerate() {
        let off = if i == 0 { -0.6 } else { 0.6 };
        crate::sound::move_to(*id, add(pos, scale(side, off)));
        crate::sound::set_pitch(*id, pitch_ratio);
    }
    let horn = HORN.load(Ordering::Relaxed) && crate::input::in_gameplay() && kind().horn();
    if horn && !st.horn_down {
        crate::sound::play(&sound_key("horn_in"), crate::sound::At::World { pos, near: 6.0, far: 120.0 }, 1.0);
        st.horn = crate::sound::play_loop(&sound_key("horn"), crate::sound::At::World { pos, near: 6.0, far: 120.0 }, 1.0);
    } else if !horn && st.horn_down {
        if let Some(id) = st.horn.take() {
            crate::sound::finish(id);
        }
    }
    st.horn_down = horn;
    if let Some(id) = st.horn {
        crate::sound::move_to(id, pos);
    }

    let snap = Snap {
        pos,
        fwd,
        pitch: st.pitch,
        roll: st.roll,
        speed: st.speed,
        turn: st.turn,
        distance: st.spin,
        since_mount: st.mounted_at.map_or(0.0, |t| now.duration_since(t).as_secs_f32()),
        kind: kind(),
        trick: st.trick.map(|(name, at, _)| (name, now.duration_since(at).as_secs_f32())),
    };
    if let Ok(mut s) = SNAP.lock() {
        *s = Some(snap);
    }
    if !st.logged {
        st.logged = true;
        log(&format!("WARTHOG: drawing at Torrent ({:.1}, {:.1}, {:.1})", pos[0], pos[1], pos[2]));
    }
}

fn pos_now(player: &PlayerIns) -> V3 {
    let p = &player.chr_ins.modules.physics.position;
    [p.0, p.1, p.2]
}

/// Banshee flight (m/s, m/s^2): toward the view, reverse, strafe, climb / sink, the boost, and how
/// quickly it gets there. It hovers this high at least above the ground.
const FLY_SPEED: f32 = 18.0;
const FLY_BOOST: f32 = 32.0;
const FLY_BACK: f32 = 6.0;
const FLY_STRAFE: f32 = 9.0;
const FLY_CLIMB: f32 = 8.0;
const FLY_RESPONSE: f32 = 2.2;
const FLY_CLEARANCE: f32 = 0.35;
/// A barrel roll's sideways throw, a flip's up and back (m/s).
const FLY_ROLL: f32 = 13.0;
const FLY_FLIP_UP: f32 = 7.0;
const FLY_FLIP_BACK: f32 = 5.0;

/// One frame of Banshee flight: Torrent's new position (written into its physics, the game's gravity
/// off, its fall timer held at zero).
fn fly(st: &mut State, chr: &mut ChrIns, pos: V3, fwd0: V3, dt: f32, landing: bool) -> (V3, bool) {
    let ph = &mut chr.modules.physics;
    let f = st.flight.get_or_insert_with(|| {
        log("WARTHOG: the Banshee takes off (the mod flies Torrent)");
        // Facing where you look (Torrent's own nose may not be known yet).
        let heading = VIEW_FWD.try_lock().ok().and_then(|v| *v).and_then(flat_norm).unwrap_or(fwd0);
        Flight { vel: [0.0; 3], heading, pitch: 0.0, roll: 0.0, gravity: ph.gravity_multiplier, rider: None }
    });
    let heading0 = f.heading;
    ph.gravity_disabled = true;
    ph.gravity_multiplier = 0.0;
    let view = VIEW_FWD.try_lock().ok().and_then(|v| *v).unwrap_or(heading0);
    let look = {
        let l = dot(view, view).sqrt();
        if l > 1e-4 { scale(view, 1.0 / l) } else { heading0 }
    };
    let flat = flat_norm(look).unwrap_or(heading0);
    let right = [flat[2], 0.0, -flat[0]];
    let input = crate::input::movement_input();
    let ahead = input.forward.clamp(-1.0, 1.0);
    let boost = (crate::input::lt_held() || crate::input::b_held()) && ahead > 0.2;
    let mut target = if ahead >= 0.0 { scale(look, ahead * if boost { FLY_BOOST } else { FLY_SPEED }) } else { scale(flat, ahead * FLY_BACK) };
    target = add(target, scale(right, input.right.clamp(-1.0, 1.0) * FLY_STRAFE));
    // Tricks (A with a direction): a barrel roll throws it sideways, a flip up and back.
    let pressed = input.jump_presses != st.jumps_seen;
    st.jumps_seen = input.jump_presses;
    if st.trick.is_some_and(|(_, at, len)| at.elapsed().as_secs_f32() >= len) {
        st.trick = None;
    }
    let f = st.flight.as_mut().expect("flying");
    if pressed && st.trick.is_none() && !landing {
        let trick = if input.right > 0.5 {
            Some(("vehicle:roll_right", 1.3, scale(right, FLY_ROLL)))
        } else if input.right < -0.5 {
            Some(("vehicle:roll_left", 1.3, scale(right, -FLY_ROLL)))
        } else if input.forward < -0.5 {
            Some(("vehicle:roll_back", 1.47, add([0.0, FLY_FLIP_UP, 0.0], scale(flat, -FLY_FLIP_BACK))))
        } else {
            None
        };
        if let Some((name, len, push)) = trick {
            log(&format!("WARTHOG: Banshee trick: {name}"));
            f.vel = add(f.vel, push);
            st.trick = Some((name, Instant::now(), len));
        }
    }
    if landing {
        target = [0.0, -FLY_CLIMB, 0.0];
    }
    let k = (dt * FLY_RESPONSE).min(1.0);
    for i in 0..3 {
        f.vel[i] += (target[i] - f.vel[i]) * k;
    }
    let mut step = scale(f.vel, dt);
    // Walls and ceilings stop it (cast from the middle of Torrent's body).
    let len = dot(step, step).sqrt();
    if len > 1e-4 {
        let from = add(pos, [0.0, 1.0, 0.0]);
        if let Some(hit) = crate::combat::cast(from, scale(step, (len + 0.8) / len)) {
            let d = dot(sub(hit, from), sub(hit, from)).sqrt();
            let allowed = (d - 0.8).max(0.0);
            step = scale(step, allowed / (len + 0.8).max(1e-4) * ((len + 0.8) / len));
            f.vel = scale(f.vel, 0.2);
        }
    }
    let mut next = add(pos, step);
    // Never below the ground (it hovers; landing, it comes down onto it).
    let floor = if landing { 0.02 } else { FLY_CLEARANCE };
    let mut grounded = false;
    if let Some(g) = crate::combat::ground_below(add(next, [0.0, 2.0, 0.0])) {
        if next[1] <= g[1] + floor {
            next[1] = g[1] + floor;
            f.vel[1] = f.vel[1].max(0.0);
            grounded = true;
        }
    }
    ph.position.0 = next[0];
    ph.position.1 = next[1];
    ph.position.2 = next[2];
    ph.chr_proxy_pos_update_requested = true;
    chr.modules.fall.fall_timer = 0.0;
    // The nose turns toward the view; it pitches with the climb and banks into turns and strafes.
    let turn = cross(f.heading, flat)[1];
    let kh = (dt * 3.0).min(1.0);
    f.heading = flat_norm(add(f.heading, scale(sub(flat, f.heading), kh))).unwrap_or(flat);
    let speed = dot(f.vel, f.vel).sqrt();
    let pitch_target = (f.vel[1] / speed.max(4.0)).clamp(-0.8, 0.8).asin() * 0.8;
    let bank = (-turn * 2.5 - input.right * 0.35).clamp(-0.7, 0.7);
    f.pitch += (pitch_target - f.pitch) * kh;
    f.roll += (bank - f.roll) * kh;
    (next, grounded)
}

/// The flight ends (got off, swapped vehicle): Torrent's gravity back.
fn land(player: &PlayerIns, st: &mut State) {
    let Some(f) = st.flight.take() else { return };
    FLYING.store(false, Ordering::Relaxed);
    if let Some(chr) = torrent_mut(player, None) {
        chr.modules.physics.gravity_disabled = false;
        chr.modules.physics.gravity_multiplier = if f.gravity > 0.0 { f.gravity } else { 1.0 };
        chr.modules.fall.fall_timer = 0.0;
    }
    log("WARTHOG: the Banshee's flight is over (Torrent's gravity back)");
}

/// Selects the Spectral Steed Whistle and presses "use item" for a moment (the input hook does).
fn blow_whistle(player: &mut PlayerIns, st: &mut State, ms: u64, allowed: bool, waited: f32) {
    let items = unsafe { &mut player.player_game_data.as_mut().equipment.equip_item_data };
    let slot = items.quick_slots.iter().position(|s| is_whistle(s.gaitem_handle));
    match slot {
        Some(i) => {
            let prev = items.selected_quick_slot;
            items.selected_quick_slot = i as i32;
            FORCE_USE_UNTIL.store(ms + USE_PRESS_MS, Ordering::Relaxed);
            WHISTLE_SEEN.store(false, Ordering::Relaxed);
            WHISTLE_PRESSES.store(1, Ordering::Relaxed);
            WHISTLE_PRESSED_AT.store(ms, Ordering::Relaxed);
            st.restore = Some((i as i32, prev, ms + RESTORE_AFTER_MS));
            log(&format!(
                "WARTHOG: whistle (quick slot {i}) after {:.2} s{}",
                waited,
                if allowed { "" } else { " (the game still didn't allow items)" }
            ));
        }
        None => say(NO_VEHICLES),
    }
}

/// A line for the HUD from other modules (co-op).
pub fn say_public(text: &str) {
    say(text);
}

/// A goods item to use through a quick slot (0: none), and when it was asked for (clock ms). Any
/// thread; the game thread uses it once the game allows items, or gives up after USE_GOODS_WAIT_MS.
static USE_GOODS: AtomicU32 = AtomicU32::new(0);
static USE_GOODS_AT: AtomicU64 = AtomicU64::new(0);
const USE_GOODS_WAIT_MS: u64 = 5000;
/// The game keeps Chief this long after a goods press (the item's animation).
const GOODS_HANDOVER_MS: u64 = 2500;

/// Uses goods `id` (in the inventory) as if picked from the quick items: co-op's Seamless Co-op item.
pub fn use_goods(id: u32) {
    USE_GOODS_AT.store(clock_ms(), Ordering::Relaxed);
    USE_GOODS.store(id, Ordering::Relaxed);
    // The game allows Chief nothing until it has moved him itself (held at idle by Halo movement:
    // its actions all off; in its own walk, 12004000, all on; 2026-11-20): it walks him a step, as
    // Torrent's after a Banshee landing.
    NUDGE_UNTIL.store(clock_ms() + 150 + GOODS_NUDGE_MS, Ordering::Relaxed);
}
/// The step the game walks Chief before a goods use (ms of stick forward).
const GOODS_NUDGE_MS: u64 = 450;
/// How far Chief is lifted for the game to land him before a goods use.
const GOODS_LIFT_M: f32 = 0.2;

/// A goods use can go: the game flags items allowed, or Chief has settled (out of the hand-over
/// animation 202000 and the falls a000_004xxx; standing still the game often doesn't flag items
/// allowed and they work, as the whistle found: after the pause menu closes it stayed unflagged
/// for 5 s and the co-op items were never used, user 2026-11-20 "nothing happens"), or 1.5 s passed.
fn goods_ready(player: &PlayerIns, waited_ms: u64) -> bool {
    let allowed = player.chr_ins.modules.action_request.possible_action_inputs.use_item();
    let ta = &player.chr_ins.modules.time_act;
    let anim = ta.anim_queue[ta.read_idx as usize % ta.anim_queue.len()].anim_id;
    // Not "settled": Chief held at idle by Halo movement (12000000) is allowed nothing; the game allows
    // items during its hand-over animation (12202000), so wait for that (measured 2026-11-20).
    let _ = anim;
    let ready = allowed || waited_ms > 3000;
    if ready {
        log(&format!("ITEMS: goods use goes after {waited_ms} ms (items allowed: {allowed}, animation {anim})"));
    }
    ready
}

/// Puts goods `id` in a quick slot: the one holding it, else a free one, else the last slot lent for
/// the use (returns what that held). Checked like the whistle's placement.
fn place_goods(player: &mut PlayerIns, id: u32) -> Result<(usize, Option<EquipDataItem>, Option<u32>), String> {
    let items = unsafe { &mut player.player_game_data.as_mut().equipment.equip_item_data };
    if let Some(i) = items.quick_slots.iter().position(|s| s.gaitem_handle.category_raw() == 3 && s.gaitem_handle.selector() == id) {
        fix_quick_item(player, i, id);
        return Ok((i, None, None));
    }
    let item = ItemId::new(ItemCategory::Goods, id).map_err(|_| "bad goods id".to_string())?;
    let data = &items.inventory.items_data;
    let (Some(index), Some(entry)) = (data.find_item_idx(item), data.get_entry(item)) else {
        return Err("not in the inventory".into());
    };
    let handle = entry.gaitem_handle;
    // The flasks' slots number differently (and the flasks are off): not checked, and free to use.
    for s in items.quick_slots.iter() {
        let h = s.gaitem_handle;
        if h.category_raw() != 3 || s.index < 0 || crate::input::is_flask_slot(h) {
            continue;
        }
        let Ok(gid) = ItemId::new(ItemCategory::Goods, h.selector()) else { continue };
        if data.find_item_idx(gid) != Some(s.index as u32) {
            return Err(format!("quick slot numbering differs (goods {} at {})", h.selector(), s.index));
        }
    }
    let empty = |s: &EquipDataItem| s.index < 0 || s.gaitem_handle.selector() == 0 || crate::input::is_flask_slot(s.gaitem_handle);
    let (slot, lent) = match items.quick_slots.iter().position(empty) {
        // A flask's slot is lent too: the flask goes back after.
        Some(i) if crate::input::is_flask_slot(items.quick_slots[i].gaitem_handle) => {
            (i, Some(EquipDataItem { gaitem_handle: items.quick_slots[i].gaitem_handle, index: items.quick_slots[i].index }))
        }
        Some(i) => (i, None),
        None => {
            let i = items.quick_slots.len() - 1;
            (i, Some(EquipDataItem { gaitem_handle: items.quick_slots[i].gaitem_handle, index: items.quick_slots[i].index }))
        }
    };
    items.quick_slots[slot] = EquipDataItem { gaitem_handle: handle, index: index as i32 };
    let old_raw = quick_item_raw(player, slot);
    set_quick_item_raw(player, slot, goods_item_raw(id));
    Ok((slot, lent, old_raw))
}

/// Goods `id` as the game's item id (goods are category 4, the top bits).
fn goods_item_raw(id: u32) -> u32 {
    0x4000_0000 | id
}

/// The game's own record of each quick slot's item (ChrAsmEquipEntries.quick_tems): "use item" takes
/// the selected slot's item from it. Every quick slot the mod writes sets it too: a slot written
/// without it showed the whistle but used nothing (user, 2026-11-21, a new character: "even after
/// reciving the steed whistle from melina i cannot summon vehicles"; on the older saves the player
/// had put the whistle there through the game's menu).
fn quick_item_raw(player: &PlayerIns, slot: usize) -> Option<u32> {
    let e = unsafe { &player.player_game_data.as_ref().equipment.equipment_entries };
    e.quick_tems.get(slot).map(|x| unsafe { *(x as *const eldenring::cs::OptionalItemId as *const u32) })
}

fn set_quick_item_raw(player: &mut PlayerIns, slot: usize, raw: u32) {
    let g = unsafe { &mut player.player_game_data.as_mut().equipment };
    if let Some(x) = g.equipment_entries.quick_tems.get_mut(slot) {
        *x = eldenring::cs::OptionalItemId::from(raw);
    }
    // The item data's pointer to the entries, if it is another copy than the one above.
    let ours = std::ptr::addr_of!(g.equipment_entries) as usize;
    let theirs = unsafe { *(std::ptr::addr_of!(g.equip_item_data.equip_entries) as *const usize) };
    if theirs != 0 && theirs != ours && crate::rtti::read_usize(theirs).is_some() {
        let e = unsafe { &mut *(theirs as *mut eldenring::cs::ChrAsmEquipEntries) };
        if let Some(x) = e.quick_tems.get_mut(slot) {
            *x = eldenring::cs::OptionalItemId::from(raw);
        }
    }
}

/// A quick slot holding goods `id` whose item record says otherwise gets it set (logged).
fn fix_quick_item(player: &mut PlayerIns, slot: usize, id: u32) {
    let want = goods_item_raw(id);
    let have = quick_item_raw(player, slot);
    if have != Some(want) {
        set_quick_item_raw(player, slot, want);
        log(&format!("ITEMS: quick slot {slot} holds goods {id} but the game's item record had {have:08X?}: set"));
    }
}

/// What the HUD says when a vehicle is called before Melina has given the whistle.
const NO_VEHICLES: &str = "You haven't unlocked vehicles yet";

/// The character has the Spectral Steed Whistle (in the quick items or the inventory).
fn has_whistle(player: &mut PlayerIns) -> bool {
    let items = unsafe { &player.player_game_data.as_ref().equipment.equip_item_data };
    if items.quick_slots.iter().any(|s| is_whistle(s.gaitem_handle)) {
        return true;
    }
    let Ok(id) = ItemId::new(ItemCategory::Goods, WHISTLE_GOODS_ID) else { return false };
    items.inventory.items_data.get_entry(id).is_some()
}

fn is_whistle(h: eldenring::cs::GaitemHandle) -> bool {
    h.category_raw() == 3 && h.selector() == WHISTLE_GOODS_ID
}

/// Puts the Spectral Steed Whistle in the quick items if it isn't there (user, 2026-10-31: "force
/// the steed whistle in the quick item slots so that summoning the warthog is always possible"):
/// the first free slot, else a flask's (Elden Ring's items are off), else the last. A quick slot is
/// the item's handle and its inventory slot (key items first, then normal items: the inventory's
/// own item-id table), checked against the goods already in the quick items before writing.
fn ensure_whistle(player: &mut PlayerIns, st: &mut State) {
    let items = unsafe { &mut player.player_game_data.as_mut().equipment.equip_item_data };
    // Test hook: settings file "warthogtest" with "unwhistle" takes the whistle out of the quick items.
    let test = crate::paths::settings("warthogtest");
    if let Ok(text) = std::fs::read_to_string(&test) {
        let _ = std::fs::remove_file(&test);
        // "stuck": the ride flags on with Chief on foot (the frozen-Warthog state), to check the
        // ride is called off.
        if text.trim() == "stuck" {
            player.chr_ins.modules.ride.is_mounting = true;
            log("WARTHOG TEST: ride flag 'mounting' set with Chief on foot");
            return;
        }
        if text.trim() == "unstuck" {
            player.chr_ins.modules.ride.is_mounting = false;
            log("WARTHOG TEST: ride flag 'mounting' cleared");
            return;
        }
        // "items": every inventory entry (key items, normal items, the multiplayer key items) with its
        // category, param id, quantity and acquisition order (finding Seamless Co-op's items).
        if text.trim() == "items" {
            use fromsoftware_shared::NonEmptyIteratorExt;
            let data = &items.inventory.items_data;
            let multi = unsafe { std::slice::from_raw_parts(data.multiplay_key_items_head.as_ptr(), data.multiplay_key_items_capacity as usize) };
            let lists: [(&str, &[fromsoftware_shared::MaybeEmpty<eldenring::cs::EquipInventoryDataListEntry>]); 3] =
                [("key", data.current_key_entries()), ("normal", data.normal_entries()), ("multiplay", multi)];
            for (name, list) in lists {
                for (i, e) in list.iter().non_empty().enumerate() {
                    log(&format!(
                        "ITEMS TEST: {name} #{i}: {:?} {} x{} sort {} new {} handle {:?}",
                        e.item_id.category(),
                        e.item_id.param_id(),
                        e.quantity,
                        e.sort_id,
                        e.is_new,
                        e.gaitem_handle
                    ));
                }
            }
            return;
        }
        // "goodsrows": the highest goods rows in the item table (Seamless Co-op adds its own) and every
        // goods id in the inventory, with each row's type, icon and sort order.
        // "goods <from> <to>": every goods row in that id range (type, icon, ref, sort) and how many
        // the inventory holds.
        if let ["goods", from, to] = text.split_whitespace().collect::<Vec<_>>().as_slice() {
            use eldenring::cs::{EquipParamGoods, SoloParamRepository};
            let (Ok(from), Ok(to)) = (from.parse::<u32>(), to.parse::<u32>()) else { return };
            if let Ok(repo) = unsafe { SoloParamRepository::instance() } {
                let data = &items.inventory.items_data;
                for id in from..=to {
                    let Some(g) = repo.get::<EquipParamGoods>(id) else { continue };
                    let qty = data.items().find(|e| e.item_id.category() == eldenring::cs::ItemCategory::Goods && e.item_id.param_id() == id).map_or(0, |e| e.quantity);
                    log(&format!(
                        "ITEMS TEST: goods row {id}: type {} icon {} ref {} sort {} max {} held {qty}",
                        g.goods_type(),
                        g.icon_id(),
                        g.ref_id_default(),
                        g.sort_id(),
                        g.max_num()
                    ));
                }
            }
            return;
        }
        // "use <goods id>": that item used through a quick slot (Seamless Co-op's item).
        if let Some(id) = text.trim().strip_prefix("use ").and_then(|v| v.trim().parse::<u32>().ok()) {
            use_goods(id);
            log(&format!("ITEMS TEST: use goods {id} asked"));
            return;
        }
        if text.trim() == "goodsrows" {
            use eldenring::cs::{EquipParamGoods, SoloParamRepository};
            if let Ok(repo) = unsafe { SoloParamRepository::instance() } {
                let mut ids: Vec<u32> = repo.rows::<EquipParamGoods>().map(|(id, _)| id).collect();
                ids.sort_unstable();
                log(&format!("ITEMS TEST: {} goods rows; highest: {:?}", ids.len(), &ids[ids.len().saturating_sub(60)..]));
                let have: Vec<u32> = items
                    .inventory
                    .items_data
                    .items()
                    .filter(|e| e.item_id.category() == eldenring::cs::ItemCategory::Goods)
                    .map(|e| e.item_id.param_id())
                    .collect();
                for id in have.iter().copied().filter(|id| *id < 1000 || *id >= 2_000_000 || (2900..3000).contains(id) || (8150..8160).contains(id)) {
                    if let Some(g) = repo.get::<EquipParamGoods>(id) {
                        log(&format!("ITEMS TEST: inventory goods {id}: type {} icon {} sort {} ref {}", g.goods_type(), g.icon_id(), g.sort_id(), g.ref_id_default()));
                    }
                }
            }
            return;
        }
        if text.trim() == "unwhistle" {
            for (i, s) in items.quick_slots.iter_mut().enumerate() {
                if is_whistle(s.gaitem_handle) {
                    // An empty slot: handle 0 (a plain u32 inside), index -1.
                    s.gaitem_handle = unsafe { std::mem::transmute::<u32, eldenring::cs::GaitemHandle>(0) };
                    s.index = -1;
                    log(&format!("WARTHOG TEST: whistle taken out of quick slot {i}"));
                }
            }
            return;
        }
    }
    static SLOTS_LOGGED: AtomicBool = AtomicBool::new(false);
    if !SLOTS_LOGGED.swap(true, Ordering::Relaxed) {
        log_quick_slots(items);
    }
    if let Some(i) = items.quick_slots.iter().position(|s| is_whistle(s.gaitem_handle)) {
        st.whistle_logged = false;
        fix_quick_item(player, i, WHISTLE_GOODS_ID);
        return;
    }
    let Ok(id) = ItemId::new(ItemCategory::Goods, WHISTLE_GOODS_ID) else { return };
    let data = &items.inventory.items_data;
    let (Some(index), Some(entry)) = (data.find_item_idx(id), data.get_entry(id)) else {
        if !st.whistle_logged {
            st.whistle_logged = true;
            log("WARTHOG: no Spectral Steed Whistle in the inventory yet (Melina gives it)");
        }
        return;
    };
    let handle = entry.gaitem_handle;
    // The slot numbering must match what the game stored for the goods already there.
    let mut checked = 0;
    for (i, s) in items.quick_slots.iter().enumerate() {
        let h = s.gaitem_handle;
        if h.category_raw() != 3 || s.index < 0 {
            continue;
        }
        let Ok(gid) = ItemId::new(ItemCategory::Goods, h.selector()) else { continue };
        let ours = data.find_item_idx(gid);
        if ours != Some(s.index as u32) {
            if !st.whistle_logged {
                st.whistle_logged = true;
                log(&format!(
                    "WARTHOG: can't place the whistle: quick slot {i} (goods {}) is stored as inventory slot {}, the item table says {ours:?}",
                    h.selector(),
                    s.index
                ));
            }
            return;
        }
        checked += 1;
    }
    let empty = |s: &EquipDataItem| s.index < 0 || s.gaitem_handle.selector() == 0;
    let slot = items
        .quick_slots
        .iter()
        .position(empty)
        .or_else(|| items.quick_slots.iter().position(|s| crate::input::is_flask_slot(s.gaitem_handle)))
        .unwrap_or(items.quick_slots.len() - 1);
    let old = &items.quick_slots[slot];
    log(&format!(
        "WARTHOG: Spectral Steed Whistle put in quick slot {slot} (inventory slot {index}; it held {:?} / {}; numbering checked on {checked} goods)",
        old.gaitem_handle, old.index
    ));
    items.quick_slots[slot] = EquipDataItem { gaitem_handle: handle, index: index as i32 };
    set_quick_item_raw(player, slot, goods_item_raw(WHISTLE_GOODS_ID));
    st.whistle_logged = false;
}

/// Logs every quick slot and the item table's slot for its goods (checks the numbering in game).
fn log_quick_slots(items: &eldenring::cs::EquipItemData) {
    let data = &items.inventory.items_data;
    for (i, s) in items.quick_slots.iter().enumerate() {
        let h = s.gaitem_handle;
        let table = (h.category_raw() == 3)
            .then(|| ItemId::new(ItemCategory::Goods, h.selector()).ok())
            .flatten()
            .map(|id| data.find_item_idx(id));
        log(&format!("QUICK: slot {i}: {h:?} index {} (item table: {table:?})", s.index));
    }
    if let Ok(p) = unsafe { PlayerIns::local_player() } {
        let recs: Vec<String> = (0..items.quick_slots.len()).map(|i| quick_item_raw(p, i).map_or("?".into(), |r| format!("{r:08X}"))).collect();
        log(&format!("QUICK: the game's item records: {}", recs.join(" ")));
    }
    log(&format!("QUICK: selected {}, key items capacity {}", items.selected_quick_slot, data.key_items_capacity));
}

/// Torrent's character, remembered by handle once found.
static TORRENT: Mutex<Option<FieldInsHandle>> = Mutex::new(None);

/// Torrent's character, the vehicle itself (combat.rs doesn't run it over).
pub fn torrent_handle() -> Option<FieldInsHandle> {
    TORRENT.try_lock().ok().and_then(|t| *t)
}

/// Torrent's character: the remembered one, the one Chief last got on, or a search of every
/// character set for character 8000 or whoever stands at the ride's mount position.
fn torrent_mut(player: &PlayerIns, near: Option<V3>) -> Option<&'static mut ChrIns> {
    let me = player.chr_ins.field_ins_handle;
    let wcm = unsafe { WorldChrMan::instance() }.ok()?;
    let at = |chr: &ChrIns, p: V3| {
        let q = &chr.modules.physics.position;
        let d = sub([q.0, q.1, q.2], p);
        dot(d, d)
    };
    if let Some(h) = TORRENT.lock().ok().and_then(|t| *t) {
        if let Some(chr) = unsafe { WorldChrMan::instance_mut() }.ok().and_then(|w| w.chr_ins_by_handle_mut(&h)) {
            if near.map_or(true, |p| at(chr, p) < 9.0) {
                return Some(chr);
            }
        }
    }
    let found = (|| {
        if let Some(p) = player.chr_ins.modules.ride.last_mounted {
            let chr = unsafe { &mut *p.as_ptr() };
            if chr.field_ins_handle != me {
                return Some((chr, "the ride"));
            }
        }
        let mut sets: Vec<&ChrSet<ChrIns>> = vec![&wcm.summon_buddy_chr_set];
        sets.extend(wcm.chr_sets.iter().flatten().map(|s| &**s));
        let mut best: Option<(&'static mut ChrIns, f32)> = None;
        for set in sets {
            for chr in set.characters() {
                if chr.field_ins_handle == me {
                    continue;
                }
                if chr.npc_id == crate::combat::TORRENT_NPC_ID {
                    return Some((chr, "character 8000"));
                }
                if let Some(p) = near {
                    let d = at(chr, p);
                    if d < 1.0 && best.as_ref().map_or(true, |(_, b)| d < *b) {
                        best = Some((chr, d));
                    }
                }
            }
        }
        best.map(|(c, _)| (c, "the mount position"))
    })();
    let (chr, how) = found?;
    if let Ok(mut t) = TORRENT.lock() {
        if *t != Some(chr.field_ins_handle) {
            log(&format!("WARTHOG: found Torrent by {how} (npc {}, type {:?})", chr.npc_id, chr.chr_type));
            *t = Some(chr.field_ins_handle);
        }
    }
    Some(chr)
}

/// Torrent out of sight: not drawn, and fully transparent in case something draws it anyway.
fn hide(chr: &mut ChrIns) {
    chr.chr_flags1c5.set_enable_render(false);
    chr.opacity_keyframes_multiplier = 0.0;
    chr.opacity_keyframes_multiplier_previous = 0.0;
}

/// Game thread, just before drawing: keep Torrent hidden while the Warthog is out (the game may
/// turn it back on during the frame).
pub fn hide_torrent() {
    if !active() {
        return;
    }
    if let Ok(player) = unsafe { PlayerIns::local_player() } {
        let near = SNAP.try_lock().ok().and_then(|s| s.map(|s| s.pos));
        if let Some(chr) = torrent_mut(player, near) {
            hide(chr);
        }
    }
}

fn stop_sounds(st: &mut State) {
    for id in st.engine.drain(..) {
        crate::sound::stop(id);
    }
    if let Some(id) = st.horn.take() {
        crate::sound::stop(id);
    }
    st.horn_down = false;
}

/// The chase camera: behind the Warthog along the view, a little above, pulled in where
/// scenery is in the way. Game thread (camera task). None when not driving.
pub fn chase_camera(view_fwd: V3) -> Option<V3> {
    let s = snapshot()?;
    if let Ok(mut v) = VIEW_FWD.try_lock() {
        *v = Some(view_fwd);
    }
    let (distance, height) = settings().camera[s.kind.index()];
    let target = add(s.pos, [0.0, height * 0.6, 0.0]);
    let back = add(scale(view_fwd, -distance), [0.0, height * 0.4, 0.0]);
    let len = dot(back, back).sqrt().max(1e-3);
    let eye = match crate::combat::cast(target, back) {
        Some(hit) => {
            let d = dot(sub(hit, target), sub(hit, target)).sqrt();
            add(target, scale(back, ((d - 0.4) / len).max(0.15)))
        }
        None => add(target, back),
    };
    Some(eye)
}
