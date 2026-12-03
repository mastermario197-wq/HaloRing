//! Halo-styled boss health bars. Elden Ring's own HUD is off while Chief's draws (eldenhud.rs), so
//! its boss bar is gone too; this reads the bosses the game would show (CSFeManImp
//! frontend_values.boss_list_tag_data: who, and the name on its bar) and their live health from the
//! character, and hud2.rs draws them in Halo 2's HUD font and blues.
//!
//! Game thread: `tick`. Render thread: `bars`.

use std::sync::Mutex;
use std::time::Instant;

use eldenring::cs::{CSFeManImp, FieldInsHandle, WorldChrMan};
use fromsoftware_shared::FromStatic;

/// The bar's lighter "damage taken" stretch waits this long after a hit, then drains at this rate
/// (bar widths per second), as Halo's shield bar does.
const DRAIN_DELAY: f32 = 0.6;
const DRAIN_RATE: f32 = 0.6;
/// A dead boss's bar stays this long, then fades.
const LINGER_SECS: f32 = 2.5;

/// One bar for the HUD.
#[derive(Clone, Debug)]
pub struct Bar {
    pub name: String,
    /// Health 0..1, and the end of the lighter damage stretch (>= health).
    pub frac: f32,
    pub shown: f32,
    /// 0..1 (fades out after the boss dies).
    pub alpha: f32,
}

struct Tracked {
    key: u64,
    name: String,
    frac: f32,
    shown: f32,
    hit_at: Option<Instant>,
    dead_at: Option<Instant>,
    seen: Instant,
}

static STATE: Mutex<(Vec<Tracked>, Option<Instant>)> = Mutex::new((Vec::new(), None));

/// The boss slots up now (their characters' handles), for `forward`.
static SHOWN: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());

/// The mod's damage on a character also comes off a boss bar that is a pool of its own: some bosses'
/// bars are a separate character the game takes every real hit off as well (the Fire Giant's two
/// phases share a 43,263 HP bar while the giant you shoot has 22,898; the Godskin Duo's shared bar).
/// The mod writes HP directly, so those bars barely moved (only the small engine pings reached
/// them): user, 2026-11-08: "Fire Giants first phase the health bar doesnt show it going down",
/// "Godskin Duo ... goes down but VERY slowly". A pool is a shown slot's character other than the
/// one hit, in the same map block, when the one hit is boss-sized (3000+ HP; not a summoned add)
/// and has no bar of its own (two bosses with a bar each never share damage). Rykard's two phases
/// are two characters, each phase's bar on the other one (the serpent's 30,439 HP bar while you hit
/// the 59,174 HP body, then Rykard's bar on that body while you hit the other): the old rule (the
/// pool has more max HP) left his second bar empty (user, 2026-11-11: "Rykards 2nd health bar
/// stays empty and doesnt accurately show his health draining").
pub fn forward(target: FieldInsHandle, target_max_hp: i32, amount: i32) {
    if amount <= 0 || target_max_hp < 3000 {
        return;
    }
    let pools = pools_for(target);
    if pools.is_empty() {
        return;
    }
    let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return };
    static LOGGED: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
    let mut finish = Vec::new();
    for h in pools {
        let Some(chr) = wcm.chr_ins_by_handle_mut(&h) else { continue };
        let d = &mut chr.modules.data;
        if d.hp <= 0 {
            continue;
        }
        // Never the last of it: the game's own hit takes a pool's bar to its end, so the game's
        // scripts see it (a held first phase). That engine hit is sent from here when the hits
        // reaching the pool come only through another body (Rykard's serpent, shot in his phase 2).
        d.hp = (d.hp - amount).max(1);
        if d.hp == 1 {
            let p = &chr.modules.physics;
            let h_cap = p.hit_height.max(p.chr_hit_height);
            let h_cap = if h_cap.is_finite() && h_cap >= 0.2 { h_cap.min(12.0) } else { 1.8 };
            let r = p.hit_radius.max(p.chr_hit_radius);
            let r = if r.is_finite() && r >= 0.05 { r.min(15.0) } else { 0.5 };
            finish.push((h, [p.position.0, p.position.1 + h_cap * 0.55, p.position.2], r));
        }
        if let Ok(mut l) = LOGGED.lock() {
            if !l.contains(&h) {
                l.push(h);
                crate::log(&format!(
                    "BOSS: the bar is a pool of its own ({h}, {} max HP): the mod's hits on {target} come off it too",
                    chr.modules.data.max_hp
                ));
            }
        }
    }
    for (h, at, r) in finish {
        crate::aggro::finish(h, at, r);
    }
}

