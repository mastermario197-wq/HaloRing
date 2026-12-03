//! Halo music in place of Elden Ring's soundtrack (user, 2026-11-07: "i want to change elden rings
//! OST completely with halo ones", with a list of Elden Ring piece -> Halo album track).
//!
//! Elden Ring's music player (its Play_m events) is silenced (gamesound.rs) and this plays the
//! Halo tracks of sounds_music.bin (H2Convert music) on the mod's music voice. What to play comes
//! from Elden Ring itself: it names its music by Wwise state values (BgmPlaceType "Bgm_000_Green" in
//! Limgrave, boss music "c2130_A" for Margit, "MidBoss_Wyvern" for dragons, "FieldBoss_Lv05", ...),
//! hashed by name as it sets them, which gamesound.rs passes here; boss names from the boss bars
//! fill in when no value came.
//!
//! An area's track loops for as long as Chief stays in the area (user, 2026-11-11: "non-stop"; it
//! used to play a few minutes and rest, Halo-style); a boss's track plays for as long as its health bar is up; dying stops the
//! music at once ("in halo when you die the music stops").
//!
//! Settings (halomod_sound.txt): halo_music=1 (0: Elden Ring's own music).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::log;

/// After a boss falls (or Chief respawns), this long before the area's music.
const AFTER_BOSS_SECS: f32 = 20.0;
const FADE_SECS: f32 = 3.0;
/// After the world loads: the title's music fades out first.
const START_DELAY_SECS: f32 = 4.0;
/// Elden Ring's enemy music values count this long (it doesn't say when they end).
const ENEMY_MEMORY_SECS: f32 = 150.0;

/// Elden Ring's area music (BgmPlaceType "Bgm_NNN_*": the number) -> Halo track.
const PLACES: &[(&str, &str)] = &[
    ("000", "silent_cartographer"),      // Limgrave
    ("010", "truth_and_reconciliation"), // Liurnia of the Lakes
    ("020", "this_is_the_hour"),         // Altus Plateau
    ("021", "no_stone_unturned"),        // Mt. Gelmir
    ("030", "shadows"),                  // Caelid
    ("040", "earth_city"),               // Mountaintops of the Giants
    ("041", "winter_contingency"),       // Consecrated Snowfield
    ("100", "odst_overture"),            // Stormveil Castle
    ("110", "out_of_shadow"),            // Leyndell, Royal Capital
    ("111", "reach_overture"),           // Roundtable Hold
    ("120", "enough_dead_heroes"),       // Great Underground Rivers
    ("121", "ambient_wonder"),           // Eternal City
    ("130", "orbit_of_glass"),           // Crumbling Farum Azula
    ("140", "gravemind"),                // Academy of Raya Lucaria
    ("150", "tip_of_the_spear"),         // Miquella's Haligtree
    ("151", "new_alexandria"),           // Elphael
    ("160", "alien_corridors"),          // Prison Town (Volcano Manor's dungeon)
    ("161", "high_charity"),             // Volcano Manor
    ("300", "nightfall"),                // Catacombs
    ("310", "flawed_legacy"),            // Caves
    ("320", "heretic_hero"),             // Tunnels
    ("340", "perchance_to_dream"),       // Divine Tower
    ("350", "deference_for_darkness"),   // Subterranean Shunning-Grounds
    ("351", "deference_for_darkness"),
    ("500", "exodus"),                   // Old Castle
    ("501", "exodus"),
    ("502", "halo"),                     // Song of Honor (the Radahn Festival)
];

