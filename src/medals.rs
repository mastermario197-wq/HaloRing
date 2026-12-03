//! Halo 3's medals, as its announcer calls them (user, 2026-11-20: "make it to where the halo 3 medals
//! play with the amount of enemies you kill like 'double kill' 'triple kill'").
//!
//! - Multi-kills: each kill within MULTI_SECS of the one before adds one: Double Kill, Triple Kill,
//!   Overkill, Killtacular, Killtrocity, Killimanjaro, Killtastrophe, Killpocalypse, Killionaire (and
//!   Killionaire again past that), as Halo 3.
//! - Sprees: kills since Chief last died: Killing Spree 5, Killing Frenzy 10, Running Riot 15,
//!   Rampage 20, Untouchable 25, Invincible 30.
//!
//! The lines (keys "announcer:<name>") come with the quotes bank (Setup's quotes step, from Halo 3's
//! sfx.fsb). They play one after another, not over each other: a kill that is both a multi-kill and a
//! spree step calls the multi-kill first, as Halo 3 does. Only the player's kills of hostile
//! characters count (combat.rs: the mod's damage taking one to 0 HP).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eldenring::cs::{FieldInsHandle, WorldChrMan};
use fromsoftware_shared::FromStatic;

use crate::log;

/// A character the player hit counts as their kill if it is dead within this long (s) of the hit:
/// the game finishes many itself (held at 1 HP, then its own hit), assassinations end in the game's
/// throw (user, 2026-11-20: medals "inconsistent", "some count and some dont").
const TAG_SECS: f32 = 8.0;
/// Characters the player hit (when, and whether a friend), and the kills already counted.
static TAGGED: Mutex<Vec<(FieldInsHandle, Instant, bool)>> = Mutex::new(Vec::new());
static COUNTED: Mutex<Vec<(FieldInsHandle, Instant)>> = Mutex::new(Vec::new());

/// The player hit this character (game thread); `friend`: a friendly NPC (its death is a
/// betrayal, user 2026-11-20: "can friendly npcs play 'betrayal'").
pub fn tag(h: FieldInsHandle, friend: bool) {
    if let Ok(mut t) = TAGGED.lock() {
        let now = Instant::now();
        match t.iter_mut().find(|(x, _, _)| *x == h) {
            Some(e) => e.1 = now,
            None => t.push((h, now, friend)),
        }
    }
}

/// This character, hit by the player, is dead: one kill, counted once.
pub fn killed(h: FieldInsHandle) {
    {
        let Ok(mut c) = COUNTED.lock() else { return };
        c.retain(|(_, t)| t.elapsed().as_secs_f32() < 60.0);
        if c.iter().any(|(x, _)| *x == h) {
            return;
        }
        c.push((h, Instant::now()));
    }
    let friend = TAGGED.lock().ok().is_some_and(|mut t| {
        let f = t.iter().any(|(x, _, f)| *x == h && *f);
        t.retain(|(x, _, _)| *x != h);
        f
    });
    if friend {
        // Halo's betrayal: the announcer, no medal, the counts untouched.
        log("MEDALS: a friend killed: betrayal");
        if let Ok(mut st) = STATE.lock() {
            st.queue.push_back("betrayal");
        }
        return;
    }
    on_kill();
}

/// Tagged characters that have died since (game thread, every frame).
fn check_tagged() {
    let dead: Vec<FieldInsHandle> = {
        let Ok(mut t) = TAGGED.try_lock() else { return };
        t.retain(|(_, at, _)| at.elapsed().as_secs_f32() < TAG_SECS);
        if t.is_empty() {
            return;
        }
        let Ok(wcm) = (unsafe { WorldChrMan::instance() }) else { return };
        t.iter().filter(|(h, _, _)| wcm.chr_ins_by_handle(h).is_some_and(|c| c.modules.data.hp <= 0)).map(|(h, _, _)| *h).collect()
    };
    for h in dead {
        killed(h);
    }
}

/// Halo 3's multi-kill window (seconds from one kill to the next).
const MULTI_SECS: f32 = 4.0;
/// Gap between two announcer lines (their lines run 1.2 to 1.9 s).
const LINE_GAP: Duration = Duration::from_millis(1900);

