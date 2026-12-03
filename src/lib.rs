use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::Write,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use eldenring::cs::{CSCamera, CSTaskGroupIndex, CSTaskImp, PlayerIns, WorldChrMan};
use eldenring::fd4::FD4TaskData;
use eldenring::util::system::wait_for_system_init;
use fromsoftware_shared::{task::SharedTaskImpExt, FromStatic, Program};
use hudhook::{imgui, ImguiRenderLoop};
use sha2::{Digest, Sha256};

mod combat;
mod coop;
mod medals;
mod invaders;
mod net;
mod pvp;
mod flashlight;
mod abilities;
mod fx;
mod mapped;
mod paths;
mod prof;
mod quotes;
mod restmenu;
mod warthog;
mod h2data;
mod hud2;
mod hudce;
mod hudgen3;
mod input;
mod pickups;
mod viewmodel;
mod movement;
mod ladder;
mod eldenhud;
mod depth;
mod sound;
mod vmdata;
mod weapons;
mod testinput;
mod hudh4;
mod focus;
mod shutdown;
mod wwiselog;
mod menumusic;
mod titlevideo;
mod tester;
mod pausemenu;
mod trails;
mod camdebug;
mod look;
mod origin;
mod bossbar;
mod aggro;
mod assassinate;
mod cutscene;
mod music;
mod death;
mod gamesound;
mod thirdperson;
mod sync;
mod lever;
mod terminal;
mod gravlift;
mod kbm;
mod rtti;
mod titlemenu;
mod newgame;
mod loadscreen;

/// Elden Ring 1.17.2 (exe 2.7.2.0, Steam, 2026-10-20). Must match the game version the
/// fromsoftware-rs revision in Cargo.lock has RVAs and struct layouts for.
const EXPECTED_SHA256: &str =
    "F9118FEA2CFD8FA3901E8060BFADB1552CB2471771DED8A5B662C4E298FFB328";
fn stage_path() -> String {
    crate::paths::settings("stage")
}

// ---- Halo 2 vitality ----
// Master Chief's "New Damage Info" (hlmt objects\characters\masterchief\masterchief,
// single_player_shared.map). Elden Ring HP no longer matters: it is kept full, damage goes
// to the shield first, the rest to Chief's hidden body health, and you die when that is gone.
pub(crate) const H2_SHIELD_VITALITY: f32 = 70.0;
pub(crate) const H2_BODY_VITALITY: f32 = 30.0;
/// The shield waits this long after any damage before it recharges.
const H2_SHIELD_STUN_SECS: f32 = 5.0;
/// Empty to full.
const H2_SHIELD_RECHARGE_SECS: f32 = 2.0;
/// Body health waits this long after body damage before it recharges.
const H2_BODY_STUN_SECS: f32 = 10.0;
const H2_BODY_RECHARGE_SECS: f32 = 5.0;
/// How much Elden Ring damage Chief's full shield soaks, as a fraction of max HP. Body health is
/// then 30/70 of that. 0.5 from 2026-10-17; doubled to 1.0 (user, 2026-10-24: "make chief a little
/// bit more tankier..? increase health by 2x"): shield and body each take twice the hits. Override
/// with `shield_fraction=<x>` in C:\Users\Public\halomod_shield.txt.
const DEFAULT_SHIELD_FRACTION_OF_MAX_HP: f32 = 1.0;
fn shield_config_path() -> String {
    crate::paths::settings("shield")
}

fn shield_fraction_setting() -> f32 {
    std::fs::read_to_string(shield_config_path())
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == "shield_fraction").then(|| v.trim().parse::<f32>().ok()).flatten()
            })
        })
        .filter(|v| *v > 0.01 && *v < 20.0)
        .unwrap_or(DEFAULT_SHIELD_FRACTION_OF_MAX_HP)
}

// ---- First-person tuning ----
pub(crate) const EYE_HEIGHT: f32 = 1.55;
/// The mod's own camera's field of view (radians, top to bottom): First Person Souls' (its fov 1.571).
const OWN_CAMERA_FOV: f32 = std::f32::consts::FRAC_PI_2;
/// The mod's own camera: the eyes sit this far above (m) and in front of the neck they turn about.
const NECK_UP: f32 = 0.10;
const NECK_FORWARD: f32 = 0.08;

/// How much higher the eyes are for a view (up, forward) than looking level, as the neck tilts them
/// (0 with First Person Souls, whose camera rides the head bone).
pub(crate) fn neck_tilt_rise(up: [f32; 3], fwd: [f32; 3]) -> f32 {
    if external_fps() {
        return 0.0;
    }
    NECK_UP * (up[1] - 1.0) + NECK_FORWARD * fwd[1]
}

// Stage 7+: hide model. 8+: first-person camera. 9+: HUD.
// 10+: controller. 11: hide triggers. 12: hide Halo buttons. 13: weapon logic.
static HIDE_MODEL: AtomicBool = AtomicBool::new(false);
static FIRST_PERSON: AtomicBool = AtomicBool::new(false);
/// First Person Souls 2.0 (erfps2.dll) is loaded: it owns the camera and the
/// player's body; we only add zoom and read the camera it produced.
static EXTERNAL_FPS: AtomicBool = AtomicBool::new(false);
static CAM_LOG_COUNTER: AtomicU32 = AtomicU32::new(0);
static OWN_CAMERA_LOGGED: AtomicBool = AtomicBool::new(false);

/// True once the game has loaded param `P`: before that the library's accessors panic ("Expected
/// param holder to have exactly one res cap").
pub(crate) fn param_ready<P: eldenring::cs::SoloParam>(repo: &eldenring::cs::SoloParamRepository) -> bool {
    repo.solo_param_holders.get(P::INDEX as usize).is_some_and(|h| h.get_res_cap(0).is_some())
}

pub(crate) fn external_fps() -> bool {
    EXTERNAL_FPS.load(Ordering::Relaxed)
}
static HUD_ENABLED: AtomicBool = AtomicBool::new(false);

// Field of view the game had when we were last not zoomed (f32 bits).
static BASE_FOV: AtomicU32 = AtomicU32::new(0);

// HUD diagnostics
static HUD_STATE: AtomicU32 = AtomicU32::new(99);
static RENDER_SEEN: AtomicBool = AtomicBool::new(false);

fn hud_state(new: u32) {
    if HUD_STATE.swap(new, Ordering::Relaxed) != new {
        log(&format!(
            "HUD state -> {new} (0=drawing, 1=disabled by stage, 2=not in world, 3=lock busy)"
        ));
    }
}

pub(crate) struct Shield {
    /// Shield vitality in Halo points (0..=max).
    pub(crate) value: f32,
    pub(crate) max: f32,
    /// Chief's hidden body health in Halo points (0..=body_max). Zero = dead.
    pub(crate) body: f32,
    pub(crate) body_max: f32,
    /// Elden Ring HP per Halo point (from max HP and the shield fraction).
    pub(crate) er_per_point: f32,
    pub(crate) shield_fraction: f32,
    pub(crate) hp: i32,
    pub(crate) max_hp: i32,
    pub(crate) stamina: i32,
    pub(crate) max_stamina: i32,
    pub(crate) in_world: bool,
    pub(crate) last_hp: i32,
    /// Chief's real max HP (the game's own, last time it wrote one) and the buffered max his
    /// character holds (HP_BUFFER times it; 0 before the first).
    pub(crate) base_max: i32,
    pub(crate) buffered: i32,
    /// Last damage of any kind (stuns the shield).
    pub(crate) last_damage: Option<Instant>,
    /// Last damage that reached the body (stuns body health).
    pub(crate) last_body_damage: Option<Instant>,
    pub(crate) last_frame: Option<Instant>,
}

pub(crate) static SHIELD: Mutex<Shield> = Mutex::new(Shield {
    value: 0.0,
    max: 0.0,
    body: 0.0,
    body_max: 0.0,
    er_per_point: 1.0,
    shield_fraction: DEFAULT_SHIELD_FRACTION_OF_MAX_HP,
    hp: 0,
    max_hp: 0,
    stamina: 0,
    max_stamina: 0,
    in_world: false,
    last_hp: -1,
    base_max: 0,
    buffered: 0,
    last_damage: None,
    last_body_damage: None,
    last_frame: None,
});

fn log_path() -> &'static str {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(paths::log_file)
}

pub(crate) fn log(msg: &str) {
    // Offline tests (cargo test) must not write into the game's log.
    if cfg!(test) {
        return;
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = writeln!(f, "[HaloMod] {msg}");
    }
}

pub(crate) fn stage() -> u32 {
    std::fs::read_to_string(stage_path())
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(16)
}

/// Game thread, once per frame, right after the damage manager.
///
/// Halo 2 vitality: Elden Ring HP is kept full while you live. Each HP drop the game applies is
/// damage, converted to Halo points; it goes to the shield first and the rest to Chief's body
/// health. Body health at zero kills you (HP set to 0, so the game's own death follows).
/// Damage that doesn't come through Elden Ring's HP (Halo 2 hard landings): Halo points, shield
/// first, then body; body at zero kills.
pub(crate) fn halo_damage(points: f32, why: &str) {
    let Ok(mut s) = SHIELD.lock() else { return };
    if s.body <= 0.0 || points <= 0.0 {
        return;
    }
    if TEST_GOD.load(Ordering::Relaxed) {
        log(&format!("HIT: {why}: {points:.1} Halo points ignored (test: god on)"));
        return;
    }
    if abilities::invulnerable() {
        log(&format!("HIT: {why}: {points:.1} Halo points ignored (Armor Lock)"));
        return;
    }
    death::note_damage(why);
    let to_shield = points.min(s.value);
    s.value -= to_shield;
    let rest = points - to_shield;
    s.last_damage = Some(Instant::now());
    if rest > 0.0 {
        s.body = (s.body - rest).max(0.0);
        s.last_body_damage = Some(Instant::now());
    }
    let dead = s.body <= 0.0;
    log(&format!("HIT: {why}: {points:.1} Halo points -> shield {:.1} body {:.1}{}", s.value, s.body, if dead { "  ** dead **" } else { "" }));
    if dead {
        set_no_dead(false);
        if let Ok(player) = unsafe { PlayerIns::local_player_mut() } {
            player.chr_ins.modules.data.hp = 0;
        }
        s.last_hp = 0;
    }
}

/// How hard blows land on Chief by who strikes (user, 2026-11-07: "make chief tankier ... only for
/// regular enemies and mini bosses. big bosses should still be able to do big damage but not 1 hit
/// chief. at least 2-3 hit"): (damage scale, most Halo points one blow takes of shield 70 + body 30).
fn blow_rule(t: Option<combat::Threat>) -> (f32, f32) {
    match t {
        Some(combat::Threat::Regular) => (0.5, f32::MAX),
        Some(combat::Threat::MiniBoss) => (0.6, 50.0),
        Some(combat::Threat::Boss) => (1.0, 40.0),
        None => (1.0, f32::MAX),
    }
}

/// The game's own "player can't die" switch (WorldChrManDbgFlags.player_no_dead, read by the game
/// from its debug property GameData.PlayerNoDead: HP that would fall below 1 stays at 1). It is on
/// while Chief lives, so a blow bigger than his whole HP (the Fire Giant's) no longer kills him in
/// the game before the mod has turned it into shield damage; his death is the mod's call (body
/// health gone: switch off, HP 0). Found with fromsoftware-rs's pattern
/// "80 3d $ { ? ' } 00 0f 85 [4] 32 c0" (cmp byte [flags], 0; jne; xor al, al): 1.17.2's 0x3d6d230.
///
/// It replaced holding his max HP at 20x his real one, which the game rewrote back several times a
/// second: every blow landed in one of those rewrites and was thrown away, so Chief took no damage
/// at all (user, 2026-11-08: "ive become immune to damage").
const NO_DEAD_FLAG_RVA: usize = 0x3d6d230;

/// Test hook (settings file "laddertest": "god on" / "god off"): blows do Chief no harm.
pub(crate) static TEST_GOD: AtomicBool = AtomicBool::new(false);

fn set_no_dead(on: bool) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
    }
    static WARNED: AtomicBool = AtomicBool::new(false);
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    if base == 0 {
        return;
    }
    let flag = (base + NO_DEAD_FLAG_RVA) as *mut u8;
    let v = unsafe { flag.read_volatile() };
    if v > 1 {
        // Not a bool there: not this build's layout. Leave it alone.
        if !WARNED.swap(true, Ordering::Relaxed) {
            log(&format!("VITALITY: the no-death switch isn't where this build has it (byte {v}); big blows may kill Chief outright"));
        }
        return;
    }
    if v != on as u8 {
        unsafe { flag.write_volatile(on as u8) };
    }
}

/// Elden Ring's debug "Player Hide" and "Player Silence" (CHR_DBG_FLAGS +8 / +9, the byte after
/// PlayerNoDead's block: Hexinton's table names them): the AI can't see or hear the player. On while
/// Active Camo is.
pub(crate) fn set_player_hidden(on: bool) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
    }
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    if base == 0 {
        return;
    }
    for k in [8usize, 9] {
        let f = (base + NO_DEAD_FLAG_RVA + k) as *mut u8;
        let v = unsafe { f.read_volatile() };
        if v <= 1 && v != on as u8 {
            unsafe { f.write_volatile(on as u8) };
        }
    }
}

