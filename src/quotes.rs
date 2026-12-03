//! "Listen to random Halo quote" at a terminal (restmenu.rs; user, 2026-11-11: "quotes between halo
//! and cortana to play randomly"): exchanges between Master Chief and Cortana from the Halo games,
//! their own voice lines with subtitles.
//!
//! Setup builds them from the player's own Master Chief Collection: sounds_quotes.bin (the lines,
//! keyed "quote:<n>") and quotes.txt, one exchange per block (blank lines between), one line each:
//! "<sound key>\t<speaker>\t<subtitle>". The lines of an exchange play one after another.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::log;

/// A short pause between two lines of an exchange (s).
const GAP_SECS: f32 = 0.35;
/// Lines without a sound show their subtitle this long (s).
const TEXT_ONLY_SECS: f32 = 3.0;

#[derive(Clone)]
struct Line {
    key: String,
    speaker: String,
    text: String,
}

struct Playing {
    lines: Vec<Line>,
    index: usize,
    /// When the current line ends.
    until: Instant,
    sound: Option<u64>,
}

static PLAYING: Mutex<Option<Playing>> = Mutex::new(None);
static LAST: Mutex<Option<usize>> = Mutex::new(None);
static NOTICE: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn exchanges() -> &'static Vec<Vec<Line>> {
    static Q: OnceLock<Vec<Vec<Line>>> = OnceLock::new();
    Q.get_or_init(|| {
        let path = crate::paths::data("quotes.txt");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut out = Vec::new();
        let mut cur = Vec::new();
        for l in text.lines() {
            if l.trim().is_empty() || l.starts_with('#') {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                continue;
            }
            let mut f = l.splitn(3, '\t');
            let (Some(key), Some(speaker), Some(t)) = (f.next(), f.next(), f.next()) else { continue };
            cur.push(Line { key: key.trim().to_string(), speaker: speaker.trim().to_string(), text: t.trim().to_string() });
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        log(&format!("QUOTES: {} exchanges ({path})", out.len()));
        out
    })
}

pub fn random_below(n: usize) -> usize {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let mut x = t ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x % n.max(1) as u64) as usize
}

/// Setup has built the quotes (the rest menu shows the option only then).
pub fn available() -> bool {
    !exchanges().is_empty()
}

/// A random single line for a loading screen (loadscreen.rs): its speaker and words, from `game`
/// ("ce", "h2", "h3") when that game has lines, else from any; neither too short nor too long.
pub fn random_line(game: &str) -> Option<(String, String)> {
    static LAST: Mutex<Option<String>> = Mutex::new(None);
    // A speaker's sentence can run over several lines (sound files): "Unfortunately for us both..." /
    // "I like crazy." (user, 2026-11-14: a loading screen showed only the first). Lines that end in
    // "..." or without a full stop take the speaker's next line in the exchange.
    let unfinished = |t: &str| t.ends_with("...") || !t.ends_with(['.', '!', '?', '"', '\'']);
    let mut units: Vec<(String, String, String)> = Vec::new(); // key, speaker, words
    for ex in exchanges() {
        let mut i = 0;
        while i < ex.len() {
            let (key, speaker) = (ex[i].key.clone(), ex[i].speaker.clone());
            let mut text = ex[i].text.clone();
            while unfinished(&text) && i + 1 < ex.len() && ex[i + 1].speaker == speaker && !ex[i + 1].text.is_empty() {
                i += 1;
                text = format!("{text} {}", ex[i].text);
            }
            units.push((key, speaker, text));
            i += 1;
        }
    }
    let ok = |u: &&(String, String, String)| !u.1.is_empty() && (28..=170).contains(&u.2.chars().count()) && u.2.is_ascii() && !unfinished(&u.2);
    let all: Vec<&(String, String, String)> = units.iter().filter(ok).collect();
    let own: Vec<&(String, String, String)> = all.iter().copied().filter(|u| u.0.split(':').nth(1) == Some(game)).collect();
    let pool = if own.is_empty() { all } else { own };
    if pool.is_empty() {
        return None;
    }
    let mut i = random_below(pool.len());
    if let Ok(mut last) = LAST.lock() {
        if pool.len() > 1 && last.as_deref() == Some(pool[i].0.as_str()) {
            i = (i + 1) % pool.len();
        }
        *last = Some(pool[i].0.clone());
    }
    Some((pool[i].1.clone(), pool[i].2.clone()))
}

/// Plays a random exchange (not the last one again).
pub fn play_random() {
    stop();
    let all = exchanges();
    if all.is_empty() {
        if let Ok(mut n) = NOTICE.lock() {
            *n = Some(("No Halo quotes found: run Setup.bat again".to_string(), Instant::now()));
        }
        return;
    }
    let mut i = random_below(all.len());
    if let Ok(mut last) = LAST.lock() {
        if all.len() > 1 && *last == Some(i) {
            i = (i + 1) % all.len();
        }
        *last = Some(i);
    }
    log(&format!("QUOTES: exchange {i} ({} lines)", all[i].len()));
    if let Ok(mut p) = PLAYING.lock() {
        *p = Some(Playing { lines: all[i].clone(), index: 0, until: Instant::now(), sound: None });
        start_line(p.as_mut().unwrap());
    }
}

fn start_line(p: &mut Playing) {
    let line = &p.lines[p.index];
    let secs = crate::sound::seconds(&line.key);
    p.sound = secs.and_then(|_| crate::sound::play_one(&line.key, crate::sound::At::Head, 1.0));
    let len = if p.sound.is_some() { secs.unwrap_or(TEXT_ONLY_SECS) } else { TEXT_ONLY_SECS };
    p.until = Instant::now() + Duration::from_secs_f32(len);
}

pub fn stop() {
    if let Ok(mut p) = PLAYING.lock() {
        if let Some(id) = p.as_ref().and_then(|p| p.sound) {
            crate::sound::stop(id);
        }
        *p = None;
    }
}

/// Every frame: the next line when one ends.
pub fn tick() {
    let Ok(mut g) = PLAYING.try_lock() else { return };
    let Some(p) = g.as_mut() else { return };
    let now = Instant::now();
    if now < p.until + Duration::from_secs_f32(GAP_SECS) {
        return;
    }
    p.index += 1;
    if p.index >= p.lines.len() {
        *g = None;
        return;
    }
    start_line(p);
}

/// The subtitle showing now ("CORTANA: ...").
pub fn subtitle() -> Option<String> {
    if let Ok(n) = NOTICE.try_lock() {
        if let Some((t, at)) = n.as_ref() {
            if at.elapsed().as_secs_f32() < TEXT_ONLY_SECS {
                return Some(t.clone());
            }
        }
    }
    let g = PLAYING.try_lock().ok()?;
    let p = g.as_ref()?;
    let l = p.lines.get(p.index)?;
    if Instant::now() > p.until {
        return None; // the gap between lines
    }
    // Halo: Combat Evolved keeps no subtitles: the speaker and the game.
    if l.text.is_empty() {
        return Some(format!("{} ({})", l.speaker.to_uppercase(), game_name(&l.key)));
    }
    Some(if l.speaker.is_empty() { l.text.clone() } else { format!("{}: {}", l.speaker.to_uppercase(), l.text) })
}

/// The game a quote's sound key ("quote:<game>:<name>") is from.
fn game_name(key: &str) -> &'static str {
    match key.split(':').nth(1).unwrap_or("") {
        "ce" => "HALO: COMBAT EVOLVED",
        "h2" => "HALO 2",
        "h3" => "HALO 3",
        "h4" => "HALO 4",
        _ => "HALO",
    }
}
