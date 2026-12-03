//! Halo 4 buttons in place of Elden Ring's levers (user, 2026-11-21: "i want levers as well but if
//! possible i wanting levers to be replaced with the halo 4 buttons with the button press animation";
//! the UNSC keypad panel, on a wall: "make sure the keypads arent floating and that their actually on
//! a wall, if they cannot go on a wall make it the other kind of button that does float").
//!
//! - Which assets are levers: Elden Ring's object acts (ObjActParam rows, numbered after the asset
//!   model: 27080 = AEG027_080) name their action button; those whose button reads "Pull lever" /
//!   "Push lever" (ActionButtonText 3000 / 3010) are levers. Setup's title step empties the lever-sized
//!   ones' models (converter TitleScreen.HideLevers: their animation, collision and object act stay, so
//!   the game still pulls them) and lists them in the data folder's levers.txt, read here. Bigger
//!   models with a lever built into them (a lift, Stormveil's gate works) keep their look.
//! - Each lever gets the UNSC keypad (pack world:h4_button, Dawn's hum_single_button_1) flush on the
//!   nearest wall at hand height: a fan of rays from the lever at that height finds the wall, two more
//!   hits beside the nearest give its plane (it must stand upright). With no wall within reach, the
//!   Forerunner button (world:h4_fore_button, Cryptum's door button, which stands free) at the lever,
//!   facing its front (the model's -Z, where the game has the player pull it).
//! - Y at a lever goes to the game as before (the lever pulls) while Chief's Halo 4 panel press plays
//!   from his eyes, his hand on the button (terminal.rs start_press, the new-grace press).
//!
//! Game thread: `tick`, `on_interact`. HUD: `prompt`. Renderer: `draws`.
//! Test hook (settings file "levertest", read and deleted): "models" logs the levers in the game's
//! params, "scan" the levers in the loaded maps and where their buttons went, "near" every asset within
//! 4 m, "tp x y z" puts Chief at a map-local spot of his block, "press" starts the press at the nearest
//! button.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use eldenring::cs::{BlockId, CSWorldGeomIns, CSWorldGeomMan, PlayerIns};
use fromsoftware_shared::FromStatic;

use crate::combat::V3;
use crate::log;

/// ActionButtonText of the lever actions.
const LEVER_TEXTS: [i32; 2] = [3000, 3010];
/// The waygates' action button (ActionButtonParam row: common event 90005605 checks it, then plays the
/// player's waygate animation 60490 and warps 3 s later; Radahn's festival portal included): Chief's
/// open-hand panel press plays there too (user, 2026-11-22: "lets also give portals the panel animation
/// as well (portals being like the one to get to radahns arena)").
const WAYGATE_BUTTONS: [u32; 1] = [9140];
/// The player's waygate animation (common event 90005605 plays it once "Travel to another location?" is
/// answered YES; the warp follows 3 s later): the press starts with it, so NO plays nothing.
const WAYGATE_ANIM: i32 = 60490;
/// The waygate animation was playing last frame.
static IN_WAYGATE_ANIM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Look for newly loaded levers this often (s).
const SCAN_SECS: f32 = 2.0;
/// Buttons drawn within this distance (m).
const NEAR: f32 = 60.0;
/// A lever's button is placed once Chief is this close (its surroundings' collision is loaded).
const PLACE_DIST: f32 = 35.0;
/// The keypad's height (its centre) and the height the rays look for a wall at, above the lever's base
/// (m; the rays run above the levers' own handles, about 1.2 m).
const KEYPAD_UP_M: f32 = 1.15;
const RAY_UP_M: f32 = 1.3;
/// How far from the lever a wall may be (m), and hits closer than this are the lever itself.
const WALL_REACH_M: f32 = 1.4;
const WALL_MIN_M: f32 = 0.3;
const RAYS: usize = 24;
/// The keypad's front is this far out from the wall (model -Y, 0.044 wu at Halo 4's size) and the
/// Forerunner button's face this high and this far out (0.42 wu up, 0.036 wu out), in m at Chief's
/// size factor 1.
const KEYPAD_FACE_M: f32 = 0.044 * crate::viewmodel::METRES_PER_WU;
const FORE_FACE_UP_M: f32 = 0.42 * crate::viewmodel::METRES_PER_WU;
const FORE_FACE_OUT_M: f32 = 0.036 * crate::viewmodel::METRES_PER_WU;
/// Y at a lever this close to its button starts the press (m).
const REACH: f32 = 4.0;
/// Presses closer together than this are one (the game's lever takes a few seconds).
const COOLDOWN_SECS: f32 = 4.0;