/// The shown bars a boss-sized character's hits also go to: shown slots' characters other than it,
/// in its map block, when it has no bar of its own.
fn pools_for(target: FieldInsHandle) -> Vec<FieldInsHandle> {
    match SHOWN.try_lock() {
        Ok(s) if s.contains(&target) => Vec::new(),
        Ok(s) => s.iter().copied().filter(|h| *h != target && h.block_id == target.block_id).collect(),
        Err(_) => Vec::new(),
    }
}

/// A later phase waiting for its turn: a boss-sized character with no bar of its own, under shown
/// bars (same block) whose characters all have less max HP than it. Rykard's 59,174 HP body sits
/// inside the serpent (30,439 HP bar) all through his first phase: the mod's hits on it took it to
/// 18% before its own bar came up (user, 2026-11-11: "2nd phase starts with a 'low' health bar
/// instead of full"). Such a body is spared; its hits go to the shown bar. The Fire Giant's and the
/// Godskin Duo's pools have more max HP than the body shot, so those bodies still take their hits.
pub fn waiting_phase(target: FieldInsHandle, target_max_hp: i32) -> bool {
    if target_max_hp < 3000 {
        return false;
    }
    let pools = pools_for(target);
    if pools.is_empty() {
        return false;
    }
    let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return false };
    let spared = pools.iter().all(|h| {
        wcm.chr_ins_by_handle_mut(h).is_some_and(|c| c.modules.data.hp > 0 && c.modules.data.max_hp < target_max_hp)
    });
    if spared {
        static LOGGED: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
        if let Ok(mut l) = LOGGED.lock() {
            if !l.contains(&target) {
                l.push(target);
                crate::log(&format!(
                    "BOSS: {target} ({target_max_hp} max HP) waits for its own bar: the mod's hits on it go to the shown bar only"
                ));
            }
        }
    }
    spared
}

/// A boss fight is on around this character: its own bar is up, or a bar in its map block (a pool or
/// a second boss). Game thread.
pub fn in_fight(target: FieldInsHandle) -> bool {
    SHOWN.try_lock().is_ok_and(|s| s.iter().any(|h| *h == target || h.block_id == target.block_id))
}