/// No Elden Ring status effects on Chief (user, 2026-11-27: "remove the ability to get status
/// effects"): poison, scarlet rot, blood loss, deathblight, frostbite, sleep and madness build up in
/// the character's resist module (ChrIns modules +0x20) as each resistance counting down from its
/// maximum (+0x10.. seven i32, maxima +0x2C..); held at the maximum every frame, nothing ever procs.
/// The layout is checked first (maxima 1..100000, each value within 0..max) and left alone if odd.
fn no_status_tick() {
    static STATE: AtomicU32 = AtomicU32::new(0); // 0 unchecked, 1 good, 2 odd
    let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else { return };
    let container = &*player.chr_ins.modules as *const eldenring::cs::ChrInsModuleContainer as *const usize;
    let module = unsafe { container.add(4).read() };
    if module < 0x10000 {
        return;
    }
    let vals = module as *mut i32;
    let read = |k: usize| unsafe { vals.add(4 + k).read_volatile() };
    let cur: [i32; 7] = std::array::from_fn(|k| read(k));
    let max: [i32; 7] = std::array::from_fn(|k| read(7 + k));
    let ok = (0..7).all(|k| max[k] > 0 && max[k] < 100_000 && cur[k] >= 0 && cur[k] <= max[k]);
    match STATE.load(Ordering::Relaxed) {
        0 => {
            STATE.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
            log(&format!(
                "STATUS: resist module {}: left {cur:?} of {max:?} (poison, rot, blood, blight, frost, sleep, madness){}",
                if ok { "found" } else { "looks odd" },
                if ok { "; held full: no status effects" } else { ": left alone" }
            ));
            if !ok {
                return;
            }
        }
        2 => return,
        _ => {}
    }
    if !ok {
        return;
    }
    for k in 0..7 {
        if cur[k] < max[k] {
            unsafe { vals.add(4 + k).write_volatile(max[k]) };
            static LOGGED: AtomicU32 = AtomicU32::new(0);
            if LOGGED.fetch_add(1, Ordering::Relaxed) < 5 {
                const NAMES: [&str; 7] = ["poison", "scarlet rot", "blood loss", "deathblight", "frostbite", "sleep", "madness"];
                log(&format!("STATUS: {} build-up cleared ({} of {})", NAMES[k], cur[k], max[k]));
            }
        }
    }
}

fn shield_tick() {
    let Ok(mut s) = SHIELD.lock() else { return };

    let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else {
        s.last_hp = -1;
        s.last_frame = None;
        s.in_world = false;
        return;
    };
    let d = &mut player.chr_ins.modules.data;
    // His real max HP is the game's own (no more buffer).
    s.base_max = d.max_hp.max(1);
    // Alive: the game can't kill him (the mod does, when his body health is gone).
    if d.hp > 0 && s.body > 0.0 {
        set_no_dead(true);
    }
    let game_reset = false;
    let base_max = s.base_max.max(1);

    let now = Instant::now();
    let dt = s
        .last_frame
        .map(|t| now.duration_since(t).as_secs_f32())
        .unwrap_or(0.0)
        .min(0.25);
    s.last_frame = Some(now);

    s.in_world = true;
    s.max = H2_SHIELD_VITALITY;
    s.body_max = H2_BODY_VITALITY;
    s.max_hp = d.max_hp;
    s.stamina = d.stamina;
    s.max_stamina = d.max_stamina;

    // Entering the world (load, warp): full shield and body, settings re-read.
    if s.last_hp < 0 {
        s.shield_fraction = shield_fraction_setting();
        s.value = s.max;
        s.body = s.body_max;
        s.last_damage = None;
        s.last_body_damage = None;
        if d.hp > 0 {
            d.hp = d.max_hp;
        }
        s.last_hp = d.hp;
        s.hp = d.hp;
        log(&format!(
            "VITALITY: Halo 2 rules. shield {:.0} + body {:.0} Halo points; full shield = {:.0} Elden Ring damage ({:.0}% of max HP {})",
            s.max,
            s.body_max,
            base_max as f32 * s.shield_fraction,
            s.shield_fraction * 100.0,
            base_max
        ));
        return;
    }
    s.er_per_point = (base_max as f32 * s.shield_fraction / H2_SHIELD_VITALITY).max(0.01);

    // Back from 0 HP (respawned at a grace): full shield and body.
    if s.last_hp == 0 && d.hp > 0 {
        s.value = s.max;
        s.body = s.body_max;
        s.last_damage = None;
        s.last_body_damage = None;
        log("respawned: shield and body reset to full");
    }

    if game_reset {
        s.last_hp = d.hp;
    }
    let hp = d.hp;
    if hp < s.last_hp && s.last_hp > 0 && TEST_GOD.load(Ordering::Relaxed) {
        // Test hook (laddertest "god on"): an agent's boss tests without Chief dying.
        log(&format!("HIT: {} damage ignored (test: god on)", s.last_hp - hp));
        d.hp = d.max_hp;
    } else if hp < s.last_hp && s.last_hp > 0 && abilities::invulnerable() {
        // Armor Lock (abilities.rs): nothing gets through.
        log(&format!("HIT: {} damage stopped by Armor Lock", s.last_hp - hp));
        d.hp = d.max_hp;
    } else if let Some(by) = (hp < s.last_hp && s.last_hp > 0).then(|| abilities::blocks_hit(combat::chr_pos(&player.chr_ins.last_hit_by))).flatten() {
        // Hardlight Shield (hits from the front), Drop Shield (from outside the bubble).
        log(&format!("HIT: {} damage stopped by the {by}", s.last_hp - hp));
        d.hp = d.max_hp;
    } else if hp < s.last_hp && s.last_hp > 0 && (combat::parry_guarded() || combat::parry_on_hit(&player.chr_ins.last_hit_by)) {
        // Parried (combat.rs): the blow it caught does no harm.
        log(&format!("HIT: {} damage parried: no harm", s.last_hp - hp));
        d.hp = d.max_hp;
    } else if hp < s.last_hp && s.last_hp > 0 {
        let damage_er = s.last_hp - hp;
        death::note_damage("hit");
        // By who struck: regular enemies and mini bosses hit softer, a boss's blow is capped so
        // Chief takes three (the Fire Giant's whole-HP blows included).
        let threat = combat::threat_of(&player.chr_ins.last_hit_by).or_else(|| Some(combat::threat_unknown()));
        let (scale, cap) = blow_rule(threat.map(|t| t.1));
        let mut points = damage_er as f32 / s.er_per_point * scale;
        let mut capped = false;
        if points > cap {
            points = cap;
            capped = true;
        }
        let shield_before = s.value;
        let to_shield = points.min(s.value);
        s.value -= to_shield;
        if s.value < 0.01 {
            s.value = 0.0;
        }
        points -= to_shield;
        // Any damage stuns the shield; damage that gets through stuns body health too.
        s.last_damage = Some(now);
        let mut note = String::new();
        if shield_before > 0.0 && s.value <= 0.0 {
            note += "  ** SHIELD DOWN **";
        }
        if points > 0.0 {
            s.body = (s.body - points).max(0.0);
            s.last_body_damage = Some(now);
        }
        if s.body <= 0.0 {
            set_no_dead(false);
            d.hp = 0;
            note += "  ** BODY HEALTH GONE: dead **";
        } else {
            // Elden Ring HP stays full while Chief lives.
            d.hp = d.max_hp;
        }
        if let Some((npc, t)) = threat {
            note += &format!("  ({t:?} npc {npc}: x{scale}{})", if capped { format!(", capped at {cap:.0}") } else { String::new() });
        }
        log(&format!(
            "HIT: {damage_er} damage = {:.1} Halo points -> shield {:.1}/{:.0} body {:.1}/{:.0}{note}",
            damage_er as f32 / s.er_per_point,
            s.value,
            s.max,
            s.body,
            s.body_max
        ));
    } else if d.hp > 0 && d.hp < d.max_hp {
        // Healing, max HP changes, or HP lost outside a frame we saw: keep HP full.
        d.hp = d.max_hp;
    }
    s.last_hp = d.hp;
    s.hp = d.hp;

    // Recharge (Halo 2: shield after 5 s, full in 2 s; body after 10 s, full in 5 s).
    if d.hp > 0 {
        let since = |t: Option<Instant>| t.map_or(f32::MAX, |t| now.duration_since(t).as_secs_f32());
        if s.value < s.max && since(s.last_damage) >= H2_SHIELD_STUN_SECS {
            s.value = (s.value + s.max / H2_SHIELD_RECHARGE_SECS * dt).min(s.max);
            if s.value >= s.max {
                log("shield fully recharged");
            }
        }
        // Drop Shield's bubble and the Regeneration Field heal while Chief stands in them (abilities.rs).
        let (hs, hb) = abilities::heal_rate();
        if hs > 0.0 || hb > 0.0 {
            s.value = (s.value + s.max * hs * dt).min(s.max);
            s.body = (s.body + s.body_max * hb * dt).min(s.body_max);
        }
        if s.body < s.body_max && since(s.last_body_damage) >= H2_BODY_STUN_SECS {
            s.body = (s.body + s.body_max / H2_BODY_RECHARGE_SECS * dt).min(s.body_max);
            if s.body >= s.body_max {
                log("body health fully recharged");
            }
        }
    }
}

struct ShieldSounds {
    /// The alarm looping now: (sound, true for the empty-shield alarm).
    alarm: Option<(u64, bool)>,
    charge: Option<u64>,
    recharging: bool,
    last_damage: Option<Instant>,
    last_hit_sound: Option<Instant>,
    frac: f32,
}

static SHIELD_SOUNDS: Mutex<ShieldSounds> =
    Mutex::new(ShieldSounds { alarm: None, charge: None, recharging: false, last_damage: None, last_hit_sound: None, frac: 1.0 });

/// Halo 2's shield sounds: the hit, the recharge, the low-shield beeping and the empty-shield
/// alarm. Silent outside gameplay (menus) and when dead.
fn shield_sounds() {
    use sound::At;
    let (frac, recharging, alive, last_damage) = {
        let Ok(s) = SHIELD.lock() else { return };
        let since = s.last_damage.map_or(f32::MAX, |t| t.elapsed().as_secs_f32());
        let frac = if s.max > 0.0 { s.value / s.max } else { 1.0 };
        (frac, s.in_world && s.value < s.max && since >= H2_SHIELD_STUN_SECS, s.in_world && s.body > 0.0 && s.hp > 0, s.last_damage)
    };
    let Ok(mut st) = SHIELD_SOUNDS.lock() else { return };
    let playing = alive && input::in_gameplay();

    // Hit: the shield took it (rate-limited; Elden Ring plays its own hit too).
    if last_damage != st.last_damage {
        if playing && st.frac > 0.0 && last_damage.is_some() && st.last_hit_sound.map_or(true, |t| t.elapsed().as_secs_f32() > 0.4) {
            sound::play("ui:shield_hit", At::Head, 0.6);
            st.last_hit_sound = Some(Instant::now());
        }
        st.last_damage = last_damage;
    }
    st.frac = frac;

    // Recharge: starts when the shield does; cut short if it's interrupted.
    if recharging && !st.recharging && playing {
        st.charge = sound::play_one("ui:shield_charge", At::Head, 0.8);
    } else if !recharging && st.recharging && frac < 0.999 {
        if let Some(id) = st.charge.take() {
            sound::stop(id);
        }
    }
    st.recharging = recharging;

    let want = if !playing {
        None
    } else if frac <= 0.0 {
        Some(true)
    } else if frac < 0.25 && !recharging {
        Some(false)
    } else {
        None
    };
    if st.alarm.map(|a| a.1) != want {
        if let Some((id, _)) = st.alarm.take() {
            sound::finish(id);
        }
        if let Some(empty) = want {
            let key = if empty { "ui:shield_depleted" } else { "ui:shield_low" };
            st.alarm = sound::play_loop(key, At::Head, 0.7).map(|id| (id, empty));
        }
    }
}

/// Halo 2 has no levels: the level and the eight attributes stay as they were when you
/// entered the world, and runes never go up (spending and dropping them still work).
struct Progress {
    level: u32,
    attrs: [u32; 8],
    runes: u32,
    pgd_max: [u32; 6],
    data_max: [i32; 7],
}

static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);

fn progression_tick() {
    let Ok(mut prev) = PROGRESS.lock() else { return };
    let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else {
        *prev = None;
        return;
    };
    let mut pgd_ptr = player.player_game_data;
    let g = unsafe { pgd_ptr.as_mut() };
    let d = &mut player.chr_ins.modules.data;
    let attrs = [g.vigor, g.mind, g.endurance, g.strength, g.dexterity, g.intelligence, g.faith, g.arcane];

    let Some(p) = prev.as_mut() else {
        *prev = Some(Progress {
            level: g.level,
            attrs,
            runes: g.rune_count,
            pgd_max: [g.current_max_hp, g.base_max_hp, g.current_max_fp, g.base_max_fp, g.current_max_stamina, g.base_max_stamina],
            data_max: [d.max_hp, d.max_uncapped_hp, d.base_hp, d.max_fp, d.base_fp, d.max_stamina, d.base_stamina],
        });
        log(&format!("LEVEL: locked at level {} (runes held: {})", g.level, g.rune_count));
        return;
    };

    if g.level != p.level || attrs != p.attrs {
        // Undo the level-up (or respec) and refund what it cost this tick.
        let refund = p.runes.saturating_sub(g.rune_count);
        log(&format!(
            "LEVEL: blocked a change to level {} (back to {}), refunded {refund} runes",
            g.level, p.level
        ));
        g.level = p.level;
        [g.vigor, g.mind, g.endurance, g.strength, g.dexterity, g.intelligence, g.faith, g.arcane] = p.attrs;
        [g.current_max_hp, g.base_max_hp, g.current_max_fp, g.base_max_fp, g.current_max_stamina, g.base_max_stamina] = p.pgd_max;
        [d.max_hp, d.max_uncapped_hp, d.base_hp, d.max_fp, d.base_fp, d.max_stamina, d.base_stamina] = p.data_max;
        g.rune_count = p.runes;
        d.hp = d.hp.min(d.max_hp);
        d.fp = d.fp.min(d.max_fp);
        d.stamina = d.stamina.min(d.max_stamina);
        return;
    }

    if g.rune_count > p.runes {
        log(&format!("RUNES: blocked +{} (Halo 2 has no runes)", g.rune_count - p.runes));
        g.rune_count = p.runes;
    } else {
        p.runes = g.rune_count;
    }
    // Gear (talismans, Great Runes) may still change the maxima; follow them.
    p.pgd_max = [g.current_max_hp, g.base_max_hp, g.current_max_fp, g.base_max_fp, g.current_max_stamina, g.base_max_stamina];
    p.data_max = [d.max_hp, d.max_uncapped_hp, d.base_hp, d.max_fp, d.base_fp, d.max_stamina, d.base_stamina];
}