/// A button to draw (renderer): the keypad on a wall or the free-standing Forerunner button, at `pos`,
/// its front facing `dir`.
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    pub keypad: bool,
    pub pos: V3,
    pub dir: V3,
}

/// Where a lever's button went, in the lever's block (map-local), so it holds as the physics origin
/// moves.
#[derive(Clone, Copy, Debug)]
struct Placed {
    keypad: bool,
    pos: V3,
    dir: V3,
}

#[derive(Clone, Debug)]
struct Lever {
    block: BlockId,
    name: String,
    local: V3,
    yaw: f32,
}

#[derive(Default)]
struct State {
    models: Option<Vec<String>>,
    levers: Vec<Lever>,
    placed: HashMap<(i32, String), Option<Placed>>,
    last_scan: Option<Instant>,
    last_press: Option<Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DRAWS: Mutex<Vec<(Draw, V3, f32)>> = Mutex::new(Vec::new());

/// The lever models Setup hid (levers.txt), read once.
fn load_models() -> Vec<String> {
    let path = crate::paths::data("levers.txt");
    match std::fs::read_to_string(&path) {
        Ok(t) => {
            let m: Vec<String> = t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
            log(&format!("LEVER: {} lever models get Halo 4 buttons (levers.txt)", m.len()));
            m
        }
        Err(_) => {
            log(&format!("LEVER: no {path} (Setup's title step makes it): Elden Ring's levers stay"));
            Vec::new()
        }
    }
}

fn scan(models: &[String]) -> Vec<Lever> {
    let mut out = Vec::new();
    let Ok(man) = (unsafe { CSWorldGeomMan::instance() }) else { return out };
    for pair in man.blocks.iter() {
        let (block, data) = (&pair.first, &pair.second);
        for geom in data.geom_ins_vector.iter() {
            let g: &CSWorldGeomIns = geom;
            let Some((name, f)) = crate::ladder::msb_transform(g) else { continue };
            let part = name.split_once('-').map_or(name.as_str(), |(_, p)| p);
            if models.iter().any(|m| part.starts_with(m.as_str())) {
                // The part's rotation in memory is in radians (35 degrees in the map file read 0.61).
                out.push(Lever { block: *block, name, local: [f[0], f[1], f[2]], yaw: f[4] });
            }
        }
    }
    out
}

fn dist(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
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
fn norm(v: V3) -> Option<V3> {
    let l = dot(v, v).sqrt();
    (l > 1e-5).then(|| scale(v, 1.0 / l))
}

/// The ray's hit distance along unit `u` from `from`, if within `len`.
fn hit_dist(from: V3, u: V3, len: f32) -> Option<f32> {
    let h = crate::combat::cast(from, scale(u, len))?;
    Some(dist(h, from))
}

/// Where a lever's button goes (physics space at this moment; the caller turns it into map-local).
/// `base`: the lever's base; `axis`: its own facing (horizontal).
fn place(base: V3, axis: V3) -> Placed {
    let h = add(base, [0.0, RAY_UP_M, 0.0]);
    // The nearest wall around the lever, at hand height.
    let mut best: Option<(f32, V3)> = None;
    for i in 0..RAYS {
        let a = i as f32 * std::f32::consts::TAU / RAYS as f32;
        let u = [a.cos(), 0.0, a.sin()];
        if let Some(d) = hit_dist(h, u, WALL_REACH_M).filter(|d| *d >= WALL_MIN_M) {
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, u));
            }
        }
    }
    let wall = best.and_then(|(d0, u)| {
        // Its plane, from two more hits beside and above: it must stand upright.
        let side = [-u[2], 0.0, u[0]];
        let p0 = add(h, scale(u, d0));
        let d1 = hit_dist(add(h, scale(side, 0.15)), u, WALL_REACH_M + 0.3)?;
        let d2 = hit_dist(add(h, [0.0, 0.2, 0.0]), u, WALL_REACH_M + 0.3)?;
        if (d1 - d0).abs() > 0.2 || (d2 - d0).abs() > 0.2 {
            return None;
        }
        let p1 = add(add(h, scale(side, 0.15)), scale(u, d1));
        let p2 = add(add(h, [0.0, 0.2, 0.0]), scale(u, d2));
        let mut n = norm(cross(sub(p1, p0), sub(p2, p0)))?;
        if dot(n, sub(h, p0)) < 0.0 {
            n = scale(n, -1.0);
        }
        if n[1].abs() > 0.3 {
            return None;
        }
        let n = norm([n[0], 0.0, n[2]])?;
        // The wall's point nearest the lever at the keypad's height, checked by a ray straight at it.
        let at = add(base, [0.0, KEYPAD_UP_M, 0.0]);
        let d = dot(sub(at, p0), n);
        let foot = sub(at, scale(n, d));
        let back = scale(n, -1.0);
        let check = hit_dist(at, back, d + 0.3)?;
        if (check - d).abs() > 0.15 {
            return None;
        }
        Some((add(foot, scale(n, 0.005)), n))
    });
    match wall {
        Some((pos, n)) => Placed { keypad: true, pos, dir: n },
        None => {
            // Free-standing, facing the lever's front: where the game wants the player to pull it from,
            // its model's -Z (Raya Lucaria's AEG257_002_0500, yaw -55 degrees: its "Pull lever" came up
            // only from that side, 2026-11-22).
            Placed { keypad: false, pos: base, dir: scale(axis, -1.0) }
        }
    }
}