pub fn tick() {
    let Ok(mut st) = STATE.try_lock() else { return };
    let now = Instant::now();
    let dt = st.1.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.2);
    st.1 = Some(now);
    let list = &mut st.0;

    let mut live: Vec<(u64, String, f32)> = Vec::new();
    let mut shown: Vec<FieldInsHandle> = Vec::new();
    if let (Ok(fe), Ok(wcm)) = (unsafe { CSFeManImp::instance() }, unsafe { WorldChrMan::instance() }) {
        log_slots(&fe.frontend_values.boss_list_tag_data);
        for tag in fe.frontend_values.boss_list_tag_data.iter() {
            let handle = tag.field_ins_handle;
            if handle.is_empty() {
                continue;
            }
            let name = tag.chr_name.to_string().trim().to_string();
            // The boss by handle across all of the world's character sets: a far-off boss
            // (Rennala's second phase, out in the moon arena) isn't in the by-distance list, so its
            // bar never showed (user, 2026-10-24).
            let chr = wcm
                .chr_ins_by_handle(&handle)
                .or_else(|| wcm.chr_inses_by_distance.iter().map(|e| unsafe { e.chr_ins.as_ref() }).find(|c| c.field_ins_handle == handle));
            match chr {
                Some(chr) => {
                    let d = &chr.modules.data;
                    if d.max_hp <= 0 {
                        continue;
                    }
                    // A slot may keep its last boss after the fight ends; only shown ones count. With
                    // the game's HUD held at Off (eldenhud.rs) the game might not mark it shown, so
                    // then a slot the game is still updating (its health matches the boss's) counts.
                    let updating = tag.hp as i64 == d.hp.max(0) as i64;
                    if !tag.is_visible && !(crate::eldenhud::forced() && updating) {
                        continue;
                    }
                    let key = chr as *const _ as u64;
                    shown.push(handle);
                    // The bar's own full length: a phase that starts part way down its character's HP
                    // has a smaller one (hp_max_uncapped less hp_max_uncapped_difference).
                    let bar_max = tag.hp_max_uncapped as i64 - tag.hp_max_uncapped_difference as i64;
                    let full = if bar_max > 0 && bar_max <= d.max_hp as i64 { bar_max as f32 } else { d.max_hp as f32 };
                    live.push((key, name, (d.hp.max(0) as f32 / full).clamp(0.0, 1.0)));
                }
                None => {
                    // Not found at all: the slot's own numbers.
                    let max = tag.hp_max_uncapped as i64 - tag.hp_max_uncapped_difference as i64;
                    if max <= 0 || !(tag.is_visible || crate::eldenhud::forced()) {
                        continue;
                    }
                    let key = 0x8000_0000_0000_0000 | u64::from_le_bytes(unsafe { std::mem::transmute_copy::<FieldInsHandle, [u8; 8]>(&handle) });
                    live.push((key, name, (tag.hp as f32 / max as f32).clamp(0.0, 1.0)));
                }
            }
        }
    }

    if let Ok(mut s) = SHOWN.try_lock() {
        *s = shown;
    }
    for (key, name, frac) in live {
        match list.iter_mut().find(|t| t.key == key) {
            Some(t) => {
                if frac < t.frac - 1e-4 {
                    t.hit_at = Some(now);
                }
                t.frac = frac;
                if !name.is_empty() {
                    t.name = name;
                }
                t.seen = now;
                if frac <= 0.0 {
                    t.dead_at.get_or_insert(now);
                }
            }
            // Not a new bar for a boss that's already dead (its slot can outlast the fade).
            None if frac > 0.0 => list.push(Tracked { key, name, frac, shown: frac, hit_at: None, dead_at: None, seen: now }),
            None => {}
        }
    }
    for t in list.iter_mut() {
        if t.shown < t.frac {
            t.shown = t.frac;
        } else if t.hit_at.map_or(true, |h| now.duration_since(h).as_secs_f32() > DRAIN_DELAY) {
            t.shown = (t.shown - DRAIN_RATE * dt).max(t.frac);
        }
        // Gone from the boss list (fight over, or reloaded): treat as finished.
        if now.duration_since(t.seen).as_secs_f32() > 0.5 {
            t.dead_at.get_or_insert(now);
        }
    }
    list.retain(|t| t.dead_at.map_or(true, |d| now.duration_since(d).as_secs_f32() < LINGER_SECS + 0.5));
}

/// Logs the game's three boss slots whenever who is in them or whether they're shown changes.
fn log_slots(tags: &[eldenring::cs::TagHudData; 3]) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let now: Vec<String> = tags
        .iter()
        .map(|t| {
            format!(
                "[{} {} hp {} of {} - {} \"{}\"]",
                if t.is_visible { "shown" } else { "hidden" },
                t.field_ins_handle,
                t.hp,
                t.hp_max_uncapped,
                t.hp_max_uncapped_difference,
                t.chr_name
            )
        })
        .collect();
    let now = now.join(" ");
    let Ok(mut last) = LAST.lock() else { return };
    // hp changes every hit: compare without it.
    let key: String = tags.iter().map(|t| format!("{} {} {};", t.is_visible, t.field_ins_handle, t.chr_name)).collect();
    if *last != key {
        crate::log(&format!("BOSS: slots {now}"));
        *last = key;
    }
}

/// The bosses alive with a health bar up (music.rs: their names).
pub fn live_bosses() -> Vec<String> {
    let Ok(st) = STATE.try_lock() else { return Vec::new() };
    st.0.iter().filter(|t| t.dead_at.is_none() && t.frac > 0.0).map(|t| t.name.clone()).collect()
}

/// The bars to draw now. None while Elden Ring's own HUD is on (hide_elden_hud=0): its boss bar
/// sits in the same place.
pub fn bars() -> Vec<Bar> {
    if !crate::eldenhud::forced() {
        return Vec::new();
    }
    let Ok(st) = STATE.try_lock() else { return Vec::new() };
    let now = Instant::now();
    st.0
        .iter()
        .map(|t| {
            let alpha = t.dead_at.map_or(1.0, |d| (1.0 - (now.duration_since(d).as_secs_f32() - LINGER_SECS) / 0.5).clamp(0.0, 1.0));
            Bar { name: if t.name.is_empty() { "Boss".into() } else { t.name.clone() }, frac: t.frac, shown: t.shown, alpha }
        })
        .filter(|b| b.alpha > 0.0)
        .take(3)
        .collect()
}
