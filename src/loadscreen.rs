//! Halo loading screens over Elden Ring's (user, 2026-11-14: "i also want transition screens to be like
//! halos. (itll show a random halo picture with a random halo quote showing)").
//!
//! Each of the game's loads (the title's Continue / Load Game, fast travel, death, the quit to the
//! title) gets one of the Master Chief Collection's own loading screens, picked at random, with a line
//! from the Halo quotes (quotes.rs; from the same game when it has some) and the game's name. Setup
//! writes the pictures from the player's MCC (H2Convert loadscreens: data\loadscreens\*.bc1, DXT1
//! 1920 x 1080). The next one is decoded on a thread of its own ahead of time, so a load never waits.
//!
//! A load is on screen while UI element 25 (Elden Ring's loading screen) or 6 (its art, from just
//! before until just after) is visible in CSMenuManImp::ui_states: seen in the UI log for loads from the
//! title and in the world. Off with "halo_loading_screens=0" in halomod_hud.txt.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use eldenring::cs::CSMenuManImp;
use fromsoftware_shared::FromStatic;

use crate::log;

const LOADING_UI: usize = 25;
const LOADING_ART_UI: usize = 6;
const FADE_IN_SECS: f32 = 0.25;
const FADE_OUT_SECS: f32 = 0.4;
/// Elden Ring's loading art is still fading out for about half a second after its UI element goes
/// (seen in a recording, 2026-11-14: "at the end u can see an elden ring one for a second"): the Halo
/// screen stays fully up that long before its own fade.
const HOLD_SECS: f32 = 0.6;

pub struct Picture {
    pub name: String,
    pub w: u32,
    pub h: u32,
    /// RGBA.
    pub px: Vec<u8>,
}

impl Picture {
    /// The game it's from: the quotes' key ("ce", "h2", "h3", ...) and its title.
    fn game(&self) -> (&'static str, &'static str) {
        match self.name.split('_').next().unwrap_or("") {
            "h1" => ("ce", "HALO: COMBAT EVOLVED"),
            "h2" => ("h2", "HALO 2"),
            "h3" => ("h3", "HALO 3"),
            "h3odst" => ("odst", "HALO 3: ODST"),
            "hreach" => ("reach", "HALO: REACH"),
            "h4" => ("h4", "HALO 4"),
            _ => ("", "HALO"),
        }
    }
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let text = std::fs::read_to_string(crate::paths::settings("hud")).unwrap_or_default();
        !text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "halo_loading_screens" && matches!(v.trim(), "0" | "false")))
    })
}

fn files() -> &'static Vec<PathBuf> {
    static F: OnceLock<Vec<PathBuf>> = OnceLock::new();
    F.get_or_init(|| {
        let dir = PathBuf::from(crate::paths::data("loadscreens"));
        let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bc1")).collect())
            .unwrap_or_default();
        v.sort();
        log(&format!("LOADSCREEN: {} Halo loading screens ({})", v.len(), dir.display()));
        v
    })
}