/// Every frame (game thread): finds the levers, places their buttons, the test hook.
pub fn tick() {
    let Ok(mut guard) = STATE.try_lock() else { return };
    let st = guard.get_or_insert_with(State::default);
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else {
        if let Ok(mut d) = DRAWS.lock() {
            d.clear();
        }
        return;
    };
    let models = st.models.get_or_insert_with(load_models).clone();
    let p = &player.chr_ins.modules.physics.position;
    let me = [p.0, p.1, p.2];
    let now = Instant::now();
    if !models.is_empty() && st.last_scan.is_none_or(|t| now.duration_since(t).as_secs_f32() >= SCAN_SECS) {
        st.last_scan = Some(now);
        let found = scan(&models);
        if found.len() != st.levers.len() {
            log(&format!("LEVER: {} lever(s) in the loaded maps", found.len()));
        }
        st.levers = found;
    }
    let mut draws = Vec::new();
    for l in &st.levers {
        let Some(base) = crate::ladder::block_to_phys_any(player, l.block, l.local) else { continue };
        let d = dist(base, me);
        if d > NEAR {
            continue;
        }
        // Map-local <-> physics offset of this block right now.
        let off = sub(base, l.local);
        let key = (l.block.0, l.name.clone());
        if !st.placed.contains_key(&key) && d <= PLACE_DIST {
            let axis = [l.yaw.sin(), 0.0, l.yaw.cos()];
            let p = place(base, axis);
            log(&format!(
                "LEVER: {} at {d:.1} m gets {} at ({:.2}, {:.2}, {:.2}) facing ({:.2}, {:.2})",
                l.name,
                if p.keypad { "the keypad on its wall" } else { "the Forerunner button (no wall)" },
                p.pos[0],
                p.pos[1],
                p.pos[2],
                p.dir[0],
                p.dir[2]
            ));
            st.placed.insert(key.clone(), Some(Placed { pos: sub(p.pos, off), ..p }));
        }
        if let Some(Some(p)) = st.placed.get(&key) {
            draws.push((Draw { keypad: p.keypad, pos: add(p.pos, off), dir: p.dir }, base, base[1]));
        }
    }
    // Places are kept for the levers still loaded.
    let live: Vec<(i32, String)> = st.levers.iter().map(|l| (l.block.0, l.name.clone())).collect();
    st.placed.retain(|k, _| live.contains(k));
    // The state unlocked first: waygate_tick's cooled() locks it, and with the lock still held here the
    // game thread waited on itself for good when a waygate's animation began (user, 2026-11-24: "game
    // crash" at the Liurnia waygate; the game froze, not responding).
    drop(guard);
    waygate_tick(me);
    test_hook(player, me, &draws);
    if let Ok(mut d) = DRAWS.lock() {
        *d = draws;
    }
}

