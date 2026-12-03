//! The flashlight on RB (T): a plain toggle, no battery: it stays on until pressed again (user,
//! 2026-11-08: "i dont want the battery function"). The light is Halo CE's: a cone from the eye
//! drawn by the viewmodel renderer over the game's depth (viewmodel.rs draw_flashlight). Without
//! the game's depth (depth=0) it falls back to Elden Ring's own Lantern light (a SpEffect).

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use eldenring::cs::{ChrInsExt, PlayerIns};
use fromsoftware_shared::FromStatic;

use crate::log;

/// Where the light SpEffect ID comes from (one number). Empty or missing = flashlight not set up.
fn light_path() -> String {
    crate::paths::data("flashlight_speffect.txt")
}

static ON: AtomicBool = AtomicBool::new(false);
/// When it was last turned on (ms since start): the cone gets a moment to draw before the Lantern
/// stands in (it lit for a frame on every press).
static ON_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// When the renderer last drew the cone (ms since start; 0 never): the Lantern stays off then.
static CONE_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_ms() -> u64 {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// Render thread: the cone was drawn this frame.
pub fn cone_drawn() {
    CONE_AT.store(now_ms(), Ordering::Relaxed);
}

/// The beam can be drawn (it was drawn lately, or the game's depth is there and only a menu or
/// cutscene hides it now: no Lantern popping up in menus).
fn cone_live() -> bool {
    if crate::depth::live() {
        return true;
    }
    let at = CONE_AT.load(Ordering::Relaxed);
    at != 0 && now_ms().saturating_sub(at) < 1000
}
/// SpEffect currently applied by us (0 = none).
static APPLIED: AtomicI32 = AtomicI32::new(0);

/// The light: flashlight_speffect.txt when set, else Elden Ring's own Lantern's effect (its
/// EquipParamGoods row names it). The file was never filled in, so RB did nothing (user,
/// 2026-11-08: "can i also get the flashlight working?").
fn light_speffect() -> Option<i32> {
    if let Some(v) = std::fs::read_to_string(light_path()).ok().and_then(|t| t.trim().parse().ok()).filter(|v: &i32| *v > 0) {
        return Some(v);
    }
    lantern_speffect()
}

/// The Lantern (goods 2070): its default reference, when that is a special effect.
fn lantern_speffect() -> Option<i32> {
    static L: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
    *L.get_or_init(|| {
        let repo = unsafe { eldenring::cs::SoloParamRepository::instance() }.ok()?;
        let Some(g) = repo.get::<eldenring::cs::EquipParamGoods>(LANTERN_GOODS) else {
            log("FLASHLIGHT: no Lantern in the game's params; no light");
            return None;
        };
        let g: &eldenring::param::EQUIP_PARAM_GOODS_ST = g;
        log(&format!(
            "FLASHLIGHT: Lantern (goods {LANTERN_GOODS}): ref category {}, ref {}, behaviour {}",
            g.ref_category(),
            g.ref_id_default(),
            g.behavior_id()
        ));
        let id = g.ref_id_default();
        // ref category 2: a special effect (0 attack, 1 bullet).
        (g.ref_category() == 2 && id > 0).then_some(id)
    })
}

/// Elden Ring's Lantern (EquipParamGoods).
const LANTERN_GOODS: u32 = 2070;

/// Input thread: RB pressed.
pub fn toggle() {
    let on = !ON.load(Ordering::Relaxed);
    ON_AT.store(now_ms(), Ordering::Relaxed);
    ON.store(on, Ordering::Relaxed);
    log(&format!("FLASHLIGHT: {}", if on { "on" } else { "off" }));
}

pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Game thread, every frame: keep the light effect in step with the toggle.
pub fn tick() {
    // The Lantern only while the cone can't be drawn.
    let settling = now_ms().saturating_sub(ON_AT.load(Ordering::Relaxed)) < 750;
    let want = if is_on() && !cone_live() && !settling { light_speffect().unwrap_or(0) } else { 0 };
    let have = APPLIED.load(Ordering::Relaxed);
    if want == have {
        // Re-apply now and then: the game can clear effects (death, warps).
        return;
    }
    let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else { return };
    if have != 0 {
        player.chr_ins.remove_speffect(have);
    }
    if want != 0 {
        player.chr_ins.apply_speffect(want, true);
        log(&format!("FLASHLIGHT: light effect {want} applied"));
    } else if is_on() && !cone_live() && !settling {
        log("FLASHLIGHT: no light effect configured yet (flashlight_speffect.txt)");
    }
    APPLIED.store(want, Ordering::Relaxed);
}