static BODY_HIDDEN: AtomicBool = AtomicBool::new(false);

fn hide_model_tick() {
    // First Person Souls hides only the head; its arms and weapon go once Chief's arms replace them.
    let hide = !external_fps() || viewmodel::active() || warthog::active();
    if let Ok(player) = unsafe { PlayerIns::local_player_mut() } {
        if hide {
            player.chr_ins.chr_flags1c5.set_enable_render(false);
            if !BODY_HIDDEN.swap(true, Ordering::Relaxed) {
                log("VIEW: Elden Ring body and weapons hidden (Chief's arms shown instead)");
            }
        } else if BODY_HIDDEN.swap(false, Ordering::Relaxed) {
            player.chr_ins.chr_flags1c5.set_enable_render(true);
        }
    }
}

/// Game thread, just before drawing: camera to the head, plus weapon zoom.
fn camera_tick() {
    // Again just before drawing, in case First Person Souls turned the body back on this frame.
    if HIDE_MODEL.load(Ordering::Relaxed) {
        hide_model_tick();
    }
    warthog::hide_torrent();
    invaders::hide_models();
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else {
        return;
    };
    let pos = &player.chr_ins.modules.physics.position;
    let (px, py, pz) = (pos.0, pos.1, pos.2);
    let zoom = weapons::zoom_factor();

    if let Ok(cam) = unsafe { CSCamera::instance_mut() } {
        let c = &mut cam.pers_cam_1;
        // Our own first-person camera: at Chief's eyes, with a first-person field of view (the
        // game's is about 48 degrees vertical, made for its third-person camera). With First Person
        // Souls loaded, it has already placed the camera. Cutscenes keep their own camera (as First
        // Person Souls lets them).
        if !external_fps() && !cutscene::playing() {
            c.matrix.3.0 = px;
            c.matrix.3.1 = py + EYE_HEIGHT;
            c.matrix.3.2 = pz;
            look::view_trace([px, py, pz]);
            // The view straight from the look angles (the follow camera's own matrix aims from where
            // it trails behind Chief). Right and up keep the game's handedness.
            if let Some((yaw, pitch)) = look::view_angles() {
                let f = look::view_dir(yaw, pitch);
                let m = &mut c.matrix;
                let (old_r, old_u) = ([m.0.0, m.0.1, m.0.2], [m.1.0, m.1.1, m.1.2]);
                let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                let mut r = cross([0.0, 1.0, 0.0], f);
                let n = dot(r, r).sqrt();
                if n > 1e-4 {
                    r = r.map(|v| v / n);
                    if dot(r, old_r) < 0.0 {
                        r = r.map(|v| -v);
                    }
                    let mut u = cross(f, r);
                    if dot(u, old_u) < 0.0 {
                        u = u.map(|v| -v);
                    }
                    (m.0.0, m.0.1, m.0.2) = (r[0], r[1], r[2]);
                    (m.1.0, m.1.1, m.1.2) = (u[0], u[1], u[2]);
                    (m.2.0, m.2.1, m.2.2) = (f[0], f[1], f[2]);
                    // The eyes turn about the neck, as a head tilts (First Person Souls' camera rode
                    // Chief's head bone; a camera pivoting on the eye point felt wrong, user
                    // 2026-11-10): looking down they come forward and down, looking up back.
                    let neck = [px, py + EYE_HEIGHT - NECK_UP, pz];
                    m.3.0 = neck[0] + u[0] * NECK_UP + f[0] * NECK_FORWARD;
                    m.3.1 = neck[1] + u[1] * NECK_UP + f[1] * NECK_FORWARD;
                    m.3.2 = neck[2] + u[2] * NECK_UP + f[2] * NECK_FORWARD;
                }
            }
            let aspect = if c.aspect_ratio > 0.5 && c.aspect_ratio < 4.0 { c.aspect_ratio } else { 16.0 / 9.0 };
            look::note_aspect(aspect);
            c.fov = match look::fov() {
                Some(h) => 2.0 * ((h.to_radians() * 0.5).tan() / aspect).atan(),
                None => OWN_CAMERA_FOV,
            };
            if !OWN_CAMERA_LOGGED.swap(true, Ordering::Relaxed) {
                log(&format!(
                    "VIEW: the mod's own first-person camera: {:.0} deg across, {:.0} deg high at {aspect:.2}:1",
                    (2.0 * ((c.fov * 0.5).tan() * aspect).atan()).to_degrees(),
                    c.fov.to_degrees()
                ));
            }
        }
        // Halo 2 crouch (held L3): the view drops as Chief crouches.
        let drop = movement::crouch_camera_drop(c.matrix.3.1 - py);
        if drop > 0.001 {
            c.matrix.3.1 -= drop;
        }

        if zoom > 1.01 {
            // Zoom relative to the FOV the game had before we started zooming,
            // so the effect never compounds from frame to frame.
            let mut base = f32::from_bits(BASE_FOV.load(Ordering::Relaxed));
            if !(base > 0.1 && base < 3.0) {
                base = c.fov;
            }
            c.fov = 2.0 * ((base * 0.5).tan() / zoom).atan();
        } else {
            BASE_FOV.store(c.fov.to_bits(), Ordering::Relaxed);
        }

        if external_fps() {
            // About every 5 s: how far the drawn camera is from your head.
            let n = CAM_LOG_COUNTER.fetch_add(1, Ordering::Relaxed);
            if n % 300 == 0 {
                let (dx, dy, dz) = (c.matrix.3.0 - px, c.matrix.3.1 - (py + EYE_HEIGHT), c.matrix.3.2 - pz);
                log(&format!(
                    "VIEW: camera is {:.2} m from your head (fov {:.3})",
                    (dx * dx + dy * dy + dz * dz).sqrt(),
                    c.fov
                ));
            }
        }

        // Driving the Warthog: Halo 2's chase camera behind it, along the view.
        if let Some(eye) = warthog::chase_camera([c.matrix.2.0, c.matrix.2.1, c.matrix.2.2]) {
            c.matrix.3.0 = eye[0];
            c.matrix.3.1 = eye[1];
            c.matrix.3.2 = eye[2];
        }

        // Carrying a Halo 3 turret or flamethrower: Halo 3's camera behind Chief (thirdperson.rs).
        {
            let m = &mut c.matrix;
            let mut rows = [[m.0.0, m.0.1, m.0.2], [m.1.0, m.1.1, m.1.2], [m.2.0, m.2.1, m.2.2], [m.3.0, m.3.1, m.3.2]];
            let allowed = viewmodel::active() && death::view().is_none() && !warthog::active() && !sync::active() && !terminal::active();
            thirdperson::camera(&mut rows, [px, py, pz], allowed);
            (m.3.0, m.3.1, m.3.2) = (rows[3][0], rows[3][1], rows[3][2]);
        }

        // Armor Lock, Drop Shield, Regeneration Field, Thruster Pack: behind Chief (abilities.rs).
        if death::view().is_none() && !sync::active() && !terminal::active() && !warthog::active() {
            let m = &mut c.matrix;
            let mut rows = [[m.0.0, m.0.1, m.0.2], [m.1.0, m.1.1, m.1.2], [m.2.0, m.2.1, m.2.2], [m.3.0, m.3.1, m.3.2]];
            abilities::camera(&mut rows, [px, py, pz]);
            (m.1.0, m.1.1, m.1.2) = (rows[1][0], rows[1][1], rows[1][2]);
            (m.2.0, m.2.1, m.2.2) = (rows[2][0], rows[2][1], rows[2][2]);
            (m.3.0, m.3.1, m.3.2) = (rows[3][0], rows[3][1], rows[3][2]);
        }

        // Assassinating: Reach's cutaway to the side of the pair (sync.rs).
        if let Some(s) = sync::view() {
            let m = &mut c.matrix;
            let mut rows = [[m.0.0, m.0.1, m.0.2], [m.1.0, m.1.1, m.1.2], [m.2.0, m.2.1, m.2.2], [m.3.0, m.3.1, m.3.2]];
            sync::camera(&s, &mut rows);
            (m.0.0, m.0.1, m.0.2) = (rows[0][0], rows[0][1], rows[0][2]);
            (m.1.0, m.1.1, m.1.2) = (rows[1][0], rows[1][1], rows[1][2]);
            (m.2.0, m.2.1, m.2.2) = (rows[2][0], rows[2][1], rows[2][2]);
            (m.3.0, m.3.1, m.3.2) = (rows[3][0], rows[3][1], rows[3][2]);
        }

        // Uploading Cortana at a grace's terminal: Chief's own eyes (terminal.rs).
        if let Some(t) = terminal::view() {
            let m = &mut c.matrix;
            let mut rows = [[m.0.0, m.0.1, m.0.2], [m.1.0, m.1.1, m.1.2], [m.2.0, m.2.1, m.2.2], [m.3.0, m.3.1, m.3.2]];
            terminal::camera(&t, &mut rows);
            (m.0.0, m.0.1, m.0.2) = (rows[0][0], rows[0][1], rows[0][2]);
            (m.1.0, m.1.1, m.1.2) = (rows[1][0], rows[1][1], rows[1][2]);
            (m.2.0, m.2.1, m.2.2) = (rows[2][0], rows[2][1], rows[2][2]);
            (m.3.0, m.3.1, m.3.2) = (rows[3][0], rows[3][1], rows[3][2]);
            // Halo 4's narrower first-person view (the cuts in and out are in black).
            let aspect = if c.aspect_ratio > 0.5 && c.aspect_ratio < 4.0 { c.aspect_ratio } else { 16.0 / 9.0 };
            c.fov = terminal::fov(aspect);
        }

        // Dead: Halo 2's death camera, behind and above Chief's body.
        if let Some(d) = death::view() {
            let m = &mut c.matrix;
            let mut rows = [[m.0.0, m.0.1, m.0.2], [m.1.0, m.1.1, m.1.2], [m.2.0, m.2.1, m.2.2], [m.3.0, m.3.1, m.3.2]];
            death::camera(&d, &mut rows);
            (m.0.0, m.0.1, m.0.2) = (rows[0][0], rows[0][1], rows[0][2]);
            (m.1.0, m.1.1, m.1.2) = (rows[1][0], rows[1][1], rows[1][2]);
            (m.2.0, m.2.1, m.2.2) = (rows[2][0], rows[2][1], rows[2][2]);
            (m.3.0, m.3.1, m.3.2) = (rows[3][0], rows[3][1], rows[3][2]);
        }

        let m = &c.matrix;
        combat::publish_camera(
            [m.3.0, m.3.1, m.3.2],
            [m.0.0, m.0.1, m.0.2],
            [m.1.0, m.1.1, m.1.2],
            [m.2.0, m.2.1, m.2.2],
            c.fov,
            [px, py, pz],
            c.near_plane,
            c.far_plane,
        );
    }
}

// ---------------------------------------------------------------------------
// HUD (hudhook + ImGui, DirectX 12): Master Chief's Halo 2 HUD, see hud2.rs
// ---------------------------------------------------------------------------

type Col = [f32; 4];

const SEG_MID: u32 = 32;
/// Seconds of white flash on the shield bar after a hit.
const SHIELD_FLASH_SECS: f32 = 0.5;

/// Last good copy of everything the HUD reads from other threads. A read that finds a lock busy
/// reuses the previous frame's values instead of skipping the frame (that was the flicker).
struct HaloHud {
    /// (shield, shield max, body, body max, in world), Halo points.
    shield: Option<(f32, f32, f32, f32, bool)>,
    ammo: Option<weapons::Snapshot>,
    world: Option<combat::WorldView>,
    pickups: Option<Vec<pickups::Marker>>,
    bolts: Option<Vec<combat::BoltMarker>>,
    blips: Option<Vec<combat::Blip>>,
    data: Option<hud2::HudData>,
    load_tried: bool,
    /// Texture slot -> (texture, contents key, width, height).
    slots: HashMap<u64, (imgui::TextureId, u64)>,
    frame: Option<hud2::Frame>,
    /// Pickup icons: weapon index -> texture slot.
    icons: HashMap<usize, (u64, f32, f32)>,
    last_shield: f32,
    flash_at: Option<Instant>,
    empty_since: Option<Instant>,
    started: Instant,
    drawing: bool,
}

impl HaloHud {
    /// Called by hudhook's entry point; we use it to start our own thread, since hudhook owns DllMain.
    fn new() -> Self {
        log("HUD: render loop constructed (hudhook entry point ran).");
        thread::spawn(run);
        HaloHud {
            shield: None,
            ammo: None,
            world: None,
            pickups: None,
            bolts: None,
            blips: None,
            data: None,
            load_tried: false,
            slots: HashMap::new(),
            frame: None,
            icons: HashMap::new(),
            last_shield: 0.0,
            flash_at: None,
            empty_since: None,
            started: Instant::now(),
            drawing: false,
        }
    }