/// The buttons to draw (renderer).
pub fn draws() -> Vec<Draw> {
    DRAWS.try_lock().map(|d| d.iter().map(|(d, _, _)| *d).collect()).unwrap_or_default()
}

/// The lever action is in reach (its prompt is hidden: the HUD shows the Halo one).
fn lever_in_reach() -> bool {
    crate::ladder::action_in_reach().and_then(crate::ladder::original_text).is_some_and(|t| LEVER_TEXTS.contains(&t))
}

/// The button of the lever in reach: (button, lever base, ground).
fn button_in_reach(me: V3) -> Option<(Draw, V3, f32)> {
    let d = DRAWS.try_lock().ok()?;
    d.iter().copied().filter(|(_, base, _)| dist(*base, me) <= REACH).min_by(|a, b| dist(a.1, me).total_cmp(&dist(b.1, me)))
}

fn waygate_in_reach() -> bool {
    crate::ladder::action_in_reach().is_some_and(|a| WAYGATE_BUTTONS.contains(&a))
}

/// The HUD's prompt at a lever or a waygate.
pub fn prompt() -> Option<&'static str> {
    if waygate_in_reach() {
        return Some("Push Y to enter portal");
    }
    if !lever_in_reach() {
        return None;
    }
    let player = unsafe { PlayerIns::local_player() }.ok()?;
    let p = &player.chr_ins.modules.physics.position;
    Some(if button_in_reach([p.0, p.1, p.2]).is_some() { "Push Y to press button" } else { "Push Y to pull lever" })
}

/// Where Chief's hand presses a button (physics), and the way its front faces.
fn press_point(b: &Draw) -> (V3, V3) {
    let sf = crate::movement::size_factor().clamp(0.5, 1.2);
    if b.keypad {
        (add(b.pos, scale(b.dir, KEYPAD_FACE_M * sf)), b.dir)
    } else {
        (add(add(b.pos, [0.0, FORE_FACE_UP_M * sf, 0.0]), scale(b.dir, FORE_FACE_OUT_M * sf)), b.dir)
    }
}

