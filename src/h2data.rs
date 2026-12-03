//! Halo 2 data converted from the user's own files by `converter\H2Convert runtime`.
//! Read once at startup from RUNTIME_DIR; nothing here is shipped with the mod.

use std::{collections::HashMap, sync::OnceLock};

use crate::log;

pub fn runtime_dir() -> String {
    crate::paths::data_dir()
}

/// Halo damage points -> the mod's damage points (then combat's damage scale turns those into Elden
/// Ring HP). Calibrated so the Battle Rifle keeps its tested damage: 6 Halo points = 36 mod points.
pub const HALO_TO_MOD_DAMAGE: f32 = 6.0;

// Projectile flags (proj "Flags #2").
pub const PROJ_SUPER_COMBINE: u32 = 1 << 3;
pub const PROJ_DISTANCE_SCALES: u32 = 1 << 4;
pub const PROJ_INSTANT: u32 = 1 << 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trigger {
    /// Hold to fire continuously.
    Spew,
    /// One shot (or one burst) per pull.
    Latch,
    /// Pull fires; holding charges the alternate barrel (Plasma Pistol).
    LatchAutofire,
    /// Hold to charge; at full charge the alternate barrel fires by itself, letting go early cancels
    /// (Halo 3 / Reach Spartan Laser, Reach Target Locator: "spew_charge").
    SpewCharge,
    /// Hold to load rounds (one at once, then one per charge_time / 4, up to 4), let go to fire
    /// them in a quick volley, each homing on the target (Reach's Plasma Launcher: "charge").
    Volley,
    /// Hold to charge; letting go once charged fires the alternate barrel, earlier cancels, and held
    /// past CHARGED_HOLD_SECS it fires by itself (Halo 4's Railgun: "charge_with_magazine").
    ChargeRelease,
    /// A pull fires; the next pull sets off what it fired, stuck where it landed (Halo 4's Sticky
    /// Detonator: "double_latch_tether").
    Tether,
    Melee,
}

#[derive(Clone, Default, Debug)]
pub struct Damage {
    pub lower: f32,
    pub upper: f32,
    pub radius: (f32, f32),
    pub headshot: bool,
    pub category: String,
    /// The push it gives what it hits (m/s; jpt! Instantaneous Acceleration): grenade and rocket jumps.
    pub accel: f32,
}

impl Damage {
    pub fn amount(&self) -> f32 {
        self.upper
    }
}

#[derive(Clone, Default, Debug)]
pub struct Proj {
    pub name: String,
    pub flags: u32,
    pub speed: (f32, f32),
    pub accel_range: (f32, f32),
    pub range: f32,
    pub air_damage_range: (f32, f32),
    pub guided: (f32, f32),
    pub gravity: f32,
    pub timer: (f32, f32),
    /// 0 immediately, 1 after first bounce off floor, 2 when at rest, 3 after first bounce off anything.
    pub timer_starts: i32,
    pub radius: f32,
    /// How far a hitscan shot reaches (m); 0: the far air-damage distance, as Halo 2's. CE guns set
    /// it to their projectile's maximum range (past the falloff they still hit, at reduced damage).
    pub reach: f32,
    pub impact: Option<Damage>,
    pub det: Option<Damage>,
    pub super_count: u32,
    pub sup: Option<Damage>,
}

#[derive(Clone, Default, Debug)]
pub struct Barrel {
    pub rof: (f32, f32),
    pub rof_accel: f32,
    pub rof_decel: f32,
    pub shots_per_fire: u32,
    pub fire_recovery: f32,
    pub rounds_per_shot: u32,
    pub pellets: u32,
    pub error_min: f32,
    pub error: (f32, f32),
    pub error_accel: f32,
    pub error_decel: f32,
    pub dual_error_min: f32,
    pub dual_error: (f32, f32),
    pub heat_per_round: f32,
    pub age_per_round: f32,
    /// Reach's heat-driven rate of fire (the Plasma Repeater): the spin-up follows
    /// (heat / overheat) ^ this instead of the trigger time; 0: off.
    pub rof_heat: f32,
    pub proj: Option<Proj>,
}