    fn hud_gun(g: &weapons::GunSnap) -> hud2::HudGun {
        let d = weapons::def(g.weapon);
        hud2::HudGun {
            weapon: g.weapon,
            mag: g.mag,
            mag_max: d.mag,
            reserve: g.reserve,
            battery: g.battery,
            heat: g.heat,
            overheated: g.overheated,
            uses_battery: d.uses_battery(),
            charge: g.charge,
            bloom: g.bloom,
            recovery: g.recovery,
        }
    }

    /// Uploads or refreshes one texture slot.
    fn ensure_slot(
        slots: &mut HashMap<u64, (imgui::TextureId, u64)>,
        rc: &mut dyn hudhook::RenderContext,
        data: &hud2::HudData,
        slot: u64,
        key: u64,
        img_name: &str,
        shader: Option<(&str, [[f32; 4]; 9])>,
    ) {
        if slots.get(&slot).is_some_and(|(_, k)| *k == key) {
            return;
        }
        let Some(img) = data.images.get(img_name) else { return };
        let px = hud2::shade_pixels(img, shader, data);
        match slots.get(&slot).map(|(t, _)| *t) {
            Some(tex) => {
                if rc.replace_texture(tex, &px, img.w, img.h).is_ok() {
                    slots.insert(slot, (tex, key));
                }
            }
            None => match rc.load_texture(&px, img.w, img.h) {
                Ok(tex) => {
                    slots.insert(slot, (tex, key));
                }
                Err(e) => log(&format!("HUD: texture upload failed for {img_name}: {e:?}")),
            },
        }
    }
}

/// The terminal's rest menu (restmenu.rs) in Halo's style: the grace's name in Halo blue on top, the
/// options in the middle (the chosen one on a blue bar), a quote's subtitle low down, over a dimmed
/// screen (black while the game sits Chief down behind it).
/// The Halo pause menu, in the Master Chief Collection's manner: Elden Ring's menu hidden under a dark
/// panel on the left (and its pouch on the right), the game dimmed between, the title at the top left,
/// the entries in a column with a lit bar on the chosen one, the buttons at the bottom. Settings has
/// the field of view's slider; Controls a wider panel with the keyboard's and the controller's columns.
fn pause_menu_frame(data: &hud2::HudData, fr: &mut hud2::Frame, pv: &pausemenu::PauseView, w: f32, h: f32) {
    use hud2::Draw;
    let a = pv.alpha.clamp(0.0, 1.0);
    let panel_w = if pv.columns { w * 0.62 } else { w * 0.38 };
    let line = (h * 0.002).max(1.0);
    // Covering the game's own screens while the mod steers them (co-op items from the inventory).
    if pv.cover {
        fr.draws.push(Draw::Rect { p0: [0.0, 0.0], p1: [w, h], col: [0.005, 0.015, 0.04, 1.0] });
    }
    // The game dimmed; Elden Ring's pouch and gestures (right) hidden.
    fr.draws.push(Draw::Rect { p0: [panel_w, 0.0], p1: [w, h], col: [0.0, 0.01, 0.03, 0.55 * a] });
    fr.draws.push(Draw::Rect { p0: [w * 0.82, 0.0], p1: [w, h], col: [0.0, 0.01, 0.03, 0.9 * a] });
    // The panel over Elden Ring's list (solid: none of its menu shows through), with a thin lit edge.
    fr.draws.push(Draw::Rect { p0: [0.0, 0.0], p1: [panel_w, h], col: [0.01, 0.03, 0.07, a] });
    fr.draws.push(Draw::Rect { p0: [panel_w, 0.0], p1: [panel_w + line, h], col: [0.35, 0.62, 0.95, 0.55 * a] });
    let blue = [0.45, 0.75, 1.0, a];
    let pale = [0.62, 0.78, 0.95, 0.9 * a];
    let x = w * 0.06;
    let right = panel_w - w * 0.04;
    data.draw_text_px(fr, "HALO RING", [x, h * 0.12], h * 0.055, 0, [0.85, 0.92, 1.0, a]);
    data.draw_text_px(fr, pv.title, [x, h * 0.12 + h * 0.072], h * 0.026, 0, [0.55, 0.72, 0.92, 0.9 * a]);
    fr.draws.push(Draw::Rect { p0: [x, h * 0.245], p1: [right, h * 0.245 + line], col: [0.45, 0.75, 1.0, 0.5 * a] });
    if let Some(busy) = pv.busy {
        data.draw_text_px(fr, busy, [x, h * 0.45], h * 0.03, 0, [1.0, 1.0, 1.0, a]);
        return;
    }
    let (ip, step, top) = if pv.columns { (h * 0.026, h * 0.044, h * 0.31) } else { (h * 0.034, h * 0.072, h * 0.31) };
    // Controls: the columns' headings, and where they sit.
    let (col1, col2) = (x + (right - x) * 0.60, x + (right - x) * 0.87);
    if pv.columns {
        let hp = h * 0.019;
        data.draw_text_px(fr, "KEYBOARD", [col1, h * 0.268], hp, 1, [0.55, 0.72, 0.92, 0.8 * a]);
        data.draw_text_px(fr, "CONTROLLER", [col2, h * 0.268], hp, 1, [0.55, 0.72, 0.92, 0.8 * a]);
    }
    let shown = pv.rows.len().saturating_sub(pv.first).min(pv.visible);
    // Where each row is, for the mouse (pausemenu.rs).
    pausemenu::set_mouse_rows(
        (pv.first..pv.first + shown)
            .enumerate()
            .map(|(slot, i)| {
                let y = top + step * slot as f32;
                (i, y - step * 0.5 + ip * 0.5, y + step * 0.5 + ip * 0.5)
            })
            .collect(),
        panel_w,
        [w, h],
    );
    for (slot, i) in (pv.first..pv.first + shown).enumerate() {
        let row = &pv.rows[i];
        let y = top + step * slot as f32;
        let chosen = i == pv.selected;
        if chosen {
            let (y0, y1) = if pv.columns { (y - ip * 0.35, y + ip * 1.35) } else { (y - ip * 0.45, y + ip * 1.45) };
            fr.draws.push(Draw::Rect { p0: [0.0, y0], p1: [panel_w, y1], col: [0.18, 0.42, 0.78, 0.6 * a] });
            fr.draws.push(Draw::Rect { p0: [0.0, y0], p1: [(h * 0.006).max(3.0), y1], col: blue });
        }
        let col = if !row.enabled {
            [0.40, 0.46, 0.55, 0.6 * a]
        } else if chosen {
            [1.0, 1.0, 1.0, a]
        } else {
            pale
        };
        data.draw_text_px(fr, &row.label.to_uppercase(), [x, y], ip, 0, col);
        if pv.columns {
            if row.capturing {
                // Blinks while it waits for the new key or button.
                let on = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()) / 400) % 2 == 0;
                let wait = [1.0, 0.85, 0.35, if on { a } else { 0.35 * a }];
                data.draw_text_px(fr, "PRESS", [col1, y], ip, 1, wait);
                data.draw_text_px(fr, "PRESS", [col2, y], ip, 1, wait);
            } else {
                if let Some(v) = &row.value {
                    data.draw_text_px(fr, v, [col1, y], ip, 1, col);
                }
                if let Some(v) = &row.value2 {
                    data.draw_text_px(fr, v, [col2, y], ip, 1, col);
                }
            }
        } else if let Some(v) = &row.value {
            data.draw_text_px(fr, v, [right, y], ip, 2, col);
        }
        if let Some(f) = row.slider {
            // The slider under its name: a track, the filled part and a knob.
            let (x0, x1) = (x, right);
            let yb = y + ip * 1.12;
            let th = (h * 0.005).max(2.0);
            let fx = x0 + (x1 - x0) * f.clamp(0.0, 1.0);
            fr.draws.push(Draw::Rect { p0: [x0, yb], p1: [x1, yb + th], col: [0.25, 0.35, 0.5, 0.8 * a] });
            fr.draws.push(Draw::Rect { p0: [x0, yb], p1: [fx, yb + th], col: blue });
            let k = th * 1.6;
            fr.draws.push(Draw::Rect { p0: [fx - th * 0.6, yb - k * 0.5], p1: [fx + th * 0.6, yb + th + k * 0.5], col: [1.0, 1.0, 1.0, a] });
        }
    }
    // A scroll bar when the list is longer than the panel.
    if pv.rows.len() > shown && shown > 0 {
        let (y0, y1) = (top - ip * 0.35, top + step * shown as f32 - step + ip * 1.35);
        let bx = panel_w - w * 0.012;
        let n = pv.rows.len() as f32;
        let t0 = y0 + (y1 - y0) * pv.first as f32 / n;
        let t1 = y0 + (y1 - y0) * (pv.first + shown) as f32 / n;
        fr.draws.push(Draw::Rect { p0: [bx, y0], p1: [bx + line * 2.0, y1], col: [0.25, 0.35, 0.5, 0.6 * a] });
        fr.draws.push(Draw::Rect { p0: [bx - line, t0], p1: [bx + line * 3.0, t1], col: blue });
    }
    if let Some(n) = &pv.note {
        data.draw_text_px(fr, &n.to_uppercase(), [x, h * 0.895], h * 0.022, 0, [1.0, 0.85, 0.35, a]);
    }
    data.draw_text_px(fr, &pv.hint, [x, h * 0.935], h * 0.022, 0, [0.62, 0.78, 0.95, 0.75 * a]);
}

/// The title screen's menu (titlemenu.rs) in Halo's style: a dark panel over Elden Ring's list (none
/// of it shows through), lit rules and corner ticks in Halo blue, the entries centred in the Halo
/// font, the game's chosen entry on a blue bar.
fn title_menu_frame(data: &hud2::HudData, fr: &mut hud2::Frame, tv: &titlemenu::TitleView, w: f32, h: f32) {
    use hud2::Draw;
    let a = tv.alpha.clamp(0.0, 1.0);
    let cx = w * 0.5;
    let half = h * 0.31;
    let (x0, x1, y0, y1) = (cx - half, cx + half, h * 0.655, h * 0.918);
    let line = (h * 0.002).max(1.0);
    let blue = [0.45, 0.75, 1.0, a];
    // A soft edge, then the panel.
    for k in 1..=3 {
        let e = h * 0.007 * k as f32;
        fr.draws.push(Draw::Rect { p0: [x0 - e, y0 - e * 0.5], p1: [x1 + e, y1 + e * 0.5], col: [0.0, 0.01, 0.03, 0.16 * a] });
    }
    fr.draws.push(Draw::Rect { p0: [x0, y0], p1: [x1, y1], col: [0.01, 0.03, 0.07, 0.95 * a] });
    // Lit rules top and bottom, with ticks at the corners.
    fr.draws.push(Draw::Rect { p0: [x0, y0], p1: [x1, y0 + line], col: [0.45, 0.75, 1.0, 0.65 * a] });
    fr.draws.push(Draw::Rect { p0: [x0, y1 - line], p1: [x1, y1], col: [0.45, 0.75, 1.0, 0.35 * a] });
    let tick = h * 0.014;
    for x in [x0, x1 - line * 2.0] {
        fr.draws.push(Draw::Rect { p0: [x, y0], p1: [x + line * 2.0, y0 + tick], col: blue });
        fr.draws.push(Draw::Rect { p0: [x, y1 - tick], p1: [x + line * 2.0, y1], col: [0.45, 0.75, 1.0, 0.6 * a] });
    }
    let n = tv.items.len().max(1);
    let (step, ip) = (h * 0.045, h * 0.03);
    let top = (y0 + y1) * 0.5 - (step * (n - 1) as f32 + ip) * 0.5;
    let inset = h * 0.025;
    for (i, label) in tv.items.iter().enumerate() {
        let y = top + step * i as f32;
        let chosen = i == tv.selected;
        if chosen {
            let (b0, b1) = (y - ip * 0.4, y + ip * 1.4);
            fr.draws.push(Draw::Rect { p0: [x0 + inset, b0], p1: [x1 - inset, b1], col: [0.18, 0.42, 0.78, 0.6 * a] });
            fr.draws.push(Draw::Rect { p0: [x0 + inset, b0], p1: [x0 + inset + (h * 0.005).max(3.0), b1], col: blue });
            fr.draws.push(Draw::Rect { p0: [x1 - inset - (h * 0.005).max(3.0), b0], p1: [x1 - inset, b1], col: blue });
        }
        let col = if chosen { [1.0, 1.0, 1.0, a] } else { [0.62, 0.78, 0.95, 0.9 * a] };
        data.draw_text_px(fr, label, [cx, y], ip, 1, col);
    }
}