/// Each frame (tick): the game's waygate animation starting (YES to "Travel to another location?"):
/// Chief's open hand pushes into the waygate while it runs (it warps him 3 s after).
fn waygate_tick(me: V3) {
    let now_in = crate::movement::current_anim_id() == WAYGATE_ANIM;
    if !now_in || IN_WAYGATE_ANIM.swap(now_in, std::sync::atomic::Ordering::Relaxed) {
        IN_WAYGATE_ANIM.store(now_in, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    if !cooled() {
        return;
    }
    // Straight ahead of him, at the panel press's own reach and height.
    let cam = crate::combat::camera_snap();
    let fwd = cam.and_then(|c| norm([c.fwd[0], 0.0, c.fwd[2]])).unwrap_or([0.0, 0.0, 1.0]);
    let k = crate::viewmodel::eye_height().unwrap_or(1.55) / crate::terminal::EYE_WU;
    let press = [me[0] + fwd[0] * 0.33 * k, me[1] + 0.39 * k, me[2] + fwd[2] * 0.33 * k];
    log("LEVER: the game's waygate animation started: Chief pushes into the portal");
    if !crate::terminal::start_press(me, press, scale(fwd, -1.0), me[1], true) {
        log("LEVER: no waygate press (no Halo 4 press in the data, or a sequence under way)");
    }
}

/// Y for the game's interact prompt (input.rs): at a lever with a button, Chief's press plays while
/// the game takes the Y as usual (nothing is held back). (Waygates: waygate_tick.)
pub fn on_interact() {
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    let p = &player.chr_ins.modules.physics.position;
    let me = [p.0, p.1, p.2];
    if !lever_in_reach() {
        return;
    }
    let Some((b, _, ground)) = button_in_reach(me) else { return };
    if !cooled() {
        return;
    }
    let (press, facing) = press_point(&b);
    if !crate::terminal::start_press(me, press, facing, ground, false) {
        log("LEVER: Y at a lever: no press (no Halo 4 press in the data, or a sequence under way)");
    }
}

/// The last press is long enough ago (and this one counts from now).
fn cooled() -> bool {
    let Ok(mut g) = STATE.lock() else { return false };
    let st = g.get_or_insert_with(State::default);
    if st.last_press.is_some_and(|t| t.elapsed().as_secs_f32() < COOLDOWN_SECS) {
        return false;
    }
    st.last_press = Some(Instant::now());
    true
}

fn test_hook(player: &PlayerIns, me: V3, draws: &[(Draw, V3, f32)]) {
    let path = crate::paths::request("levertest");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        ["models"] => log_param_levers(),
        ["scan", ..] => {
            log(&format!("LEVER TEST: {} button(s) within {NEAR:.0} m", draws.len()));
            for (b, base, _) in draws {
                log(&format!(
                    "LEVER TEST:   {} {:.1} m away, lever ({:.2}, {:.2}, {:.2}), button ({:.2}, {:.2}, {:.2}) facing ({:.2}, {:.2})",
                    if b.keypad { "keypad" } else { "Forerunner button" },
                    dist(*base, me),
                    base[0],
                    base[1],
                    base[2],
                    b.pos[0],
                    b.pos[1],
                    b.pos[2],
                    b.dir[0],
                    b.dir[2]
                ));
            }
        }
        ["near", ..] => {
            let Ok(man) = (unsafe { CSWorldGeomMan::instance() }) else { return };
            let mut near = Vec::new();
            for pair in man.blocks.iter() {
                for geom in pair.second.geom_ins_vector.iter() {
                    let g: &CSWorldGeomIns = geom;
                    let Some((name, f)) = crate::ladder::msb_transform(g) else { continue };
                    let Some(phys) = crate::ladder::block_to_phys_any(player, pair.first, [f[0], f[1], f[2]]) else { continue };
                    let d = dist(phys, me);
                    if d < 4.0 {
                        near.push((d, name, phys, f[4]));
                    }
                }
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            let a = crate::ladder::action_in_reach();
            log(&format!("LEVER TEST: Chief at ({:.2}, {:.2}, {:.2}); action in reach {a:?} (text {:?}); assets within 4 m:", me[0], me[1], me[2], a.and_then(crate::ladder::original_text)));
            for (d, n, ph, yaw) in near {
                log(&format!("LEVER TEST:   {n} at {d:.2} m ({:.2}, {:.2}, {:.2}) yaw {yaw:.2} rad", ph[0], ph[1], ph[2]));
            }
        }
        ["tp", x, y, z] => {
            let (Ok(x), Ok(y), Ok(z)) = (x.parse::<f32>(), y.parse::<f32>(), z.parse::<f32>()) else { return };
            match crate::ladder::block_to_phys_any(player, player.current_block_id, [x, y, z]) {
                Some(to) => {
                    log(&format!("LEVER TEST: to map ({x:.1}, {y:.1}, {z:.1}) = physics ({:.1}, {:.1}, {:.1})", to[0], to[1], to[2]));
                    crate::ladder::set_teleport([to[0], to[1] + 1.0, to[2]], [0.0, 0.0, 1.0], false);
                }
                None => log("LEVER TEST: no physics position for that spot"),
            }
        }
        ["press"] => match draws.iter().min_by(|a, b| dist(a.1, me).total_cmp(&dist(b.1, me))) {
            Some((b, _, ground)) => {
                let (press, facing) = press_point(b);
                log(&format!("LEVER TEST: press started: {}", crate::terminal::start_press(me, press, facing, *ground, false)));
            }
            None => log("LEVER TEST: no button near"),
        },
        _ => log(&format!("LEVER TEST: unknown request {text:?}")),
    }
}

/// The game's own levers: object acts whose action button is a lever's (for the converter's list).
fn log_param_levers() {
    use eldenring::cs::{ActionButtonParam, ObjActParam, SoloParamRepository};
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else { return };
    if !crate::param_ready::<ObjActParam>(repo) || !crate::param_ready::<ActionButtonParam>(repo) {
        return;
    }
    let mut rows = Vec::new();
    for (id, r) in repo.rows::<ObjActParam>() {
        let btn = r.action_button_param_id();
        let text = (btn >= 0).then(|| crate::ladder::original_text(btn as u32).or_else(|| repo.get::<ActionButtonParam>(btn as u32).map(|r| r.text_id()))).flatten();
        if text.is_some_and(|t| LEVER_TEXTS.contains(&t)) {
            rows.push((id, btn));
        }
    }
    log(&format!("LEVER TEST: object acts with a lever's button (row, button): {rows:?}"));
}