impl Barrel {
    /// True when the shot can be resolved with one ray this frame.
    pub fn hitscan(&self) -> bool {
        match &self.proj {
            None => true,
            Some(p) => p.flags & PROJ_INSTANT != 0 || p.speed.0 >= 250.0,
        }
    }

    pub fn impact(&self) -> Option<&Damage> {
        self.proj.as_ref().and_then(|p| p.impact.as_ref())
    }
}

#[derive(Clone, Debug)]
pub struct Weapon {
    pub key: String,
    pub name: String,
    pub hud: String,
    /// Halo 2 third-person animation class (Chief's stance: rifle, pistol, missile, support, sword).
    pub class: String,
    pub dual: bool,
    pub zoom_levels: u32,
    pub zoom_range: (f32, f32),
    /// Degrees, metres.
    pub autoaim: (f32, f32),
    /// Aim assist cone and range (degrees, metres): the look slows on and follows targets in it.
    pub magnetism: (f32, f32),
    pub heat_loss: f32,
    /// Reach's heat-driven cooling: heat lost per second from cold to hot (both 0: `heat_loss`).
    pub heat_loss_range: (f32, f32),
    /// Reach's venting: seconds to cool from overheated (the overheat vent, and RB's manual vent).
    pub vent_time: f32,
    pub heat_recovery: f32,
    pub overheat: f32,
    pub overheated_loss: f32,
    pub melee_damage: f32,
    pub mag: u32,
    pub reserve_start: u32,
    pub reserve_max: u32,
    pub rounds_reloaded: u32,
    pub reload_tag: f32,
    pub pickup_rounds: u32,
    pub trigger: Trigger,
    pub charge_time: f32,
    pub barrel: Barrel,
    pub alt: Option<Barrel>,
    pub anims: HashMap<String, f32>,
    /// Another gun whose sounds this one borrows while its own game's audio isn't converted
    /// (weapons_h3.txt "sounds=": Halo 3's guns use their nearest Halo 2 gun's). Empty: none.
    pub sounds: String,
    /// The Halo 2 gun whose effects (tracers, bolts, muzzle flashes, explosions) this one borrows
    /// while its own game's aren't converted ("fx=", converter RuntimeH3 / RuntimeCe; files without
    /// it fall back to the sound partner). Empty: none.
    pub fx: String,
    /// The Halo game the gun comes from: "h2" (weapons.txt), "ce", "h3", "odst", "reach".
    pub game: String,
    /// Halo 3's carried turrets and flamethrower: Chief holds them in third person, with the camera
    /// behind him ("Uses 3rd Person Camera").
    pub third_person: bool,
    /// Halo 3's support weapons: held on top of your two guns (Y drops it, so does running dry).
    pub support: bool,
    pub no_crouch: bool,
    /// Forward and sideways movement penalties (0.4: Chief moves at 60% while carrying it).
    pub move_penalty: (f32, f32),
    /// The weapon's own animation type in Chief's graph ("ftt", "mp", "pgt"; else "any").
    pub anim_type: String,
    /// Halo 3 Chief's support-weapon camera track for third person (thirdperson.rs): offsets from
    /// his head (wu: forward, left, up) from looking straight down to straight up.
    pub tp_camera: Vec<[f32; 3]>,
}

impl Weapon {
    pub fn is_melee(&self) -> bool {
        self.trigger == Trigger::Melee
    }

    /// Plasma weapons (and the sword) run on a battery instead of a magazine.
    pub fn uses_battery(&self) -> bool {
        // No magazine and either no rounds per shot (plasma) or fuel used per shot ("age": Halo 3's
        // Flamethrower, which came with no ammo and dropped at once: user, "can't be picked up").
        self.is_melee() || (self.mag == 0 && (self.barrel.rounds_per_shot == 0 || self.barrel.age_per_round > 0.0))
    }