const MULTI: [&str; 9] = [
    "double_kill",
    "triple_kill",
    "overkill",
    "killtacular",
    "killtrocity",
    "killimanjaro",
    "killtastrophe",
    "killpocalypse",
    "killionaire",
];
const SPREES: [(u32, &str); 6] = [
    (5, "killing_spree"),
    (10, "killing_frenzy"),
    (15, "running_riot"),
    (20, "rampage"),
    (25, "untouchable"),
    (30, "invincible"),
];

/// How long a medal stays on screen, and its pop in and fade out (s).
const SHOW_SECS: f32 = 3.0;
const POP_SECS: f32 = 0.15;
const FADE_SECS: f32 = 0.5;
/// Medals shown at once (the oldest go first).
const MAX_SHOWN: usize = 6;

struct State {
    shown: Vec<(&'static str, Instant)>,
    last_kill: Option<Instant>,
    chain: u32,
    spree: u32,
    dead: bool,
    queue: VecDeque<&'static str>,
    next_line: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { shown: Vec::new(), last_kill: None, chain: 0, spree: 0, dead: false, queue: VecDeque::new(), next_line: None });

/// A kill (game thread): the multi-kill and spree counts.
pub fn on_kill() {
    let Ok(mut st) = STATE.lock() else { return };
    let now = Instant::now();
    st.chain = match st.last_kill {
        Some(t) if now.duration_since(t).as_secs_f32() <= MULTI_SECS => st.chain + 1,
        _ => 1,
    };
    st.last_kill = Some(now);
    st.spree += 1;
    let mut said = Vec::new();
    if st.chain >= 2 {
        let line = MULTI[((st.chain - 2) as usize).min(MULTI.len() - 1)];
        // A multi-kill still waiting to be said gives way to this one (a fast chain is called as it
        // stands, not a line behind).
        st.queue.retain(|l| !MULTI.contains(l));
        st.queue.push_back(line);
        said.push(line);
    }
    if let Some((_, line)) = SPREES.iter().find(|(n, _)| *n == st.spree) {
        st.queue.push_back(line);
        said.push(line);
    }
    for line in &said {
        st.shown.push((line, now));
    }
    let excess = st.shown.len().saturating_sub(MAX_SHOWN);
    st.shown.drain(..excess);
    // Every kill, so missed ones can be told from kills without a medal.
    log(&format!(
        "MEDALS: kill {} in a row, {} since dying: {}",
        st.chain,
        st.spree,
        if said.is_empty() { "no medal".to_string() } else { said.join(", ") }
    ));
}

/// Game thread, every frame: plays queued lines, ends the spree when Chief dies.
pub fn tick() {
    check_tagged();
    let Ok(mut st) = STATE.try_lock() else { return };
    let dead = crate::death::active();
    if dead && !st.dead && st.spree > 0 {
        log(&format!("MEDALS: spree over at {} kills (Chief died)", st.spree));
        st.spree = 0;
        st.chain = 0;
        st.queue.clear();
    }
    st.dead = dead;
    let now = Instant::now();
    if st.next_line.is_some_and(|t| now < t) {
        return;
    }
    if let Some(line) = st.queue.pop_front() {
        crate::coop::announce(&[&format!("announcer:{line}")]);
        st.next_line = Some(now + LINE_GAP);
    }
}

/// The medals on screen now: (name, scale, opacity), oldest first. A medal pops in a little large,
/// settles, and fades out at the end, as Halo 3's do.
pub fn visible() -> Vec<(&'static str, f32, f32)> {
    let Ok(mut st) = STATE.try_lock() else { return Vec::new() };
    st.shown.retain(|(_, t)| t.elapsed().as_secs_f32() < SHOW_SECS);
    st.shown
        .iter()
        .map(|(name, t)| {
            let age = t.elapsed().as_secs_f32();
            let scale = if age < POP_SECS { 1.6 - 0.6 * age / POP_SECS } else { 1.0 };
            let alpha = ((SHOW_SECS - age) / FADE_SECS).clamp(0.0, 1.0) * (age / (POP_SECS * 0.5)).clamp(0.0, 1.0);
            (*name, scale, alpha)
        })
        .collect()
}