/// DXT1 blocks to RGBA.
fn decode_bc1(data: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![255u8; w * h * 4];
    let rgb = |c: u16| -> [f32; 3] {
        [((c >> 11) & 31) as f32 * 255.0 / 31.0, ((c >> 5) & 63) as f32 * 255.0 / 63.0, (c & 31) as f32 * 255.0 / 31.0]
    };
    let (bw, bh) = (w / 4, h / 4);
    for by in 0..bh {
        for bx in 0..bw {
            let o = (by * bw + bx) * 8;
            let Some(b) = data.get(o..o + 8) else { return out };
            let (c0, c1) = (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
            let (p0, p1) = (rgb(c0), rgb(c1));
            let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
            let pal: [[f32; 3]; 4] = if c0 > c1 {
                [p0, p1, [0, 1, 2].map(|k| mix(p0[k], p1[k], 1.0 / 3.0)), [0, 1, 2].map(|k| mix(p0[k], p1[k], 2.0 / 3.0))]
            } else {
                [p0, p1, [0, 1, 2].map(|k| mix(p0[k], p1[k], 0.5)), [0.0; 3]]
            };
            let bits = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            for k in 0..16 {
                let c = pal[((bits >> (2 * k)) & 3) as usize];
                let (x, y) = (bx * 4 + k % 4, by * 4 + k / 4);
                let p = (y * w + x) * 4;
                out[p] = c[0] as u8;
                out[p + 1] = c[1] as u8;
                out[p + 2] = c[2] as u8;
            }
        }
    }
    out
}

fn load(path: &PathBuf) -> Option<Picture> {
    let b = std::fs::read(path).ok()?;
    if b.len() < 12 || &b[0..4] != b"BC1\0" {
        return None;
    }
    let w = u32::from_le_bytes(b[4..8].try_into().ok()?);
    let h = u32::from_le_bytes(b[8..12].try_into().ok()?);
    if w == 0 || h == 0 || w % 4 != 0 || h % 4 != 0 || b.len() < 12 + (w * h / 2) as usize {
        return None;
    }
    let px = decode_bc1(&b[12..], w as usize, h as usize);
    let name = path.file_stem()?.to_string_lossy().into_owned();
    Some(Picture { name, w, h, px })
}

/// The next picture, decoded ahead.
static NEXT: Mutex<Option<Arc<Picture>>> = Mutex::new(None);
static DECODING: AtomicBool = AtomicBool::new(false);
static LAST_PICK: Mutex<Option<usize>> = Mutex::new(None);

/// Decodes a random picture for the next load (on a thread), unless one is ready.
pub fn prepare() {
    if !enabled() || NEXT.lock().map_or(true, |n| n.is_some()) || DECODING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new().name("halomod-loadscreen".into()).spawn(|| {
        let f = files();
        if !f.is_empty() {
            let mut i = crate::quotes::random_below(f.len());
            if let Ok(mut last) = LAST_PICK.lock() {
                if f.len() > 1 && *last == Some(i) {
                    i = (i + 1) % f.len();
                }
                *last = Some(i);
            }
            let t = Instant::now();
            match load(&f[i]) {
                Some(p) => {
                    log(&format!("LOADSCREEN: {} ready ({:.0} ms)", p.name, t.elapsed().as_secs_f32() * 1000.0));
                    if let Ok(mut n) = NEXT.lock() {
                        *n = Some(Arc::new(p));
                    }
                }
                None => log(&format!("LOADSCREEN: {} couldn't be read", f[i].display())),
            }
        }
        DECODING.store(false, Ordering::Release);
    });
}

pub struct LoadView {
    pub picture: Arc<Picture>,
    pub game: &'static str,
    pub quote: Option<(String, String)>,
    pub alpha: f32,
    /// Seconds since the load began (the busy marks' animation).
    pub t: f32,
}

struct Showing {
    picture: Arc<Picture>,
    game: &'static str,
    quote: Option<(String, String)>,
    since: Instant,
    ended: Option<Instant>,
}

static SHOWING: Mutex<Option<Showing>> = Mutex::new(None);

/// One of Elden Ring's loading screens is up.
fn loading() -> bool {
    unsafe { CSMenuManImp::instance() }.is_ok_and(|mm| {
        let vis = |i: usize| mm.ui_states.get(i).is_some_and(|s| s.visible());
        vis(LOADING_UI) || vis(LOADING_ART_UI)
    })
}

/// A load the mod knows is coming (the white light's "Return to entrance": input.rs): the Halo
/// screen goes up at once, over the game's question and Chief's warp animation, until the game's
/// own loading screen has come and gone (user, 2026-11-21: "can we remove the return to entrance
/// prompt and just make it go ahead and do it?"). Since when, and whether the real load began.
static FORCED: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
/// If no load comes (the warp didn't happen), the screen goes after this long.
const FORCE_MAX_SECS: f32 = 8.0;

/// Puts the Halo loading screen up now, for a load about to start.
pub fn show_now() {
    if let Ok(mut f) = FORCED.lock() {
        *f = Some((Instant::now(), false));
    }
    prepare();
    log("LOADSCREEN: up early (a load is coming)");
}

/// The early screen still holds (`real`: the game's loading screen is up this frame).
fn forced(real: bool) -> bool {
    let Ok(mut f) = FORCED.try_lock() else { return false };
    let Some((t, seen)) = f.as_mut() else { return false };
    if real {
        *seen = true;
    }
    if (*seen && !real) || t.elapsed().as_secs_f32() > FORCE_MAX_SECS {
        *f = None;
        return false;
    }
    true
}

/// The Halo loading screen to draw this frame (render thread), or None.
pub fn view() -> Option<LoadView> {
    if !enabled() {
        return None;
    }
    let real = loading();
    let now = forced(real) || real;
    let mut s = SHOWING.lock().ok()?;
    if now {
        match s.as_mut() {
            Some(sh) if sh.ended.is_none() => {}
            Some(sh) => {
                // Back before the fade out finished (one load straight after another): stays up.
                sh.ended = None;
            }
            None => {
                let Some(picture) = NEXT.lock().ok()?.take() else {
                    prepare();
                    return None;
                };
                let (key, game) = picture.game();
                let quote = crate::quotes::random_line(key);
                log(&format!("LOADSCREEN: showing {} ({})", picture.name, quote.as_ref().map_or("no quote".to_string(), |q| q.0.clone())));
                *s = Some(Showing { picture, game, quote, since: Instant::now(), ended: None });
            }
        }
    } else if let Some(sh) = s.as_mut() {
        if sh.ended.is_none() {
            sh.ended = Some(Instant::now());
        }
    }
    let sh = s.as_ref()?;
    let fade_in = (sh.since.elapsed().as_secs_f32() / FADE_IN_SECS).min(1.0);
    let alpha = match sh.ended {
        Some(e) => {
            let a = 1.0 - (e.elapsed().as_secs_f32() - HOLD_SECS).max(0.0) / FADE_OUT_SECS;
            if a <= 0.0 {
                *s = None;
                prepare();
                return None;
            }
            a.min(fade_in)
        }
        None => fade_in,
    };
    Some(LoadView { picture: sh.picture.clone(), game: sh.game, quote: sh.quote.clone(), alpha, t: sh.since.elapsed().as_secs_f32() })
}