    fn anim(&self, names: &[&str]) -> Option<f32> {
        names.iter().find_map(|n| self.anims.get(*n).copied()).filter(|t| *t > 0.0)
    }

    /// Seconds for a full reload. Halo times reloads by the first-person animation.
    pub fn reload_time(&self, dual: bool) -> f32 {
        if dual {
            if let Some(t) = self.anim(&["dual.reload_full.var1", "dual.reload_full.var0", "dual.reload_empty.var1", "dual.reload_empty.var0"]) {
                return t;
            }
        }
        self.anim(&["reload_empty", "reload_full"])
            .or(Some(self.reload_tag).filter(|t| *t > 0.0))
            .unwrap_or(2.0)
    }

    /// Shell-by-shell reloads (Shotgun): (enter, per shell, exit).
    pub fn shell_reload(&self) -> Option<(f32, f32, f32)> {
        if self.rounds_reloaded >= self.mag || self.rounds_reloaded == 0 {
            return None;
        }
        Some((
            self.anim(&["reload_enter"]).unwrap_or(0.5),
            self.anim(&["reload_continue_empty", "reload_continue"]).unwrap_or(self.reload_tag.max(0.4)),
            self.anim(&["reload_exit"]).unwrap_or(0.5),
        ))
    }

    pub fn ready_time(&self, dual: bool) -> f32 {
        if dual {
            if let Some(t) = self.anim(&["dual.ready.var1", "dual.ready.var0"]) {
                return t;
            }
        }
        self.anim(&["ready"]).unwrap_or(0.6)
    }

    pub fn zoom_factor(&self, level: u8) -> f32 {
        match level {
            0 => 1.0,
            1 => self.zoom_range.0.max(1.0),
            _ => self.zoom_range.1.max(self.zoom_range.0).max(1.0),
        }
    }

    /// Damage of one hit in mod points (before combat's damage scale).
    pub fn mod_damage(d: &Damage) -> f32 {
        d.amount() * HALO_TO_MOD_DAMAGE
    }
}

#[derive(Clone, Debug)]
pub struct Movement {
    pub run_forward: f32,
    pub run_backward: f32,
    pub run_sideways: f32,
    pub run_accel: f32,
    pub crouch_forward: f32,
    pub crouch_backward: f32,
    pub crouch_sideways: f32,
    pub crouch_accel: f32,
    pub air_accel: f32,
    pub jump_velocity: f32,
    pub gravity: f32,
    pub height_standing: f32,
    pub height_crouching: f32,
    pub radius: f32,
    pub max_slope: f32,
    pub camera_standing: f32,
    pub camera_crouching: f32,
    pub crouch_transition: f32,
    pub hard_landing_velocity: f32,
    pub max_hard_landing_velocity: f32,
    pub crosshair_location: (f32, f32),
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

type Section = HashMap<String, String>;

fn parse_sections(text: &str) -> Vec<(String, Section)> {
    let mut out: Vec<(String, Section)> = Vec::new();
    let mut cur: Option<(String, Section)> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(c) = cur.take() {
                out.push(c);
            }
            cur = Some((line[1..line.len() - 1].to_string(), HashMap::new()));
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match cur.as_mut() {
                Some((_, s)) => {
                    s.insert(k.trim().to_string(), v.trim().to_string());
                }
                None => {
                    cur = Some((String::new(), HashMap::from([(k.trim().to_string(), v.trim().to_string())])));
                }
            }
        }
    }
    if let Some(c) = cur {
        out.push(c);
    }
    out
}

fn f(s: &Section, k: &str) -> f32 {
    s.get(k).and_then(|v| v.parse().ok()).unwrap_or(0.0)
}

fn u(s: &Section, k: &str) -> u32 {
    f(s, k).max(0.0).round() as u32
}

fn pair(s: &Section, k: &str) -> (f32, f32) {
    let v: Vec<f32> = s
        .get(k)
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_default();
    (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0))
}