/// New Game (newgame.rs) over the whole screen, Elden Ring's character creation out of sight: CHOOSE
/// YOUR SPARTAN (each game, the chosen one on a blue bar, the games not set up dimmed), then the NAME: pop-up with the text as typed, or a short note while the mod steps through
/// the game's screens.
fn new_game_frame(data: &hud2::HudData, fr: &mut hud2::Frame, nv: &newgame::NewGameView, w: f32, h: f32) {
    use hud2::Draw;
    let blue = [0.45, 0.75, 1.0, 1.0];
    let dim_blue = [0.62, 0.78, 0.95, 0.9];
    // The screen: deep blue-black, a little lighter in the middle band.
    fr.draws.push(Draw::Rect { p0: [0.0, 0.0], p1: [w, h], col: [0.005, 0.012, 0.03, 1.0] });
    let bands = 12;
    for i in 0..bands {
        let t = (i as f32 + 0.5) / bands as f32;
        let k = 1.0 - (2.0 * t - 1.0).abs();
        let (y0, y1) = (h * i as f32 / bands as f32, h * (i + 1) as f32 / bands as f32);
        fr.draws.push(Draw::Rect { p0: [0.0, y0], p1: [w, y1], col: [0.02, 0.06, 0.12, 0.35 * k] });
    }
    let cx = w * 0.5;
    let line = (h * 0.002).max(1.0);
    let panel = |fr: &mut hud2::Frame, x0: f32, y0: f32, x1: f32, y1: f32| {
        for k in 1..=3 {
            let e = h * 0.007 * k as f32;
            fr.draws.push(Draw::Rect { p0: [x0 - e, y0 - e * 0.5], p1: [x1 + e, y1 + e * 0.5], col: [0.0, 0.01, 0.03, 0.16] });
        }
        fr.draws.push(Draw::Rect { p0: [x0, y0], p1: [x1, y1], col: [0.01, 0.03, 0.07, 0.95] });
        fr.draws.push(Draw::Rect { p0: [x0, y0], p1: [x1, y0 + line], col: [0.45, 0.75, 1.0, 0.65] });
        fr.draws.push(Draw::Rect { p0: [x0, y1 - line], p1: [x1, y1], col: [0.45, 0.75, 1.0, 0.35] });
        let tick = h * 0.014;
        for x in [x0, x1 - line * 2.0] {
            fr.draws.push(Draw::Rect { p0: [x, y0], p1: [x + line * 2.0, y0 + tick], col: blue });
            fr.draws.push(Draw::Rect { p0: [x, y1 - tick], p1: [x + line * 2.0, y1], col: [0.45, 0.75, 1.0, 0.6] });
        }
    };
    if let Some(note) = nv.busy {
        let a = if nv.blink { 1.0 } else { 0.55 };
        data.draw_text_px(fr, note, [cx, h * 0.48], h * 0.028, 1, [0.62, 0.78, 0.95, a]);
        return;
    }
    if let Some((game, name, sel)) = &nv.ask {
        // CONTINUE?: the Spartan and the name to check, YES / NO on blue bars as the title menu's.
        let (x0, x1, y0, y1) = (cx - h * 0.42, cx + h * 0.42, h * 0.3, h * 0.7);
        panel(fr, x0, y0, x1, y1);
        data.draw_text_px(fr, "CONTINUE?", [cx, y0 + h * 0.04], h * 0.045, 1, blue);
        fr.draws.push(Draw::Rect { p0: [cx - h * 0.2, y0 + h * 0.105], p1: [cx + h * 0.2, y0 + h * 0.105 + line], col: [0.45, 0.75, 1.0, 0.5] });
        data.draw_text_px(fr, game, [cx, y0 + h * 0.135], h * 0.026, 1, dim_blue);
        let shown = format!("NAME:  {name}");
        data.draw_text_px(fr, &shown, [cx, y0 + h * 0.18], h * 0.032, 1, [1.0, 1.0, 1.0, 1.0]);
        let (step, ip) = (h * 0.06, h * 0.032);
        let inset = h * 0.1;
        for (i, label) in ["YES", "NO"].iter().enumerate() {
            let y = y0 + h * 0.255 + step * i as f32;
            let chosen = i == *sel;
            if chosen {
                let (b0, b1) = (y - ip * 0.4, y + ip * 1.4);
                fr.draws.push(Draw::Rect { p0: [x0 + inset, b0], p1: [x1 - inset, b1], col: [0.18, 0.42, 0.78, 0.6] });
                fr.draws.push(Draw::Rect { p0: [x0 + inset, b0], p1: [x0 + inset + (h * 0.005).max(3.0), b1], col: blue });
                fr.draws.push(Draw::Rect { p0: [x1 - inset - (h * 0.005).max(3.0), b0], p1: [x1 - inset, b1], col: blue });
            }
            let col = if chosen { [1.0, 1.0, 1.0, 1.0] } else { [0.62, 0.78, 0.95, 0.9] };
            data.draw_text_px(fr, label, [cx, y], ip, 1, col);
        }
        data.draw_text_px(fr, "ENTER / A  SELECT        ESC / B  BACK", [cx, y1 + h * 0.05], h * 0.02, 1, [0.62, 0.78, 0.95, 0.75]);
        return;
    }
    if let Some((name, game)) = &nv.name {
        // The NAME: pop-up, the chosen Spartan over it.
        let (x0, x1, y0, y1) = (cx - h * 0.42, cx + h * 0.42, h * 0.36, h * 0.62);
        panel(fr, x0, y0, x1, y1);
        data.draw_text_px(fr, game, [cx, y0 + h * 0.035], h * 0.024, 1, dim_blue);
        let (lx, ly, ip) = (x0 + h * 0.05, h * 0.47, h * 0.034);
        data.draw_text_px(fr, "NAME:", [lx, ly], ip, 0, blue);
        // The field: a dark box with a lit underline, the text, a blinking caret.
        let (fx0, fx1, fy0, fy1) = (lx + h * 0.15, x1 - h * 0.05, ly - ip * 0.35, ly + ip * 1.35);
        fr.draws.push(Draw::Rect { p0: [fx0, fy0], p1: [fx1, fy1], col: [0.0, 0.0, 0.0, 0.6] });
        fr.draws.push(Draw::Rect { p0: [fx0, fy1 - line], p1: [fx1, fy1], col: [0.45, 0.75, 1.0, 0.8] });
        let shown = if nv.blink { format!("{name}_") } else { format!("{name} ") };
        data.draw_text_px(fr, &shown, [fx0 + h * 0.015, ly], ip, 0, [1.0, 1.0, 1.0, 1.0]);
        data.draw_text_px(fr, "TYPE YOUR NAME, THEN PRESS ENTER", [cx, y1 - h * 0.05], h * 0.02, 1, [0.62, 0.78, 0.95, 0.75]);
        return;
    }
    // CHOOSE YOUR SPARTAN.
    data.draw_text_px(fr, "CHOOSE YOUR SPARTAN", [cx, h * 0.12], h * 0.045, 1, blue);
    fr.draws.push(Draw::Rect { p0: [cx - h * 0.3, h * 0.185], p1: [cx + h * 0.3, h * 0.185 + line], col: [0.45, 0.75, 1.0, 0.5] });
    let n = nv.rows.len().max(1);
    let (step, ip) = (h * 0.07, h * 0.032);
    let (x0, x1) = (cx - h * 0.55, cx + h * 0.55);
    let (y0, y1) = (h * 0.24, h * 0.24 + step * n as f32 + h * 0.04);
    panel(fr, x0, y0, x1, y1);
    let inset = h * 0.025;
    for (i, (game, guns, ok)) in nv.rows.iter().enumerate() {
        let y = y0 + h * 0.03 + step * i as f32;
        let chosen = i == nv.selected;
        if chosen {
            let (b0, b1) = (y - ip * 0.3, y + step - ip * 0.6);
            fr.draws.push(Draw::Rect { p0: [x0 + inset, b0], p1: [x1 - inset, b1], col: [0.18, 0.42, 0.78, 0.6] });
            fr.draws.push(Draw::Rect { p0: [x0 + inset, b0], p1: [x0 + inset + (h * 0.005).max(3.0), b1], col: blue });
            fr.draws.push(Draw::Rect { p0: [x1 - inset - (h * 0.005).max(3.0), b0], p1: [x1 - inset, b1], col: blue });
        }
        let a = if *ok { 1.0 } else { 0.35 };
        let col = if chosen { [1.0, 1.0, 1.0, a] } else { [0.62, 0.78, 0.95, 0.9 * a] };
        // The game's name only (user, 2026-11-21: "can we remove the text that tells the player what
        // guns they get with each spartan"); a game not set up in Setup says so.
        let _ = guns;
        if *ok {
            data.draw_text_px(fr, game, [cx, y + ip * 0.25], ip, 1, col);
        } else {
            data.draw_text_px(fr, game, [cx, y], ip, 1, col);
            data.draw_text_px(fr, "NOT SET UP", [cx, y + ip * 1.15], ip * 0.55, 1, [0.45, 0.75, 1.0, 0.6]);
        }
    }
    data.draw_text_px(fr, "ENTER / A  SELECT        ESC / B  BACK", [cx, y1 + h * 0.05], h * 0.02, 1, [0.62, 0.78, 0.95, 0.75]);
}