/// Elden Ring's boss / mini-boss / invasion music values -> Halo track.
const ENEMIES: &[(&str, &str)] = &[
    ("c2130_a", "last_of_the_brave"),      // Margit, the Fell Omen
    ("c2130_b", "dust_and_echoes"),        // Morgott, the Omen King
    ("c4750", "lament_for_jenkins"),       // Godrick the Grafted
    ("c2030", "neon_night"),               // Rennala (both values)
    ("c4730", "covenant_dance"),           // Starscourge Radahn
    ("c4710", "odyssey"),                  // God-Devouring Serpent
    ("c4800", "special_delivery"),         // Mohg, Lord of Blood
    ("c2120", "devils_monsters"),          // Malenia
    ("c4760", "nightfall"),                // Fire Giant
    ("c2110", "what_once_was_lost"),       // Beast Clergyman
    ("c4520", "not_going_anywhere"),       // Dragonlord Placidusax
    ("c4720_b", "luck"),                   // Lord's Apparition (before "c4720")
    ("c4720", "one_final_effort"),         // Godfrey, First Elden Lord
    ("c2190", "finish_the_fight"),         // The Final Battle
    ("c4670", "asphalt_and_ablution"),     // Regal Ancestor Spirit
    ("c3560", "black_tower"),              // Godskin Apostles
    ("c4510", "both_ways"),                // Lichdragon Fortissax
    ("midboss_cave", "the_oni"),           // Formidable Foe 1
    ("midboss_basementroom", "at_any_cost"), // Formidable Foe 2
    ("midboss_fielddragon", "oni_sword_base"), // Ancient Dragon Lansseax
    ("midboss_fortress", "library_suite"), // Old Warriors
    ("midboss_treeknights", "halo_reborn"), // Erdtree Knights
    ("midboss_carianroyal", "halo_reborn"),
    ("midboss_darkknights", "heavy_price_paid"), // Fallen Knights
    ("midboss_newcircle", "movement"),     // The Immured
    ("midboss_circleevent", "movement"),
    ("midboss_creepy", "traffic_jam"),     // The Accursed
    ("midboss_catacombs", "last_spartan"), // Grave Wardens
    ("midboss_tunnel", "last_spartan"),
    ("midboss_ugremains", "last_spartan"),
    ("midboss_deathgenus", "epilogue"),    // Death's Kindred
    ("midboss_wyvern", "dust_and_echoes"), // Dragon
    ("midboss_meteoricironbeast", "long_night_of_solace"), // Fallingstar Beast
    ("midboss_wolf", "from_the_vault"),    // Red Wolf of Radagon
    ("midboss_treedaemon", "walking_away"), // Erdtree Avatar
    ("midboss_blacksword", "more_than_his_share"), // Black Knives
    ("midboss_daemonphantom", "brutes"),   // Omen Illusion
    ("midboss_aster", "in_amber_clad"),    // Astel
    ("midboss_deepblood", "the_menagerie"), // Bloody Fingers
    ("multihostile", "drumrun"),           // Invader
    ("fieldboss", "the_oni"),              // field bosses without a theme
];

/// Boss bar names -> Halo track, when Elden Ring's value wasn't seen (lowercase, "contains").
const BOSS_NAMES: &[(&str, &str)] = &[
    ("margit", "last_of_the_brave"),
    ("morgott", "dust_and_echoes"),
    ("godrick", "lament_for_jenkins"),
    ("rennala", "neon_night"),
    ("radahn", "covenant_dance"),
    ("rykard", "odyssey"),
    ("serpent", "odyssey"),
    ("mohg, lord", "special_delivery"),
    ("mohg, the omen", "brutes"),
    ("malenia", "devils_monsters"),
    ("fire giant", "nightfall"),
    ("maliketh", "what_once_was_lost"),
    ("beast clergyman", "what_once_was_lost"),
    ("placidusax", "not_going_anywhere"),
    ("godfrey", "one_final_effort"),
    ("hoarah loux", "one_final_effort"),
    ("radagon", "finish_the_fight"),
    ("elden beast", "finish_the_fight"),
    ("ancestor spirit", "asphalt_and_ablution"),
    ("godskin", "black_tower"),
    ("fortissax", "both_ways"),
    ("lansseax", "oni_sword_base"),
    ("astel", "in_amber_clad"),
    ("fallingstar", "long_night_of_solace"),
    ("red wolf", "from_the_vault"),
    ("erdtree avatar", "walking_away"),
    ("black knife", "more_than_his_share"),
    ("night's cavalry", "heavy_price_paid"),
    ("bell bearing hunter", "heavy_price_paid"),
    ("tree sentinel", "halo_reborn"),
    ("loretta", "halo_reborn"),
    ("death rite bird", "epilogue"),
    ("deathbird", "epilogue"),
    ("tibia mariner", "epilogue"),
    ("dragon", "dust_and_echoes"),
    ("wormface", "traffic_jam"),
    ("fell twin", "traffic_jam"),
];