fn damage(s: &Section, p: &str) -> Option<Damage> {
    let v: Vec<f32> = s
        .get(&format!("{p}_damage"))?
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    Some(Damage {
        lower: v.first().copied().unwrap_or(0.0),
        upper: v.get(1).copied().unwrap_or(0.0).max(v.get(2).copied().unwrap_or(0.0)),
        radius: pair(s, &format!("{p}_radius")),
        headshot: f(s, &format!("{p}_headshot")) > 0.5,
        category: s.get(&format!("{p}_category")).cloned().unwrap_or_default(),
        accel: f(s, &format!("{p}_accel")),
    })
}

fn barrel(s: &Section, p: &str) -> Option<Barrel> {
    if !s.contains_key(&format!("{p}rof")) {
        return None;
    }
    let proj = s.get(&format!("{p}proj")).map(|name| Proj {
        name: name.clone(),
        flags: u(s, &format!("{p}proj_flags")),
        speed: pair(s, &format!("{p}proj_speed")),
        accel_range: pair(s, &format!("{p}proj_accel_range")),
        range: f(s, &format!("{p}proj_range")),
        air_damage_range: pair(s, &format!("{p}proj_air_damage_range")),
        guided: pair(s, &format!("{p}proj_guided")),
        gravity: f(s, &format!("{p}proj_gravity")),
        timer: pair(s, &format!("{p}proj_timer")),
        timer_starts: f(s, &format!("{p}proj_timer_starts")) as i32,
        radius: f(s, &format!("{p}proj_radius")),
        reach: f(s, &format!("{p}proj_reach")),
        impact: damage(s, &format!("{p}impact")),
        det: damage(s, &format!("{p}det")),
        super_count: u(s, &format!("{p}super_count")),
        sup: damage(s, &format!("{p}super")),
    });
    Some(Barrel {
        rof: pair(s, &format!("{p}rof")),
        rof_accel: f(s, &format!("{p}rof_accel")),
        rof_decel: f(s, &format!("{p}rof_decel")),
        shots_per_fire: u(s, &format!("{p}shots_per_fire")),
        fire_recovery: f(s, &format!("{p}fire_recovery")),
        rounds_per_shot: u(s, &format!("{p}rounds_per_shot")),
        pellets: u(s, &format!("{p}pellets")).max(1),
        error_min: f(s, &format!("{p}error_min")),
        error: pair(s, &format!("{p}error")),
        error_accel: f(s, &format!("{p}error_accel")),
        error_decel: f(s, &format!("{p}error_decel")),
        dual_error_min: f(s, &format!("{p}dual_error_min")),
        dual_error: pair(s, &format!("{p}dual_error")),
        heat_per_round: f(s, &format!("{p}heat_per_round")),
        rof_heat: f(s, &format!("{p}rof_heat")),
        age_per_round: f(s, &format!("{p}age_per_round")),
        proj,
    })
}

/// A weapon's Halo 2 animation class when weapons.txt predates the `class=` line (from the tags).
fn default_class(key: &str) -> &'static str {
    match key {
        "magnum" | "plasma_pistol" | "needler" => "pistol",
        "rocket_launcher" | "fuel_rod" => "missile",
        "brute_shot" => "support",
        "energy_sword" => "sword",
        _ => "rifle",
    }
}