/// A Halo loading screen (loadscreen.rs): the picture over the whole screen (cropped to fit), darker
/// towards the bottom, the quote in white with its speaker in Halo blue under it, the game's name at the
/// bottom left and a LOADING mark with three lit squares at the bottom right.
fn load_screen_frame(data: &hud2::HudData, fr: &mut hud2::Frame, lv: &loadscreen::LoadView, slot: u64, w: f32, h: f32) {
    use hud2::Draw;
    static FONT_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !FONT_LOGGED.swap(true, Ordering::Relaxed) {
        let missing: String = (32u8..127).filter(|c| !data.has_glyph(*c)).map(|c| c as char).collect();
        log(&format!("LOADSCREEN: the HUD font lacks {missing:?}"));
    }
    let a = lv.alpha.clamp(0.0, 1.0);
    fr.draws.push(Draw::Rect { p0: [0.0, 0.0], p1: [w, h], col: [0.0, 0.0, 0.0, a] });
    let ia = lv.picture.w as f32 / lv.picture.h.max(1) as f32;
    let sa = w / h.max(1.0);
    let (uv0, uv1) = if sa > ia {
        let f = ia / sa;
        ([0.0, 0.5 - f * 0.5], [1.0, 0.5 + f * 0.5])
    } else {
        let f = sa / ia;
        ([0.5 - f * 0.5, 0.0], [0.5 + f * 0.5, 1.0])
    };
    fr.draws.push(Draw::Image { slot, p0: [0.0, 0.0], p1: [w, h], uv0, uv1, col: [1.0, 1.0, 1.0, a] });
    // Darker towards the bottom.
    let bands = 16;
    let (g0, g1) = (h * 0.6, h);
    for i in 0..bands {
        let t = (i as f32 + 0.5) / bands as f32;
        let y0 = g0 + (g1 - g0) * i as f32 / bands as f32;
        let y1 = g0 + (g1 - g0) * (i + 1) as f32 / bands as f32;
        fr.draws.push(Draw::Rect { p0: [0.0, y0], p1: [w, y1], col: [0.0, 0.01, 0.03, 0.82 * t * a] });
    }
    let cx = w * 0.5;
    let blue = [0.45, 0.75, 1.0, a];
    if let Some((speaker, text)) = &lv.quote {
        let lower = data.has_glyph(b'a');
        let text = if lower { text.clone() } else { text.to_uppercase() };
        let text = if data.has_glyph(b'"') { format!("\"{text}\"") } else { text };
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        for word in text.split_whitespace() {
            if !cur.is_empty() && cur.len() + word.len() + 1 > 58 {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        let qp = h * 0.032;
        let step = qp * 1.35;
        let y0 = h * 0.80 - (lines.len() as f32 - 1.0) * step;
        for (i, l) in lines.iter().enumerate() {
            data.draw_text_px(fr, l, [cx, y0 + i as f32 * step], qp, 1, [1.0, 1.0, 1.0, 0.96 * a]);
        }
        data.draw_text_px(fr, &speaker.to_uppercase(), [cx, h * 0.80 + qp * 1.7], h * 0.024, 1, blue);
    }
    data.draw_text_px(fr, lv.game, [w * 0.035, h * 0.935], h * 0.02, 0, [0.62, 0.78, 0.95, 0.8 * a]);
    // LOADING and three squares lighting in turn.
    let sq = h * 0.011;
    let gap = sq * 0.8;
    let right = w * 0.965;
    let lit = ((lv.t * 3.0) as usize) % 3;
    for k in 0..3 {
        let x1 = right - (2 - k) as f32 * (sq + gap);
        let on = k == lit;
        let col = if on { blue } else { [0.25, 0.4, 0.6, 0.6 * a] };
        fr.draws.push(Draw::Rect { p0: [x1 - sq, h * 0.938], p1: [x1, h * 0.938 + sq], col });
    }
    data.draw_text_px(fr, "LOADING", [right - 3.0 * (sq + gap) - gap, h * 0.935], h * 0.02, 2, [0.62, 0.78, 0.95, 0.85 * a]);
}

/// The vehicle menu (warthog.rs): a row of cards low in the middle of the screen, each vehicle's
/// name and its game, the chosen one lit in Halo blue; greyed when its game isn't set up (or it's
/// the one being ridden); the buttons under them. The game goes on around it.
fn vehicle_menu_frame(data: &hud2::HudData, fr: &mut hud2::Frame, mv: &warthog::MenuView, w: f32, h: f32) {
    use hud2::Draw;
    let a = mv.alpha.clamp(0.0, 1.0);
    let n = mv.items.len().max(1) as f32;
    let (cw, ch, gap) = (w * 0.125, h * 0.115, w * 0.01);
    let total = n * cw + (n - 1.0) * gap;
    let (x0, y0) = (w * 0.5 - total * 0.5, h * 0.66);
    let line = (h * 0.002).max(1.0);
    // A dark band behind the row.
    fr.draws.push(Draw::Rect { p0: [x0 - gap * 2.0, y0 - h * 0.07], p1: [x0 + total + gap * 2.0, y0 + ch + h * 0.075], col: [0.0, 0.01, 0.03, 0.62 * a] });
    data.draw_text_px(fr, "CALL A VEHICLE", [w * 0.5, y0 - h * 0.055], h * 0.03, 1, [0.85, 0.92, 1.0, a]);
    for (i, it) in mv.items.iter().enumerate() {
        let x = x0 + i as f32 * (cw + gap);
        let chosen = i == mv.selected;
        if chosen {
            fr.draws.push(Draw::Rect { p0: [x - line * 2.0, y0 - line * 2.0], p1: [x + cw + line * 2.0, y0 + ch + line * 2.0], col: [0.45, 0.75, 1.0, a] });
        }
        let fill = if chosen { [0.16, 0.38, 0.72, 0.95 * a] } else { [0.02, 0.05, 0.11, 0.92 * a] };
        fr.draws.push(Draw::Rect { p0: [x, y0], p1: [x + cw, y0 + ch], col: fill });
        let text = if !it.enabled { [0.42, 0.48, 0.56, 0.75 * a] } else if chosen { [1.0, 1.0, 1.0, a] } else { [0.62, 0.78, 0.95, 0.95 * a] };
        let cx = x + cw * 0.5;
        data.draw_text_px(fr, &it.title.to_uppercase(), [cx, y0 + ch * 0.2], h * 0.03, 1, text);
        if !it.game.is_empty() {
            data.draw_text_px(fr, &it.game.to_uppercase(), [cx, y0 + ch * 0.55], h * 0.0155, 1, [text[0], text[1], text[2], text[3] * 0.85]);
        }
        if let Some(note) = it.note {
            data.draw_text_px(fr, note, [cx, y0 + ch * 0.76], h * 0.0145, 1, [1.0, 0.8, 0.35, 0.9 * a]);
        }
    }
    data.draw_text_px(fr, "LEFT / RIGHT  CHOOSE        A  CALL        B  CLOSE", [w * 0.5, y0 + ch + h * 0.03], h * 0.019, 1, [0.62, 0.78, 0.95, 0.8 * a]);
}

/// Halo 3's medals (medals.rs) in a row low on the left, above the motion sensor, newest on the
/// right, each popping in and fading out.
/// Halo's ally marker over each co-op partner (invaders.rs allies): a green arrow pointing down at
/// them and their name above it, seen through walls, a little smaller far away.
fn allies_frame(data: &hud2::HudData, fr: &mut hud2::Frame, cam: &combat::CamSnap, w: f32, h: f32) {
    const GREEN: [f32; 4] = [0.35, 1.0, 0.35, 0.9];
    for (head, name) in invaders::allies() {
        let Some((sp, depth)) = combat::project(cam, head, w, h) else { continue };
        let k = (12.0 / depth.max(1.0)).clamp(0.55, 1.0) * (h / 1080.0);
        // The arrow: rows narrowing to its point.
        let (aw, ah) = (22.0 * k, 16.0 * k);
        let rows = 8;
        for i in 0..rows {
            let t0 = i as f32 / rows as f32;
            let half = aw * 0.5 * (1.0 - t0);
            let y0 = sp[1] - ah + ah * t0;
            fr.draws.push(hud2::Draw::Rect { p0: [sp[0] - half, y0], p1: [sp[0] + half, y0 + ah / rows as f32 + 0.5], col: GREEN });
        }
        if !name.is_empty() {
            data.draw_text_px(fr, &name, [sp[0], sp[1] - ah - 22.0 * k], 15.0 * k, 1, [0.55, 1.0, 0.55, 0.95]);
        }
    }
}

/// The armor ability (abilities.rs), always shown: low on the left above the medals, its name, its
/// game and its energy bar (Halo blue; white while on; orange when there isn't enough to start it, a
/// red flash on a refused press). Just after a change, the neighbours' names above it.
fn abilities_frame(data: &hud2::HudData, fr: &mut hud2::Frame, w: f32, h: f32) {
    use hud2::Draw;
    let Some(v) = abilities::view() else { return };
    let (x0, y0) = (w * 0.04, h * 0.565);
    let (bw, bh) = (w * 0.15, h * 0.075);
    fr.draws.push(Draw::Rect { p0: [x0, y0], p1: [x0 + bw, y0 + bh], col: [0.0, 0.02, 0.05, 0.45] });
    let blue = [0.55, 0.82, 1.0, 0.95];
    let pad = w * 0.006;
    data.draw_text_px(fr, &v.name.to_uppercase(), [x0 + pad, y0 + bh * 0.12], h * 0.024, 0, if v.on { [1.0, 1.0, 1.0, 1.0] } else { blue });
    data.draw_text_px(fr, &format!("{}/{}", v.index.0, v.index.1), [x0 + pad, y0 + bh * 0.47], h * 0.0125, 0, [0.55, 0.7, 0.85, 0.8]);
    // The energy bar.
    let (by0, by1) = (y0 + bh * 0.74, y0 + bh * 0.88);
    let (bx0, bx1) = (x0 + pad, x0 + bw - pad);
    fr.draws.push(Draw::Rect { p0: [bx0, by0], p1: [bx1, by1], col: [0.1, 0.16, 0.22, 0.8] });
    let fill = if v.refused > 0.0 {
        [1.0, 0.25 + 0.4 * (1.0 - v.refused), 0.2, 0.95]
    } else if v.on {
        [1.0, 1.0, 1.0, 0.95]
    } else if !v.ready {
        [1.0, 0.6, 0.2, 0.9]
    } else {
        [0.45, 0.75, 1.0, 0.95]
    };
    fr.draws.push(Draw::Rect { p0: [bx0, by0], p1: [bx0 + (bx1 - bx0) * v.energy.clamp(0.0, 1.0), by1], col: fill });
    // Halo 3 equipment: the item carried (RB uses it first), or the one running with its time left.
    let gold = [1.0, 0.8, 0.35, 0.95];
    if let Some(name) = v.item {
        data.draw_text_px(fr, &format!("{}  RB", name.to_uppercase()), [x0 + pad, y0 + bh + h * 0.008], h * 0.016, 0, gold);
    } else if let Some((name, left)) = v.item_on {
        data.draw_text_px(fr, &format!("{}  {:.0}", name.to_uppercase(), left.max(0.0).ceil()), [x0 + pad, y0 + bh + h * 0.008], h * 0.016, 0, gold);
    }
    if let Some((prev, next, a)) = v.prev_next {
        let y = y0 - h * 0.026;
        data.draw_text_px(fr, &format!("< {}", prev.to_uppercase()), [x0, y], h * 0.014, 0, [0.62, 0.78, 0.95, 0.8 * a]);
        data.draw_text_px(fr, &format!("{} >", next.to_uppercase()), [x0 + bw, y], h * 0.014, 2, [0.62, 0.78, 0.95, 0.8 * a]);
    }
}

fn medals_frame(data: &hud2::HudData, fr: &mut hud2::Frame, w: f32, h: f32) {
    use hud2::{Draw, Shade};
    let size = h * 0.068;
    let (x0, y) = (w * 0.04, h * 0.66);
    for (i, (name, scale, alpha)) in medals::visible().into_iter().enumerate() {
        let Some(img) = data.medals.get(name) else { continue };
        let slot = hud2::hash(("medal", img.as_str()));
        fr.shades.push(Shade { slot, key: slot, img: img.clone(), shader: Some("@raw".to_string()), regs: [[0.0; 4]; 9] });
        let c = [x0 + (i as f32 + 0.5) * size * 1.12, y + size * 0.5];
        let half = size * 0.5 * scale;
        fr.draws.push(Draw::Image { slot, p0: [c[0] - half, c[1] - half], p1: [c[0] + half, c[1] + half], uv0: [0.0, 0.0], uv1: [1.0, 1.0], col: [1.0, 1.0, 1.0, alpha] });
    }
}

/// TERMINAL ACTIVATED (terminal.rs banner): Elden Ring's grace-found banner as the mod draws it, a
/// dark band across the middle of the screen, soft at its edges, the words in the blue the game's
/// text had (#4FB4FF), at opacity `a`.
fn banner_frame(data: &hud2::HudData, fr: &mut hud2::Frame, a: f32, w: f32, h: f32) {
    use hud2::Draw;
    let (cy, half) = (h * 0.5, h * 0.06);
    // The band: solid over its middle half, fading out towards its top and bottom edges.
    let slices = 12;
    for i in 0..slices {
        // From the band's top edge to its middle, each slice darker; mirrored below.
        let t0 = i as f32 / slices as f32;
        let t1 = (i + 1) as f32 / slices as f32;
        let alpha = 0.55 * a * ((t0 + t1) * 0.5 * 2.0).min(1.0);
        let (ya, yb) = (cy - half + half * t0, cy - half + half * t1);
        fr.draws.push(Draw::Rect { p0: [0.0, ya], p1: [w, yb], col: [0.0, 0.0, 0.0, alpha] });
        let (yc, yd) = (cy + half - half * t1, cy + half - half * t0);
        fr.draws.push(Draw::Rect { p0: [0.0, yc], p1: [w, yd], col: [0.0, 0.0, 0.0, alpha] });
    }
    let px = h * 0.045;
    data.draw_text_px(fr, terminal::BANNER_TEXT, [w * 0.5, cy - px * 0.5], px, 1, [0.31, 0.71, 1.0, a]);
}

fn rest_menu_frame(data: &hud2::HudData, fr: &mut hud2::Frame, mv: &restmenu::MenuView, w: f32, h: f32) {
    use hud2::Draw;
    if mv.cover > 0.0 {
        fr.draws.push(Draw::Rect { p0: [0.0, 0.0], p1: [w, h], col: [0.0, 0.01, 0.03, mv.cover.clamp(0.0, 1.0)] });
    }
    if !mv.menu {
        return;
    }
    let blue = [0.45, 0.75, 1.0, 1.0];
    let cx = w * 0.5;
    // Title, with a rule under it.
    let tp = h * 0.052;
    data.draw_text_px(fr, &mv.title, [cx, h * 0.11], tp, 1, blue);
    let rule_w = w * 0.30;
    fr.draws.push(Draw::Rect { p0: [cx - rule_w, h * 0.11 + tp * 1.35], p1: [cx + rule_w, h * 0.11 + tp * 1.35 + (h * 0.002).max(1.0)], col: [0.45, 0.75, 1.0, 0.7] });
    // Options.
    let ip = h * 0.034;
    let step = h * 0.068;
    let top = h * 0.5 - step * (mv.items.len() as f32 - 1.0) * 0.5;
    let bar_w = w * 0.20;
    for (i, item) in mv.items.iter().enumerate() {
        let y = top + step * i as f32;
        let chosen = i == mv.selected;
        if chosen {
            fr.draws.push(Draw::Rect { p0: [cx - bar_w, y - ip * 0.35], p1: [cx + bar_w, y + ip * 1.35], col: [0.20, 0.45, 0.80, 0.55] });
            fr.draws.push(Draw::Rect { p0: [cx - bar_w, y - ip * 0.35], p1: [cx - bar_w + (h * 0.004).max(2.0), y + ip * 1.35], col: blue });
        }
        let col = if chosen { [1.0, 1.0, 1.0, 1.0] } else { [0.62, 0.78, 0.95, 0.85] };
        data.draw_text_px(fr, &item.to_uppercase(), [cx, y], ip, 1, col);
    }
    // A quote's subtitle, wrapped.
    if let Some(q) = &mv.quote {
        let qp = h * 0.028;
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        for word in q.split_whitespace() {
            if !cur.is_empty() && cur.len() + word.len() + 1 > 64 {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        let y0 = h * 0.80 - (lines.len() as f32 - 1.0) * qp * 1.3;
        for (i, l) in lines.iter().enumerate() {
            data.draw_text_px(fr, l, [cx, y0 + i as f32 * qp * 1.3], qp, 1, [1.0, 1.0, 1.0, 0.95]);
        }
    }
    data.draw_text_px(fr, "A  SELECT        B  BACK", [cx, h * 0.92], h * 0.022, 1, [0.62, 0.78, 0.95, 0.75]);
}

impl ImguiRenderLoop for HaloHud {
    fn before_render<'a>(&'a mut self, ctx: &mut imgui::Context, rc: &'a mut dyn hudhook::RenderContext) {
        let _p = prof::span("hud_prepare");
        self.drawing = false;
        viewmodel::set_visible(false);
        viewmodel::set_world_visible(false);
        if !HUD_ENABLED.load(Ordering::Relaxed) {
            hud_state(1);
            return;
        }
        if !self.load_tried {
            self.load_tried = true;
            match hud2::load() {
                Ok(d) => self.data = Some(d),
                Err(e) => log(&format!("HUD: could not load the Halo 2 HUD ({e}); run H2Convert runtime.")),
            }
        }
        if let Ok(s) = SHIELD.try_lock() {
            self.shield = Some((s.value, s.max, s.body, s.body_max, s.in_world));
        }
        // A terminal sequence's cuts through black (terminal.rs).
        if let Some(a) = terminal::cover() {
            // Chief's sequence keeps drawing under the black (the renderer measures his eyes there).
            viewmodel::set_world_visible(true);
            let [w, h] = ctx.io().display_size;
            let mut fr = hud2::Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
            fr.draws.push(hud2::Draw::Rect { p0: [0.0, 0.0], p1: [w, h], col: [0.0, 0.0, 0.0, a] });
            self.frame = Some(fr);
            self.world = None;
            self.pickups = None;
            self.bolts = None;
            self.drawing = true;
            return;
        }
        // A Halo loading screen over Elden Ring's (loadscreen.rs).
        if let (Some(lv), Some(data)) = (loadscreen::view(), self.data.as_ref()) {
            let [w, h] = ctx.io().display_size;
            let slot = hud2::hash("loadscreen");
            let key = hud2::hash(&lv.picture.name);
            if !self.slots.get(&slot).is_some_and(|(_, k)| *k == key) {
                let p = &lv.picture;
                match self.slots.get(&slot).map(|(t, _)| *t) {
                    Some(tex) => {
                        if rc.replace_texture(tex, &p.px, p.w, p.h).is_ok() {
                            self.slots.insert(slot, (tex, key));
                        }
                    }
                    None => match rc.load_texture(&p.px, p.w, p.h) {
                        Ok(tex) => {
                            self.slots.insert(slot, (tex, key));
                        }
                        Err(e) => log(&format!("LOADSCREEN: texture upload failed: {e:?}")),
                    },
                }
            }
            let mut fr = hud2::Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
            load_screen_frame(data, &mut fr, &lv, slot, w, h);
            for s in &fr.shades {
                let shader = s.shader.as_deref().map(|n| (n, s.regs));
                Self::ensure_slot(&mut self.slots, rc, data, s.slot, s.key, &s.img, shader);
            }
            self.frame = Some(fr);
            self.world = None;
            self.pickups = None;
            self.bolts = None;
            self.drawing = true;
            return;
        }
        // New Game: the Spartan pick and the NAME: pop-up over Elden Ring's character creation
        // (newgame.rs), before there is a world.
        newgame::tick();
        if let (Some(nv), Some(data)) = (newgame::view(), self.data.as_ref()) {
            let [w, h] = ctx.io().display_size;
            let mut fr = hud2::Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
            new_game_frame(data, &mut fr, &nv, w, h);
            for s in &fr.shades {
                let shader = s.shader.as_deref().map(|n| (n, s.regs));
                Self::ensure_slot(&mut self.slots, rc, data, s.slot, s.key, &s.img, shader);
            }
            self.frame = Some(fr);
            self.world = None;
            self.pickups = None;
            self.bolts = None;
            self.drawing = true;
            return;
        }
        // The title screen's menu in Halo's style (titlemenu.rs), before there is a world.
        if let (Some(tv), Some(data)) = (titlemenu::view(), self.data.as_ref()) {
            let [w, h] = ctx.io().display_size;
            let mut fr = hud2::Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
            title_menu_frame(data, &mut fr, &tv, w, h);
            for s in &fr.shades {
                let shader = s.shader.as_deref().map(|n| (n, s.regs));
                Self::ensure_slot(&mut self.slots, rc, data, s.slot, s.key, &s.img, shader);
            }
            self.frame = Some(fr);
            self.world = None;
            self.pickups = None;
            self.bolts = None;
            self.drawing = true;
            return;
        }
        let Some((value, max, body, body_max, in_world)) = self.shield else {
            hud_state(3);
            return;
        };
        if let Some(a) = weapons::snapshot() {
            self.ammo = Some(a);
        }
        if let Some(wv) = combat::world_view() {
            self.world = Some(wv);
        }
        if let Some(list) = pickups::markers() {
            self.pickups = Some(list);
        }
        if let Some(b) = combat::bolt_markers() {
            self.bolts = Some(b);
        }
        if let Some(b) = combat::blips() {
            self.blips = Some(b);
        }
        if !in_world || max <= 0.0 {
            hud_state(2);
            return;
        }
        let Some(data) = self.data.as_ref() else { return };
        hud_state(0);
        self.drawing = true;
        // Chief's arms and gun: in normal gameplay, hidden while zoomed (Halo 2 hides them behind scopes).
        // Cutscenes: none of it (user, 2026-11-07: "when cutscenes start i want the weapons to
        // disappear for the cutscenes").
        let cutscene = cutscene::playing();
        viewmodel::set_visible(input::in_gameplay() && !cutscene && !eldenhud::transition() && !warthog::active() && !death::active() && !sync::active() && !terminal::active() && !abilities::third_person() && !restmenu::open() && self.ammo.as_ref().map_or(true, |a| a.zoom == 0));
        // Pickups, thrown grenades and rockets as Halo 2 models (also while zoomed), and Chief's
        // body while the death camera shows it.
        viewmodel::set_world_visible(
            ((input::in_gameplay() && !cutscene) || death::active() || (movement::resting_at_grace() && !eldenhud::full_menu_open()))
                && !restmenu::fading(),
        );
        // The Halo pause menu over Elden Ring's (pausemenu.rs).
        if let Some(pv) = pausemenu::view() {
            let [w, h] = ctx.io().display_size;
            let mut fr = hud2::Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
            pause_menu_frame(data, &mut fr, &pv, w, h);
            for s in &fr.shades {
                let shader = s.shader.as_deref().map(|n| (n, s.regs));
                Self::ensure_slot(&mut self.slots, rc, data, s.slot, s.key, &s.img, shader);
            }
            self.frame = Some(fr);
            self.world = None;
            self.pickups = None;
            self.bolts = None;
            return;
        }
        // The terminal's rest menu (restmenu.rs) in place of the HUD.
        // (Not over Elden Ring's pause / system menus: it was drawn over the quit dialog.)
        if let Some(mv) = restmenu::view().filter(|_| !eldenhud::full_menu_open()) {
            let [w, h] = ctx.io().display_size;
            let mut fr = hud2::Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
            rest_menu_frame(data, &mut fr, &mv, w, h);
            for s in &fr.shades {
                let shader = s.shader.as_deref().map(|n| (n, s.regs));
                Self::ensure_slot(&mut self.slots, rc, data, s.slot, s.key, &s.img, shader);
            }
            self.frame = Some(fr);
            self.world = None;
            self.pickups = None;
            self.bolts = None;
            return;
        }
        // Dead: Halo 2's HUD goes away with Chief; Reach hides it during an assassination. Elden
        // Ring's full-screen menus (pause, map, system / quit) hide it too (user, 2026-11-13: "yes
        // hide it", the HUD drawn over the quit dialog).
        if death::active() || sync::active() || terminal::active() || cutscene || eldenhud::full_menu_open() || eldenhud::transition() {
            // TERMINAL ACTIVATED still shows at the terminal (on its own, without the HUD).
            if let Some(a) = terminal::banner().filter(|_| terminal::active() && !cutscene && !eldenhud::full_menu_open()) {
                let [w, h] = ctx.io().display_size;
                let mut fr = hud2::Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
                banner_frame(data, &mut fr, a, w, h);
                self.frame = Some(fr);
                self.world = None;
                self.pickups = None;
                self.bolts = None;
                return;
            }
            self.drawing = false;
            return;
        }

        let [w, h] = ctx.io().display_size;
        let now = Instant::now();
        let frac = (value / max).clamp(0.0, 1.0);
        if frac + 0.001 < self.last_shield {
            self.flash_at = Some(now);
        }
        self.last_shield = frac;
        if frac <= 0.0 {
            self.empty_since.get_or_insert(now);
        } else {
            self.empty_since = None;
        }
        let flash = self.flash_at.map_or(0.0, |t| (1.0 - now.duration_since(t).as_secs_f32() / SHIELD_FLASH_SECS).clamp(0.0, 1.0));

        let crosshair_y = match &self.world {
            Some(wv) => h * 0.5 * (1.0 + combat::crosshair_ndc(&wv.cam)),
            None => h * 0.5,
        };
        let mut prompts = Vec::new();
        if let Some(wi) = pickups::prompt_weapon() {
            prompts.push(format!("Hold X to pick up the {}", weapons::def(wi).name));
        }
        if let Some(wi) = pickups::prompt_dual() {
            prompts.push(format!("Hold Y to dual wield the {}", weapons::def(wi).name));
        }
        if let Some(m) = warthog::message() {
            prompts.push(m);
        }
        if assassinate::ready() {
            prompts.push("Hold B to assassinate".to_string());
        }
        if let Some(m) = terminal::prompt() {
            prompts.push(m.to_string());
        }
        if let Some(m) = ladder::fog_gate_prompt() {
            prompts.push(m.to_string());
        }
        if let Some(m) = lever::prompt() {
            prompts.push(m.to_string());
        }
        if let Some(m) = tester::message() {
            prompts.push(m);
        }
        let st = hud2::HudState {
            w,
            h,
            time: self.started.elapsed().as_secs_f32(),
            shield: frac,
            shield_shown: frac,
            shield_flash: flash,
            body: if body_max > 0.0 { (body / body_max).clamp(0.0, 1.0) } else { 1.0 },
            depleted_for: self.empty_since.map(|t| now.duration_since(t).as_secs_f32()),
            right: self.ammo.as_ref().map(|a| Self::hud_gun(&a.right)),
            left: self.ammo.as_ref().and_then(|a| a.left.as_ref().map(Self::hud_gun)),
            back: self.ammo.as_ref().and_then(|a| a.back.as_ref().map(Self::hud_gun)),
            frag: self.ammo.map_or(0, |a| a.frag),
            plasma: self.ammo.map_or(0, |a| a.plasma),
            grenade_sel: self.ammo.map_or(1, |a| a.grenade_sel),
            zoom: self.ammo.map_or(0, |a| a.zoom),
            red: combat::RETICLE_RED.load(Ordering::Relaxed),
            head: combat::RETICLE_HEAD.load(Ordering::Relaxed),
            crosshair_y,
            // Heading from the camera's forward vector (+z north, +x east).
            yaw: self.world.as_ref().map_or(0.0, |wv| (wv.cam.fwd[0].atan2(wv.cam.fwd[2]) / std::f32::consts::TAU).rem_euclid(1.0)),
            blips: self.blips.as_ref().map_or(Vec::new(), |b| b.iter().map(|b| (b.right, b.fwd, b.hostile)).collect()),
            prompts,
            bosses: bossbar::bars(),
        };
        let mut frame = data.evaluate(&st);
        if let Some(a) = terminal::banner() {
            banner_frame(data, &mut frame, a, w, h);
        }
        medals_frame(data, &mut frame, w, h);
        abilities_frame(data, &mut frame, w, h);
        if let Some(wv) = &self.world {
            allies_frame(data, &mut frame, &wv.cam, w, h);
        }
        // The vehicle menu (warthog.rs) over the HUD.
        if let Some(mv) = warthog::menu_view() {
            vehicle_menu_frame(data, &mut frame, &mv, w, h);
        }
        for s in &frame.shades {
            let shader = s.shader.as_deref().map(|n| (n, s.regs));
            Self::ensure_slot(&mut self.slots, rc, data, s.slot, s.key, &s.img, shader);
        }
        // Halo CE's HUD art blends premultiplied (its colour adds; hudce.rs).
        for slot in &frame.premul {
            if let Some((tex, _)) = self.slots.get(slot) {
                hudhook::set_premultiplied(*tex, true);
            }
        }
        // Pickup icons: each weapon's holstered-weapon sprite, shaded like the HUD.
        if let Some(list) = &self.pickups {
            for p in list {
                let pickups::Kind::Weapon { weapon, .. } = p.kind else { continue };
                if self.icons.contains_key(&weapon) {
                    continue;
                }
                if let Some((img, shader)) = data.weapon_icon(weapon) {
                    if let (Some(regs), Some(i)) = (data.shade_for(&shader), data.images.get(&img)) {
                        let slot = weapon as u64 | (1 << 60);
                        let (iw, ih) = (i.w as f32, i.h as f32);
                        Self::ensure_slot(&mut self.slots, rc, data, slot, slot, &img, Some((&shader, regs)));
                        self.icons.insert(weapon, (slot, iw, ih));
                    }
                }
            }
        }
        self.frame = Some(frame);
    }

    fn render(&mut self, ui: &mut imgui::Ui) {
        let _p = prof::span("hud");
        if !RENDER_SEEN.swap(true, Ordering::Relaxed) {
            log("HUD: render loop is being called (DX12 hook is active).");
        }
        if !self.drawing {
            return;
        }
        let [w, h] = ui.io().display_size;
        let t = ui.time() as f32;
        let dl = ui.get_background_draw_list();
        let u = (h / 1080.0).max(0.5);

        // ---- World markers: stand-ins where no Halo 2 model is drawn ----
        let models = viewmodel::world_models_active();
        // Explosions as Halo 2 particle effects (drawn by the viewmodel pass) instead of discs.
        let effects = viewmodel::effects_active();
        if let Some(wv) = &self.world {
            for g in wv.grenades.iter().filter(|_| !models) {
                let Some((sp, depth)) = combat::project(&wv.cam, g.pos, w, h) else { continue };
                let r = (0.09 / depth * h).clamp(2.5, 16.0);
                if g.plasma {
                    let glow = 0.6 + 0.4 * ((t + g.age) * 12.0).sin().abs();
                    dl.add_circle(sp, r * 2.2, [0.30, 0.55, 1.0, 0.25 * glow]).filled(true).num_segments(SEG_MID).build();
                    dl.add_circle(sp, r, [0.55, 0.80, 1.0, 0.95]).filled(true).num_segments(SEG_MID).build();
                } else {
                    dl.add_circle(sp, r, [0.20, 0.28, 0.16, 0.95]).filled(true).num_segments(SEG_MID).build();
                }
            }
            for b in wv.blasts.iter().filter(|_| !effects) {
                let Some((sp, depth)) = combat::project(&wv.cam, b.pos, w, h) else { continue };
                let k = (b.age / combat::BLAST_SHOW_SECS).clamp(0.0, 1.0);
                let r = (3.0 / depth * h).clamp(8.0, h * 0.45) * (0.35 + 0.65 * k);
                let core: Col = if b.plasma { [0.55, 0.75, 1.0, 0.55 * (1.0 - k)] } else { [1.0, 0.75, 0.35, 0.55 * (1.0 - k)] };
                dl.add_circle(sp, r, core).filled(true).num_segments(SEG_MID).build();
            }
            if let Some(bolts) = &self.bolts {
                for b in bolts {
                    // Solid projectiles are drawn as models, and ones with Halo 2 contrails or light
                    // volumes in 3D (trails.rs); the rest keep a 2D glow.
                    if b.blast <= 0.0 && (b.fx || (models && matches!(b.look, combat::look::ROCKET | combat::look::SPIKE_GRENADE))) {
                        continue;
                    }
                    let Some((sp, depth)) = combat::project(&wv.cam, b.pos, w, h) else { continue };
                    let (col, size): (Col, f32) = match b.look {
                        combat::look::PLASMA_BLUE => ([0.35, 0.65, 1.0, 0.95], 0.12),
                        combat::look::PLASMA_RED => ([1.0, 0.35, 0.25, 0.95], 0.12),
                        combat::look::PLASMA_GREEN => ([0.45, 1.0, 0.35, 0.95], 0.10),
                        combat::look::CHARGED => ([0.45, 1.0, 0.35, 0.95], 0.35),
                        combat::look::NEEDLE => ([1.0, 0.45, 0.85, 0.95], 0.07),
                        combat::look::ROCKET => ([1.0, 0.75, 0.40, 0.95], 0.15),
                        combat::look::FUEL_ROD => ([0.55, 1.0, 0.30, 0.95], 0.20),
                        combat::look::SPIKE_GRENADE => ([0.85, 0.75, 0.55, 0.95], 0.10),
                        _ => ([1.0, 0.95, 0.7, 0.9], 0.05),
                    };
                    if b.blast > 0.0 {
                        if effects {
                            continue;
                        }
                        let k = (b.age / combat::BLAST_SHOW_SECS).clamp(0.0, 1.0);
                        let r = (b.blast / depth * h * 0.6).clamp(6.0, h * 0.5) * (0.4 + 0.6 * k);
                        dl.add_circle(sp, r, [col[0], col[1], col[2], 0.55 * (1.0 - k)]).filled(true).num_segments(SEG_MID).build();
                        continue;
                    }
                    let r = (size / depth * h).clamp(2.0, 30.0);
                    dl.add_circle(sp, r * 2.0, [col[0], col[1], col[2], 0.25]).filled(true).num_segments(SEG_MID).build();
                    dl.add_circle(sp, r, col).filled(true).num_segments(SEG_MID).build();
                }
            }
            if let Some(list) = self.pickups.as_ref().filter(|_| !models) {
                for p in list {
                    let bob = 0.25 + 0.06 * (p.age * 2.2).sin();
                    let pos = [p.pos[0], p.pos[1] + bob, p.pos[2]];
                    let Some((sp, depth)) = combat::project(&wv.cam, pos, w, h) else { continue };
                    let fade = (1.0 - (depth - 25.0) / 15.0).clamp(0.25, 1.0);
                    match p.kind {
                        pickups::Kind::Weapon { weapon, .. } => {
                            let Some((slot, iw, ih)) = self.icons.get(&weapon) else { continue };
                            let Some((tex, _)) = self.slots.get(slot) else { continue };
                            let k = (2.2 / depth).clamp(0.35, 1.6) * u;
                            let (hw, hh) = (iw * k * 0.5, ih * k * 0.5);
                            dl.add_image(*tex, [sp[0] - hw, sp[1] - hh], [sp[0] + hw, sp[1] + hh]).col([1.0, 1.0, 1.0, fade]).build();
                        }
                        // Halo 3 equipment: a gold dot (the 3D models are the normal look).
                        pickups::Kind::Equipment { .. } => {
                            let r = ((0.7 / depth * h) * 0.14).clamp(3.0, 14.0);
                            dl.add_circle(sp, r, [1.0, 0.78, 0.3, 0.95 * fade]).filled(true).num_segments(SEG_MID).build();
                        }
                        pickups::Kind::Grenades { frag, plasma } => {
                            let r = ((0.7 / depth * h) * 0.12).clamp(3.0, 12.0);
                            let mut x = sp[0] - (frag + plasma) as f32 * r * 1.3;
                            for i in 0..(frag + plasma) {
                                let c: Col = if i < frag { [0.85, 0.90, 0.70, 0.9 * fade] } else { [0.55, 0.80, 1.0, 0.95 * fade] };
                                dl.add_circle([x, sp[1]], r, c).filled(true).num_segments(SEG_MID).build();
                                x += r * 2.6;
                            }
                        }
                    }
                }
            }
        }

        // ---- Chief's HUD ----
        let Some(frame) = &self.frame else { return };
        for d in &frame.draws {
            match d {
                hud2::Draw::Image { slot, p0, p1, uv0, uv1, col } => {
                    if let Some((tex, _)) = self.slots.get(slot) {
                        dl.add_image(*tex, *p0, *p1).uv_min(*uv0).uv_max(*uv1).col(*col).build();
                    }
                }
                hud2::Draw::Rect { p0, p1, col } => {
                    dl.add_rect(*p0, *p1, *col).filled(true).build();
                }
                hud2::Draw::Quad { slot, pts, uvs, col } => {
                    if let Some((tex, _)) = self.slots.get(slot) {
                        dl.add_image_quad(*tex, pts[0], pts[1], pts[2], pts[3])
                            .uv(uvs[0], uvs[1], uvs[2], uvs[3])
                            .col(*col)
                            .build();
                    }
                }
            }
        }
    }
}

hudhook::hudhook!(hudhook::hooks::dx12::ImguiDx12Hooks, HaloHud::new());

// ---------------------------------------------------------------------------
// Startup / probe thread
// ---------------------------------------------------------------------------

fn run() {
    std::panic::set_hook(Box::new(|info| log(&format!("PANIC: {info}"))));
    let stage = stage();
    let name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    log(&format!(
        "---- DLL loaded in {name} (pid {}). Stage {stage} ----",
        std::process::id()
    ));
    if name != "eldenring.exe" {
        log("Not the game process; exiting.");
        return;
    }
    // Before the game creates its Direct3D 12 device: the hooks that copy its depth each frame.
    if stage >= 9 && viewmodel::depth_wanted() {
        depth::install();
    }
    // Development tests: a virtual pad, hooked before the game looks for pads.
    if stage >= 11 {
        input::early_virtual_pad();
    }


    match std::env::current_exe().and_then(std::fs::read) {
        Ok(bytes) => {
            let hash: String = Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect();
            if hash != EXPECTED_SHA256 {
                log(&format!("Exe hash MISMATCH ({hash}). Aborting."));
                return;
            }
            log("Exe hash matches the 1.17.2 build.");
        }
        Err(e) => {
            log(&format!("Could not read exe for hash check: {e}. Aborting."));
            return;
        }
    }

    // The game's exit panics on the mod's tasks; end cleanly instead (shutdown.rs). Exe hash checked
    // above: its addresses are this build's.
    shutdown::install();
    // Development: log the sound files Wwise opens (only with the "wwiselog" settings file).
    wwiselog::install();
    // Elden Ring's own sounds the mod silences (Torrent's) and its YOU DIED banner.
    gamesound::install();

    if stage < 2 {
        log("Stage 1 done: no game memory touched.");
        return;
    }

    match wait_for_system_init(&Program::current(), Duration::from_secs(60)) {
        Ok(()) => log("Game startup signal reached."),
        Err(e) => {
            log(&format!("wait_for_system_init failed: {e:?}. Aborting."));
            return;
        }
    }

    if stage < 3 {
        log("Stage 2 done: startup wait OK, singletons not touched.");
        return;
    }

    // Sound now, not after the wait below: Halo 2's menu music plays on the title screen, which the
    // game shows right away (the engine reads only the game's volume settings).
    if stage >= 9 {
        sound::start();
        menumusic::start();
        // A Halo main menu behind the title (titlevideo.rs), drawn by the models' D3D12 pass.
        titlevideo::start();
        viewmodel::install_pass();
        // The title menu in Halo's style (titlemenu.rs).
        titlemenu::install();
        // New Game as a Spartan pick and a name (newgame.rs).
        newgame::install();
        // Halo loading screens (loadscreen.rs): the first one decoded ahead.
        loadscreen::prepare();
    }

    thread::sleep(Duration::from_secs(20));

    if input::module_loaded("erfps2.dll") {
        EXTERNAL_FPS.store(true, Ordering::Relaxed);
        log("VIEW: First Person Souls detected; it owns the camera and body, we add zoom and the HUD.");
    }
    HIDE_MODEL.store(stage >= 7, Ordering::Relaxed);
    FIRST_PERSON.store(stage >= 8, Ordering::Relaxed);
    HUD_ENABLED.store(stage >= 9, Ordering::Relaxed);
    if stage >= 9 {
        viewmodel::start();
    }
    if stage >= 10 {
        input::start();
    }
    if stage >= 14 {
        combat::enable();
    }
    if stage >= 15 {
        combat::enable_grenades();
    }
    if stage >= 16 {
        pickups::enable();
    }

    let mut _handles = Vec::new();

    if stage >= 5 {
        match CSTaskImp::wait_for_instance(Duration::from_secs(60)) {
            Ok(task) => {
                let h = task.run_recurring(
                    |_: &FD4TaskData| {
                        let _ = std::panic::catch_unwind(|| {
                            prof::frame();
                            { let _p = prof::span("origin"); origin::tick(); }
                            { let _p = prof::span("shield_tick"); shield_tick(); }
                            { let _p = prof::span("death"); death::tick(); }
                            { let _p = prof::span("cutscene"); cutscene::tick(); }
                            { let _p = prof::span("music"); music::tick(); }
                            { let _p = prof::span("shield_sounds"); shield_sounds(); }
                            { let _p = prof::span("progression_tick"); progression_tick(); }
                            { let _p = prof::span("weapons_persist_tick"); weapons::persist_tick(); }
                            { let _p = prof::span("camdebug"); camdebug::tick(); }
                            { let _p = prof::span("combat"); combat::tick(); }
                            { let _p = prof::span("bossbar"); bossbar::tick(); }
                            { let _p = prof::span("warthog"); warthog::tick(); }
                            { let _p = prof::span("gravlift"); gravlift::tick(); }
                            { let _p = prof::span("terminal"); terminal::tick(); restmenu::tick(); quotes::tick(); lever::tick(); }
                            { let _p = prof::span("coop"); coop::tick(); medals::tick(); invaders::tick(); net::tick(); pvp::tick(); }
                            { let _p = prof::span("input_update_quick_item"); input::update_quick_item(); }
                            { let _p = prof::span("input_disable_flasks"); input::disable_flasks(); input::quiet_item_popups(); }
                            { let _p = prof::span("flashlight"); flashlight::tick(); }
                            { let _p = prof::span("abilities"); abilities::fx_tick(); no_status_tick(); }
                            if HUD_ENABLED.load(Ordering::Relaxed) {
                                let _p = prof::span("eldenhud");
                                eldenhud::tick();
                            }
                            if HIDE_MODEL.load(Ordering::Relaxed) {
                                let _p = prof::span("hide_model");
                                hide_model_tick();
                            }
                        });
                    },
                    CSTaskGroupIndex::DmgMan_Post,
                );
                _handles.push(h);
                log("Per-frame task registered (DmgMan_Post).");

                if stage >= 16 && movement::settings().enabled {
                    let h3 = task.run_recurring(
                        |_: &FD4TaskData| {
                            let _ = std::panic::catch_unwind(|| {
                                let _p = prof::span("movement");
                                movement::tick();
                            });
                        },
                        CSTaskGroupIndex::WorldChrMan_PostPhysics,
                    );
                    _handles.push(h3);
                    log("Halo 2 movement task registered (WorldChrMan_PostPhysics).");
                }

                if stage >= 8 {
                    let h2 = task.run_recurring(
                        |_: &FD4TaskData| {
                            let _ = std::panic::catch_unwind(|| {
                                if FIRST_PERSON.load(Ordering::Relaxed) {
                                    let _p = prof::span("camera");
                                    camera_tick();
                                }
                            });
                        },
                        CSTaskGroupIndex::Draw_Pre,
                    );
                    _handles.push(h2);
                    log("Camera task registered (Draw_Pre).");
                }
            }
            Err(e) => {
                log(&format!("Could not get CSTaskImp: {e:?}. Tasks disabled."));
            }
        }
    }

    log("Starting probe loop (logs only on change).");

    let mut last = String::new();
    for i in 0..3600 {
        thread::sleep(Duration::from_secs(1));

        let mut body = String::new();

        match unsafe { CSCamera::instance() } {
            Ok(cam) => {
                let c = &cam.pers_cam_1;
                body += &format!(
                    "cam=({:.2}, {:.2}, {:.2}) fov={:.3} | ",
                    c.matrix.3.0, c.matrix.3.1, c.matrix.3.2, c.fov
                );
            }
            Err(_) => body += "cam=none | ",
        }

        match unsafe { WorldChrMan::instance() } {
            Ok(wcm) => match wcm.main_player.as_ref() {
                Some(p) => {
                    let d = &p.chr_ins.modules.data;
                    body += &format!(
                        "player: hp={}/{} fp={}/{} stamina={}/{}",
                        d.hp, d.max_hp, d.fp, d.max_fp, d.stamina, d.max_stamina
                    );
                    if stage >= 5 {
                        if let Ok(s) = SHIELD.lock() {
                            body += &format!(" shield={:.0}/{:.0} body={:.0}/{:.0}", s.value, s.max, s.body, s.body_max);
                        }
                    }
                }
                None => body += "player=none (no character loaded)",
            },
            Err(_) => body += "WorldChrMan=none",
        }

        if body != last {
            log(&format!("t+{i}s: {body}"));
            last = body;
        }
    }
    log("Probe loop finished.");
}