static ON: AtomicBool = AtomicBool::new(false);
static PLACE: Mutex<Option<String>> = Mutex::new(None);
static ENEMY: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// The Halo music is playing instead of Elden Ring's (gamesound.rs silences the game's then).
pub fn active() -> bool {
    ON.load(Ordering::Relaxed)
}

/// A name Elden Ring hashed (gamesound.rs, any thread): its music state values.
pub fn note(name: &str) {
    if let Some(rest) = name.strip_prefix("bgm_") {
        if rest.len() >= 3 && rest.as_bytes()[..3].iter().all(u8::is_ascii_digit) {
            if let Ok(mut p) = PLACE.try_lock() {
                if p.as_deref() != Some(name) {
                    *p = Some(name.to_string());
                }
            }
        }
        return;
    }
    let enemy = name.starts_with("midboss_")
        || name.starts_with("fieldboss_")
        || name.starts_with("multihostile_")
        || (name.len() >= 5 && name.starts_with('c') && name.as_bytes()[1..5].iter().all(u8::is_ascii_digit) && (name.len() == 5 || name.as_bytes()[5] == b'_'));
    if enemy {
        if let Ok(mut e) = ENEMY.try_lock() {
            *e = Some((name.to_string(), Instant::now()));
        }
    }
}

fn place_track(place: &str) -> Option<&'static str> {
    let n = place.get(4..7)?;
    PLACES.iter().find(|(k, _)| *k == n).map(|(_, t)| *t)
}

fn enemy_track(value: &str) -> Option<&'static str> {
    ENEMIES.iter().find(|(k, _)| value.starts_with(k)).map(|(_, t)| *t)
}

fn boss_name_track(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    BOSS_NAMES.iter().find(|(k, _)| n.contains(k)).map(|(_, t)| *t)
}

fn has(key: &str) -> bool {
    crate::sound::has(&format!("music:{key}:loop"))
}

fn setting_on() -> bool {
    let text = std::fs::read_to_string(crate::paths::settings("sound")).unwrap_or_default();
    !text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "halo_music" && v.trim() == "0"))
}