fn weapon(key: &str, s: &Section) -> Weapon {
    let trigger = match s.get("trigger").map(String::as_str) {
        Some("spew") => Trigger::Spew,
        Some("latch_autofire") => Trigger::LatchAutofire,
        Some("spew_charge") => Trigger::SpewCharge,
        Some("charge") => Trigger::Volley,
        Some("charge_with_magazine") => Trigger::ChargeRelease,
        Some("double_latch_tether") => Trigger::Tether,
        Some("melee") | None => Trigger::Melee,
        _ => Trigger::Latch,
    };
    let anims = s
        .iter()
        .filter_map(|(k, v)| Some((k.strip_prefix("anim.")?.to_string(), v.parse().ok()?)))
        .collect();
    let barrel = barrel(s, "").unwrap_or_default();
    let alt = barrel_alt(s);
    Weapon {
        key: key.to_string(),
        name: s.get("name").cloned().unwrap_or_else(|| key.to_string()),
        hud: s.get("hud").cloned().unwrap_or_default(),
        class: s.get("class").cloned().unwrap_or_else(|| default_class(key).to_string()),
        dual: f(s, "dual") > 0.5,
        zoom_levels: u(s, "zoom_levels"),
        zoom_range: pair(s, "zoom_range"),
        autoaim: pair(s, "autoaim"),
        magnetism: if s.contains_key("magnetism") {
            pair(s, "magnetism")
        } else {
            let a = pair(s, "autoaim");
            (a.0 * 2.0, a.1 * 1.25)
        },
        heat_loss: f(s, "heat_loss"),
        heat_loss_range: pair(s, "heat_loss_range"),
        vent_time: f(s, "vent_time"),
        heat_recovery: f(s, "heat_recovery"),
        overheat: f(s, "overheat"),
        overheated_loss: f(s, "overheated_loss"),
        melee_damage: f(s, "melee_damage"),
        mag: u(s, "mag"),
        reserve_start: u(s, "reserve_start"),
        reserve_max: u(s, "reserve_max"),
        rounds_reloaded: u(s, "rounds_reloaded"),
        reload_tag: f(s, "reload_tag"),
        pickup_rounds: u(s, "pickup_rounds"),
        trigger,
        charge_time: f(s, "charge_time"),
        barrel,
        alt,
        anims,
        sounds: s.get("sounds").cloned().unwrap_or_default(),
        fx: s.get("fx").or_else(|| s.get("sounds")).cloned().unwrap_or_default(),
        game: s.get("game").cloned().unwrap_or_else(|| "h2".to_string()),
        third_person: f(s, "third_person") > 0.5,
        support: f(s, "support") > 0.5,
        no_crouch: f(s, "no_crouch") > 0.5,
        move_penalty: pair(s, "move_penalty"),
        anim_type: s.get("anim_type").cloned().unwrap_or_default(),
        tp_camera: s
            .get("tp_camera")
            .map(|v| {
                v.split(';')
                    .filter_map(|p| {
                        let c: Vec<f32> = p.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                        (c.len() == 3).then(|| [c[0], c[1], c[2]])
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn barrel_alt(s: &Section) -> Option<Barrel> {
    barrel(s, "alt_")
}

/// Used only when weapons.txt is missing, so the mod still runs. Not Halo data.
fn fallback_weapons() -> Vec<Weapon> {
    let mk = |key: &str, name: &str, trigger: Trigger, mag: u32, rof: f32, recovery: f32, dmg: f32| {
        let mut s: Section = HashMap::new();
        s.insert("name".into(), name.into());
        s.insert("hud".into(), key.into());
        let mut w = weapon(key, &s);
        w.trigger = trigger;
        w.mag = mag;
        w.reserve_start = mag * 3;
        w.reserve_max = mag * 4;
        w.rounds_reloaded = mag;
        w.reload_tag = 2.0;
        w.barrel = Barrel {
            rof: (rof, rof),
            fire_recovery: recovery,
            rounds_per_shot: 1,
            pellets: 1,
            error: (1.0, 2.0),
            proj: Some(Proj {
                name: "bullet".into(),
                flags: PROJ_INSTANT,
                range: 100.0,
                air_damage_range: (0.0, 100.0),
                impact: Some(Damage { upper: dmg, ..Default::default() }),
                ..Default::default()
            }),
            ..Default::default()
        };
        w
    };
    vec![
        mk("smg", "SMG (fallback)", Trigger::Spew, 60, 15.0, 0.0, 4.0),
        mk("magnum", "Magnum (fallback)", Trigger::Latch, 12, 0.0, 0.1, 8.0),
    ]
}

static WEAPONS: OnceLock<Vec<Weapon>> = OnceLock::new();
static MOVEMENT: OnceLock<Option<Movement>> = OnceLock::new();

pub fn weapons() -> &'static [Weapon] {
    WEAPONS.get_or_init(|| {
        let path = crate::paths::data("weapons.txt");
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                // Halo 2's guns say so too, as the other games' do ("Magnum (Halo 2)"; user,
                // 2026-11-08: "add (Halo 2) next to halo 2 guns like how it is was ce,3,odst, reach").
                let list: Vec<Weapon> = parse_sections(&text)
                    .into_iter()
                    .filter(|(k, _)| !k.is_empty())
                    .map(|(k, s)| {
                        let mut w = weapon(&k, &s);
                        if !w.name.contains('(') {
                            w.name = format!("{} (Halo 2)", w.name);
                        }
                        w
                    })
                    .collect();
                log(&format!(
                    "DATA: {} Halo 2 weapons loaded from {path}: {}",
                    list.len(),
                    list.iter().map(|w| w.key.as_str()).collect::<Vec<_>>().join(", ")
                ));
                if list.is_empty() {
                    return fallback_weapons();
                }
                // The other games' guns (weapons_ce.txt, ...), after Halo 2's (so Halo 2's indices
                // and saved loadouts stay the same).
                let mut list = list;
                for extra in crate::vmdata::extra_files(&path, "weapons_", ".txt") {
                    if let Ok(text) = std::fs::read_to_string(&extra) {
                        let more: Vec<Weapon> =
                            parse_sections(&text).into_iter().filter(|(k, _)| !k.is_empty()).map(|(k, s)| weapon(&k, &s)).collect();
                        log(&format!("DATA: {} more weapons from {extra}: {}", more.len(), more.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", ")));
                        list.extend(more);
                    }
                }
                list
            }
            Err(e) => {
                log(&format!("DATA: could not read {path} ({e}); run H2Convert runtime. Using 2 fallback guns."));
                fallback_weapons()
            }
        }
    })
}

pub fn weapon_index(key: &str) -> Option<usize> {
    weapons().iter().position(|w| w.key == key)
}

pub fn movement() -> Option<&'static Movement> {
    MOVEMENT
        .get_or_init(|| {
            let path = crate::paths::data("movement.txt");
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    log(&format!("DATA: could not read {path} ({e}); Halo movement stays off."));
                    return None;
                }
            };
            let s = parse_sections(&text).into_iter().next()?.1;
            let m = Movement {
                run_forward: f(&s, "run_forward"),
                run_backward: f(&s, "run_backward"),
                run_sideways: f(&s, "run_sideways"),
                run_accel: f(&s, "run_accel"),
                crouch_forward: f(&s, "crouch_forward"),
                crouch_backward: f(&s, "crouch_backward"),
                crouch_sideways: f(&s, "crouch_sideways"),
                crouch_accel: f(&s, "crouch_accel"),
                air_accel: f(&s, "air_accel"),
                jump_velocity: f(&s, "jump_velocity"),
                gravity: f(&s, "gravity"),
                height_standing: f(&s, "height_standing"),
                height_crouching: f(&s, "height_crouching"),
                radius: f(&s, "radius"),
                max_slope: f(&s, "max_slope"),
                camera_standing: f(&s, "camera_standing"),
                camera_crouching: f(&s, "camera_crouching"),
                crouch_transition: f(&s, "crouch_transition"),
                hard_landing_velocity: f(&s, "hard_landing_velocity"),
                max_hard_landing_velocity: f(&s, "max_hard_landing_velocity"),
                crosshair_location: pair(&s, "crosshair_location"),
            };
            log(&format!(
                "DATA: movement loaded: run {:.2} m/s, jump {:.2} m/s, gravity {:.2} m/s^2 (apex {:.2} m).",
                m.run_forward,
                m.jump_velocity,
                m.gravity,
                m.jump_velocity * m.jump_velocity / (2.0 * m.gravity.max(0.1))
            ));
            Some(m)
        })
        .as_ref()
}

/// Generic "key=value key=value" line parser used by the HUD file.
pub fn parse_kv(line: &str) -> HashMap<&str, &str> {
    line.split_whitespace().filter_map(|t| t.split_once('=')).collect()
}