#[derive(Default)]
struct State {
    /// The track on (key, a boss's), since when.
    playing: Option<(&'static str, bool, Instant)>,
    /// A track waiting for the last one to fade: (key, boss, when).
    pending: Option<(&'static str, bool, Instant)>,
    /// No area music before this.
    quiet_until: Option<Instant>,
    /// The area track last played (a new area starts its own at once).
    last_area: Option<&'static str>,
    world_since: Option<Instant>,
    was_dead: bool,
    gain: f32,
    checked: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The world tracks at full level for the game's music volume (the title's Halo 2 menu music plays at
/// 0.8: it was mixed hot). User, 2026-11-08: "seems the music is buzzy and quiet".
const WORLD_LEVEL: f32 = 1.25;

fn world_gain() -> f32 {
    crate::menumusic::gain() * WORLD_LEVEL
}

fn start(st: &mut State, key: &'static str, boss: bool, now: Instant) {
    let g = world_gain();
    if crate::sound::music_start(&format!("music:{key}:in"), &format!("music:{key}:loop"), g) {
        log(&format!("MUSIC: {} track {key}", if boss { "boss" } else { "area" }));
        st.playing = Some((key, boss, now));
        st.gain = g;
        if !boss {
            st.last_area = Some(key);
        }
    }
}

fn fade(st: &mut State, secs: f32) {
    if st.playing.take().is_some() {
        crate::sound::music_stop(secs);
    }
}

/// Each frame (game thread).
pub fn tick() {
    let Ok(mut g) = STATE.try_lock() else { return };
    let st = g.get_or_insert_with(State::default);
    let now = Instant::now();
    if !st.checked {
        if !crate::sound::ready() {
            return;
        }
        st.checked = true;
        let on = setting_on() && has("silent_cartographer");
        ON.store(on, Ordering::Relaxed);
        log(if on {
            "MUSIC: Halo music in place of Elden Ring's (sounds_music.bin)"
        } else {
            "MUSIC: Elden Ring's own music (halo_music=0, or no sounds_music.bin: run the setup again)"
        });
    }
    if !active() {
        return;
    }
    let in_world = unsafe { eldenring::cs::PlayerIns::local_player() }.is_ok();
    if !in_world {
        // The title (its own music: menumusic.rs) or loading.
        st.playing = None;
        st.pending = None;
        st.world_since = None;
        return;
    }
    let since = *st.world_since.get_or_insert(now);
    if now.duration_since(since).as_secs_f32() < START_DELAY_SECS {
        return;
    }

    // Dying stops the music at once; after the respawn the area is quiet for a while.
    let dead = crate::death::active();
    if dead {
        if !st.was_dead {
            fade(st, 0.4);
            st.pending = None;
            st.was_dead = true;
        }
        return;
    }
    if st.was_dead {
        st.was_dead = false;
        st.quiet_until = Some(now + Duration::from_secs_f32(AFTER_BOSS_SECS));
    }
    if crate::cutscene::playing() {
        if st.playing.is_some() {
            fade(st, 1.5);
        }
        return;
    }

    // What Elden Ring would play now.
    let enemy = ENEMY.try_lock().ok().and_then(|e| e.clone()).filter(|(_, t)| now.duration_since(*t).as_secs_f32() < ENEMY_MEMORY_SECS);
    let bosses = crate::bossbar::live_bosses();
    let boss_key = if !bosses.is_empty() {
        Some(
            enemy
                .as_ref()
                .filter(|(v, _)| !v.starts_with("multihostile"))
                .and_then(|(v, _)| enemy_track(v))
                .or_else(|| bosses.iter().find_map(|n| boss_name_track(n)))
                .unwrap_or("the_oni"),
        )
    } else {
        enemy.as_ref().filter(|(v, _)| v.starts_with("multihostile")).and_then(|(v, _)| enemy_track(v))
    };
    let area_key = PLACE.try_lock().ok().and_then(|p| p.clone()).and_then(|p| place_track(&p));

    // A track waiting for a fade.
    if let Some((key, boss, at)) = st.pending {
        if now >= at {
            st.pending = None;
            start(st, key, boss, now);
        }
        return;
    }

    match (boss_key.filter(|k| has(k)), st.playing) {
        // A fight: its track, for as long as it lasts.
        (Some(k), Some((cur, _, _))) if cur == k => {}
        (Some(k), Some(_)) => {
            fade(st, 1.0);
            st.pending = Some((k, true, now + Duration::from_secs(1)));
        }
        (Some(k), None) => start(st, k, true, now),
        // The fight is over: fade, then the area after a breath.
        (None, Some((_, true, _))) => {
            fade(st, FADE_SECS);
            st.quiet_until = Some(now + Duration::from_secs_f32(AFTER_BOSS_SECS));
        }
        // An area track: a new area starts its own; it loops non-stop while Chief stays (it used to
        // rest 150 s after 210 s, Halo-style; user, 2026-11-11: "non-stop").
        (None, Some((cur, false, _))) => match area_key.filter(|k| has(k)) {
            Some(k) if k != cur => {
                fade(st, FADE_SECS);
                st.pending = Some((k, false, now + Duration::from_secs_f32(FADE_SECS)));
            }
            None => fade(st, FADE_SECS),
            _ => {}
        },
        (None, None) => {
            if let Some(k) = area_key.filter(|k| has(k)) {
                let quiet = st.quiet_until.is_some_and(|t| now < t);
                if !quiet || st.last_area != Some(k) {
                    st.quiet_until = None;
                    start(st, k, false, now);
                }
            }
        }
    }

    // The game's music volume.
    if st.playing.is_some() {
        let g = world_gain();
        if (g - st.gain).abs() > 0.01 {
            crate::sound::music_gain(g);
            st.gain = g;
        }
    }
}
