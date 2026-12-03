//! Halo 2 sounds: sounds.bin (built by `H2Convert sounds`) played through XAudio2.
//!
//! The audio engine lives on a thread of its own. Game threads only queue commands (play, move,
//! stop), so they never wait on XAudio2. World sounds are mono, panned and faded by distance from
//! the camera; first-person sounds (guns, animations, shield alarms) play as they are.
//!
//! Settings: C:\Users\Public\halomod_sound.txt, `enabled=0` turns sound off, `volume=<x>` scales
//! it (1 = as loud as Halo 2 mixed it). The game's master and effects volumes apply too.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::core::{s, w, HRESULT, Interface, PCWSTR};
use windows::Win32::Media::Audio::XAudio2::*;
use windows::Win32::Media::Audio::{AudioCategory_GameEffects, WAVEFORMATEX};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::log;

pub fn path() -> String {
    crate::paths::data("sounds.bin")
}
fn settings_path() -> String {
    crate::paths::settings("sound")
}
/// Voices playing at once; past this the oldest one-shot is cut.
const MAX_VOICES: usize = 64;
/// Idle voices kept per format for reuse.
const POOL_PER_FORMAT: usize = 12;

// ---------------------------------------------------------------------------
// The sound bank
// ---------------------------------------------------------------------------

struct Perm {
    /// The audio, in the mapped file: codec 1 = Halo 2's Xbox ADPCM (decoded when first played),
    /// 2 = 16-bit PCM stored 6 dB down (Halo 3 / ODST / Reach: MCC's full-scale guns clipped and
    /// came out noisy through ADPCM; played at PCM_LEVEL).
    data: &'static [u8],
    codec: u8,
}

/// Playback level of codec 2 (its PCM is stored at half level for headroom).
const PCM_LEVEL: f32 = 2.0;

impl Perm {
    fn pcm(&self, channels: usize) -> Vec<i16> {
        if self.codec == 2 {
            self.data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
        } else {
            decode_xbox_adpcm(self.data, channels)
        }
    }
    fn level(&self) -> f32 {
        if self.codec == 2 { PCM_LEVEL } else { 1.0 }
    }
    /// Long enough to play (one ADPCM block, or one PCM frame).
    fn playable(&self, channels: usize) -> bool {
        self.data.len() >= if self.codec == 2 { 2 * channels } else { 36 * channels }
    }
}

struct Sound {
    tag: String,
    rate: u32,
    channels: u16,
    perms: Vec<Perm>,
    /// The game's play limit for this sound (Halo 3 / ODST / Reach sound classes): at most this
    /// many copies at once; a new one cuts the oldest once that has played `preempt_ms`, else
    /// it's dropped. Reach: a gun's shot 2, its exterior tail 1 (200 ms).
    limit: Option<(u8, u16)>,
}

struct Bank {
    sounds: Vec<Sound>,
    /// Table key -> sound per index (None where the source had no sound).
    table: HashMap<String, Vec<Option<usize>>>,
}

struct Reader<'a> {
    b: &'a [u8],
    o: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.o + n > self.b.len() {
            return Err(format!("sounds.bin ends early (need {n} bytes at {})", self.o));
        }
        let s = &self.b[self.o..self.o + n];
        self.o += n;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn str(&mut self) -> Result<String, String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

fn parse(bytes: &'static [u8]) -> Result<Bank, String> {
    let mut r = Reader { b: bytes, o: 0 };
    if r.take(4)? != b"H2SN" {
        return Err("not a sounds.bin (bad magic)".into());
    }
    let version = r.u32()?;
    if version != 2 {
        return Err(format!("sounds.bin version {version}, expected 2 (rebuild with H2Convert sounds)"));
    }
    let count = r.u32()? as usize;
    let mut sounds = Vec::with_capacity(count);
    let mut by_tag = HashMap::new();
    for _ in 0..count {
        let tag = r.str()?;
        let rate = r.u32()?;
        let channels = r.u16()?.max(1);
        let np = r.u16()? as usize;
        let mut perms = Vec::with_capacity(np);
        for _ in 0..np {
            let _name = r.str()?;
            let _frames = r.u32()?;
            let codec = r.take(1)?[0];
            let n = r.u32()? as usize;
            let data = r.take(n)?;
            if codec != 1 && codec != 2 {
                return Err(format!("{tag}: unknown codec {codec}"));
            }
            perms.push(Perm { data, codec });
        }
        by_tag.insert(tag.clone(), sounds.len());
        sounds.push(Sound { tag, rate, channels, perms, limit: None });
    }
    let entries = r.u32()? as usize;
    let mut table = HashMap::new();
    for _ in 0..entries {
        let key = r.str()?;
        let n = r.u16()? as usize;
        let mut list = Vec::with_capacity(n);
        for _ in 0..n {
            let tag = r.str()?;
            list.push(by_tag.get(&tag).copied());
        }
        table.insert(key, list);
    }
    // Optional: the sounds' play limits (H2Convert sounds_h3 / _odst / _reach).
    if bytes.len() - r.o >= 8 && &bytes[r.o..r.o + 4] == b"LIMS" {
        r.take(4)?;
        for _ in 0..r.u32()? {
            let tag = r.str()?;
            let max = r.take(1)?[0];
            let pre = r.u16()?;
            if let Some(&i) = by_tag.get(&tag) {
                sounds[i].limit = Some((max, pre));
            }
        }
    }
    if r.o != bytes.len() {
        return Err(format!("sounds.bin has {} unread bytes", bytes.len() - r.o));
    }
    Ok(Bank { sounds, table })
}

/// Adds the other games' banks (sounds_ce.bin, ...): their sounds after these, their table keys
/// pointing at them.
fn with_extras(mut bank: Bank) -> Bank {
    let mut extras = crate::vmdata::extra_files(&path(), "sounds_", ".bin");
    // Halo 2's main menu music (H2Convert menumusic), for Elden Ring's title menu (menumusic.rs).
    let menu = std::path::Path::new(&path()).with_file_name("sounds_menu.bin");
    if menu.exists() {
        extras.push(menu.to_string_lossy().into_owned());
    }
    // The Halo music for Elden Ring's soundtrack (H2Convert music; music.rs).
    let music = std::path::Path::new(&path()).with_file_name("sounds_music.bin");
    if music.exists() {
        extras.push(music.to_string_lossy().into_owned());
    }
    // The other games' menu music, with their menus behind the title (H2Convert titlemusic; menumusic.rs).
    let title = std::path::Path::new(&path()).with_file_name("sounds_title.bin");
    if title.exists() {
        extras.push(title.to_string_lossy().into_owned());
    }
    // Master Chief and Cortana's exchanges, for the terminals' rest menu (H2Convert quotes; quotes.rs).
    let quotes = std::path::Path::new(&path()).with_file_name("sounds_quotes.bin");
    if quotes.exists() {
        extras.push(quotes.to_string_lossy().into_owned());
    }
    for extra in extras {
        match crate::mapped::map_file(&extra).and_then(parse) {
            Ok(other) => {
                let off = bank.sounds.len();
                bank.sounds.extend(other.sounds);
                for (key, list) in other.table {
                    bank.table.insert(key, list.into_iter().map(|i| i.map(|i| i + off)).collect());
                }
                log(&format!("SOUND: added {extra}"));
            }
            Err(e) => log(&format!("SOUND: {extra}: {e}")),
        }
    }
    bank
}

static BANK: OnceLock<Bank> = OnceLock::new();
/// Set once the engine is running; until then every call is a no-op.
static TX: OnceLock<Sender<Cmd>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static RNG: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

fn rand_below(n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let mut x = RNG.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    RNG.store(x, Ordering::Relaxed);
    (x % n as u64) as usize
}

// ---------------------------------------------------------------------------
// Public API (any thread)
// ---------------------------------------------------------------------------

/// Where a sound plays.
#[derive(Clone, Copy, Debug)]
pub enum At {
    /// First person / interface: not positioned.
    Head,
    /// A point in the world (metres). Full volume within `near`, fading with distance, silent
    /// past `far`.
    World { pos: [f32; 3], near: f32, far: f32 },
}

enum Cmd {
    Play { id: u64, sound: usize, perm: usize, at: At, gain: f32, looping: bool },
    Move { id: u64, pos: [f32; 3] },
    /// `tail`: let a loop finish its current pass instead of cutting it.
    Stop { id: u64, tail: bool },
    /// Playback speed (1 = as recorded; 0.5..2).
    Pitch { id: u64, ratio: f32 },
    /// Music: `intro` once, then `looped`'s permutations at random, back to back (a Halo looping
    /// sound's track), until `MusicStop`.
    Music { intro: Option<usize>, looped: usize, gain: f32, in_order: bool },
    MusicGain { gain: f32 },
    /// Fades the music out over `fade` seconds.
    MusicStop { fade: f32 },
}

fn send(c: Cmd) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(c);
    }
}

fn entry(key: &str) -> Option<&'static [Option<usize>]> {
    let table = &BANK.get()?.table;
    if let Some(v) = table.get(key) {
        return Some(v.as_slice());
    }
    // A gun without its own sounds yet ("weapon:h3_smg:fire") borrows another gun's ("sounds=" in
    // its weapons file: "weapon:smg:fire").
    let rest = key.strip_prefix("weapon:")?;
    let (gun, what) = rest.split_once(':')?;
    let w = crate::h2data::weapons().iter().find(|w| w.key == gun)?;
    if w.sounds.is_empty() || w.sounds == gun {
        return None;
    }
    table.get(&format!("weapon:{}:{what}", w.sounds)).map(|v| v.as_slice())
}

fn start_sound(sound: usize, at: At, gain: f32, looping: bool) -> Option<u64> {
    TX.get()?;
    let s = &BANK.get()?.sounds[sound];
    if s.perms.is_empty() {
        return None;
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    send(Cmd::Play { id, sound, perm: rand_below(s.perms.len()), at, gain, looping });
    Some(id)
}

/// True when the table has a sound under `key`.
pub fn has(key: &str) -> bool {
    entry(key).is_some_and(|l| l.iter().any(Option::is_some))
}

/// True when the table has a sound under exactly `key` (not borrowed from a "sounds=" partner).
pub fn has_own(key: &str) -> bool {
    BANK.get().and_then(|b| b.table.get(key)).is_some_and(|l| l.iter().any(Option::is_some))
}

/// Plays every sound the table lists under `key` (a gun's shot and its shell ejection), each a
/// random permutation.
pub fn play(key: &str, at: At, gain: f32) {
    if let Some(list) = entry(key) {
        for s in list.iter().flatten() {
            start_sound(*s, at, gain, false);
        }
    }
}

/// Plays the `index`th sound under `key` (animation sound events index the graph's sound list).
pub fn play_index(key: &str, index: usize, at: At, gain: f32) {
    if let Some(Some(s)) = entry(key).and_then(|l| l.get(index)) {
        start_sound(*s, at, gain, false);
    }
}

/// Plays the first sound under `key` once, returning a handle to cut it short with `stop`.
pub fn play_one(key: &str, at: At, gain: f32) -> Option<u64> {
    let s = entry(key)?.iter().flatten().next()?;
    start_sound(*s, at, gain, false)
}

/// How long the first sound under `key` plays (its first permutation), in seconds.
pub fn seconds(key: &str) -> Option<f32> {
    let s = &BANK.get()?.sounds[(*entry(key)?.iter().flatten().next()?)];
    let p = s.perms.first()?;
    let ch = s.channels.max(1) as usize;
    let frames = if p.codec == 2 { p.data.len() / 2 / ch } else { p.data.len() / 36 / ch * 64 };
    Some(frames as f32 / s.rate.max(1) as f32)
}

/// Starts the first sound under `key` looping; stop it with `stop`. A looping world sound that
/// stops being moved for a second ends by itself (its owner is gone).
pub fn play_loop(key: &str, at: At, gain: f32) -> Option<u64> {
    let s = entry(key)?.iter().flatten().next()?;
    start_sound(*s, at, gain, true)
}

/// Starts the `index`th sound under `key` looping (an engine's left or right track).
pub fn play_loop_index(key: &str, index: usize, at: At, gain: f32) -> Option<u64> {
    let s = (*entry(key)?.get(index)?)?;
    start_sound(s, at, gain, true)
}

/// Changes a playing sound's speed and pitch (engines rev with speed).
pub fn set_pitch(id: u64, ratio: f32) {
    send(Cmd::Pitch { id, ratio });
}

/// Moves a playing world sound.
pub fn move_to(id: u64, pos: [f32; 3]) {
    send(Cmd::Move { id, pos });
}

/// Stops a sound now.
pub fn stop(id: u64) {
    send(Cmd::Stop { id, tail: false });
}

/// Ends a loop after its current pass.
pub fn finish(id: u64) {
    send(Cmd::Stop { id, tail: true });
}

/// True once the engine is running (sounds play).
pub fn ready() -> bool {
    TX.get().is_some() && BANK.get().is_some()
}

/// Starts music: the first sound under `intro` once, then the first under `looped`, a random
/// permutation after another. False when the bank has no `looped`.
pub fn music_start(intro: &str, looped: &str, gain: f32) -> bool {
    let Some(l) = entry(looped).and_then(|l| l.iter().flatten().next().copied()) else { return false };
    let i = entry(intro).and_then(|l| l.iter().flatten().next().copied());
    send(Cmd::Music { intro: i, looped: l, gain, in_order: false });
    true
}

/// Starts music whose permutations are one suite's pieces: played in order, round and round (each
/// game's menu suite: menumusic.rs). False when the bank has no `looped`.
pub fn music_start_in_order(looped: &str, gain: f32) -> bool {
    let Some(l) = entry(looped).and_then(|l| l.iter().flatten().next().copied()) else { return false };
    send(Cmd::Music { intro: None, looped: l, gain, in_order: true });
    true
}

/// The music's volume (the game's music volume, etc.).
pub fn music_gain(gain: f32) {
    send(Cmd::MusicGain { gain });
}

/// Fades the music out.
pub fn music_stop(fade: f32) {
    send(Cmd::MusicStop { fade });
}

/// What a music piece is to `seamless`: the lead-in, or a loop piece (`only`: the track's one loop
/// piece, which repeats itself).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    Intro,
    Loop { only: bool },
}

/// Below this (-50 dB) a music sample counts as silence.
const MUSIC_QUIET: u16 = 100;
/// Silence at a piece's start or end longer than this is cut (shorter is part of the music).
const MUSIC_GAP_SECS: f32 = 0.15;
/// Kept of a cut silence, faded, so the cut doesn't click.
const MUSIC_EDGE_SECS: f32 = 0.02;
/// A one-piece track that ends in a pause this long is a song: its ending is blended into its start.
const MUSIC_SONG_PAUSE_SECS: f32 = 0.5;
/// That blend's length (at most a quarter of the piece).
const MUSIC_BLEND_SECS: f32 = 4.0;

/// Music pieces made to chain without gaps (user, 2026-11-11: "you can tell when the track loops or
/// theres a few seconds where the music stops before restarting. can we try to make the music
/// seamless?"). Measured (sound.rs music_gaps test): Halo CE's pieces end in ~0.4 s of digital
/// silence (every seam dropped out), and the one-piece tracks are songs that fade into 1-7 s of
/// silence and start again from the top. Silence over MUSIC_GAP_SECS at either end is cut; a
/// one-piece song's last MUSIC_BLEND_SECS are blended (equal power) over its first, so each repeat
/// flows out of the last. Returns the samples and what was done (None: unchanged).
fn seamless(pcm: Vec<i16>, ch: usize, rate: u32, piece: Piece) -> (Vec<i16>, Option<String>) {
    let ch = ch.max(1);
    let frames = pcm.len() / ch;
    let secs = |n: usize| n as f32 / rate.max(1) as f32;
    let frames_of = |s: f32| (s * rate as f32) as usize;
    if frames < frames_of(2.0) {
        return (pcm, None);
    }
    let loud = |f: usize| pcm[f * ch..f * ch + ch].iter().any(|x| x.unsigned_abs() > MUSIC_QUIET);
    let Some(first) = (0..frames).find(|&f| loud(f)) else { return (pcm, None) };
    let last = (0..frames).rev().find(|&f| loud(f)).unwrap_or(frames - 1) + 1;
    let (lead, trail) = (first, frames - last);
    let gap = frames_of(MUSIC_GAP_SECS);
    let edge = frames_of(MUSIC_EDGE_SECS);
    // The lead-in keeps its start (the music begins from quiet anyway); every piece loses a long
    // silence at its end, loop pieces at their start too.
    let start = if piece != Piece::Intro && lead > gap { first.saturating_sub(edge) } else { 0 };
    let end = if trail > gap { (last + edge).min(frames) } else { frames };
    let song = matches!(piece, Piece::Loop { only: true }) && secs(lead.max(trail)) > MUSIC_SONG_PAUSE_SECS;
    if start == 0 && end == frames && !song {
        return (pcm, None);
    }
    let mut out: Vec<i16> = pcm[start * ch..end * ch].to_vec();
    let n = out.len() / ch;
    let fade = |out: &mut Vec<i16>, f: usize, g: f32| {
        for c in 0..ch {
            let s = &mut out[f * ch + c];
            *s = (*s as f32 * g) as i16;
        }
    };
    if !song {
        // Short fades over the kept edges.
        for f in 0..edge.min(n) {
            let g = f as f32 / edge.max(1) as f32;
            if start > 0 {
                fade(&mut out, f, g);
            }
            if end < frames {
                fade(&mut out, n - 1 - f, g);
            }
        }
        return (out, Some(format!("cut {:.2} s of silence at the start, {:.2} s at the end", secs(start), secs(frames - end))));
    }
    // The song: its last `b` frames over its first, then dropped from the end.
    let b = frames_of(MUSIC_BLEND_SECS).min(n / 4).max(1);
    let tail: Vec<i16> = out[(n - b) * ch..].to_vec();
    for f in 0..b {
        let a = f as f32 / b as f32 * std::f32::consts::FRAC_PI_2;
        let (gin, gout) = (a.sin(), a.cos());
        for c in 0..ch {
            let i = f * ch + c;
            out[i] = (out[i] as f32 * gin + tail[i] as f32 * gout).round().clamp(-32768.0, 32767.0) as i16;
        }
    }
    out.truncate((n - b) * ch);
    (
        out,
        Some(format!(
            "a song: cut {:.2} s of silence at the start and {:.2} s at the end, its last {:.1} s blended into its start",
            secs(start),
            secs(frames - end),
            secs(b)
        )),
    )
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

struct Settings {
    enabled: bool,
    volume: f32,
}

fn read_settings() -> Settings {
    let mut s = Settings { enabled: true, volume: 1.0 };
    if let Ok(text) = std::fs::read_to_string(settings_path()) {
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "enabled" => s.enabled = v.trim() != "0",
                "volume" => s.volume = v.trim().parse::<f32>().unwrap_or(1.0).clamp(0.0, 4.0),
                _ => {}
            }
        }
    }
    s
}

// ---------------------------------------------------------------------------
// The engine (its own thread)
// ---------------------------------------------------------------------------

/// Loads sounds.bin and starts the audio thread.
pub fn start() {
    let settings = read_settings();
    if !settings.enabled {
        log("SOUND: off (enabled=0 in halomod_sound.txt)");
        return;
    }
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("halomod-sound".into()).spawn(move || {
        let t0 = Instant::now();
        let bank = match crate::mapped::with_retries("SOUND", 12, 5, || crate::mapped::map_file(path()).and_then(parse).map(with_extras)) {
            Ok(b) => b,
            Err(e) => {
                log(&format!("SOUND: could not load {}: {e}", path()));
                return;
            }
        };
        let (n, keys) = (bank.sounds.len(), bank.table.len());
        let _ = BANK.set(bank);
        let mut engine = match unsafe { Engine::new(settings.volume) } {
            Ok(e) => e,
            Err(e) => {
                log(&format!("SOUND: XAudio2 failed: {e}"));
                return;
            }
        };
        let _ = TX.set(tx);
        log(&format!(
            "SOUND: {n} Halo 2 sounds, {keys} cues, {} output channels, ready in {:.1} s",
            engine.out,
            t0.elapsed().as_secs_f32()
        ));
        engine.run(rx);
    });
    if let Err(e) = spawned {
        log(&format!("SOUND: could not start the audio thread: {e}"));
    }
}

struct Voice {
    id: u64,
    /// The bank sound playing (for its play limit) and when it started.
    sound: usize,
    born: Instant,
    v: IXAudio2SourceVoice,
    format: (u16, u32),
    channels: u16,
    at: At,
    gain: f32,
    looping: bool,
    /// Stopped: waiting for XAudio2 to let go of its buffer before reuse.
    stopping: bool,
    /// Fading out before it stops (since when): a cut mid-sound clicks, and Reach's guns cut their
    /// older shots ~20 times a second (user, 2026-11-01: "halo reach sounds bugged").
    fade: Option<Instant>,
    /// Started or last moved.
    touched: Instant,
}

/// How long a cut sound fades out before it stops (s).
const FADE_SECS: f32 = 0.04;

/// Fades a voice out and stops it after FADE_SECS (Engine::update); it no longer counts as playing.
fn fade_out(v: &mut Voice) {
    if v.fade.is_none() && !v.stopping {
        v.fade = Some(Instant::now());
        let _ = unsafe { v.v.SetVolume(0.5, XAUDIO2_COMMIT_NOW) };
    }
    v.stopping = true;
    v.id = 0;
}

struct Engine {
    /// Samples copied out of the mapped file on first play (XAudio2 wants them aligned), by
    /// (sound, permutation). Never freed while voices may use them.
    cache: HashMap<(usize, usize), Box<[i16]>>,
    xa: IXAudio2,
    master: IXAudio2MasteringVoice,
    out: u32,
    live: Vec<Voice>,
    pool: HashMap<(u16, u32), Vec<IXAudio2SourceVoice>>,
    user_volume: f32,
    master_volume: f32,
    last_volume_check: Option<Instant>,
    music: Option<Music>,
}

/// The music playing: one voice, the next part queued behind the current one so there is no gap.
struct Music {
    v: IXAudio2SourceVoice,
    looped: usize,
    last: Option<usize>,
    gain: f32,
    /// Fading out: (since, seconds).
    fade: Option<(Instant, f32)>,
    /// Cache entries it decoded (dropped with it: the menu music is ~60 MB as samples).
    parts: Vec<(usize, usize)>,
    /// Its pieces play in order (a menu suite), not at random.
    in_order: bool,
}

type CreateWithVersionInfo = unsafe extern "system" fn(*mut *mut c_void, u32, u32, u32) -> HRESULT;
type Create = unsafe extern "system" fn(*mut *mut c_void, u32, u32) -> HRESULT;
type CreateFx = unsafe extern "system" fn(*const windows::core::GUID, *mut *mut c_void, *const c_void, u32) -> HRESULT;

/// XAudio2's own mastering limiter on the output: several loud gun sounds at once (Reach's
/// shots peak at full scale on their own) no longer hard-clip into crackle at the device.
unsafe fn add_limiter(master: &IXAudio2MasteringVoice, channels: u32) -> Result<(), String> {
    let lib = unsafe { LoadLibraryW(w!("xaudio2_9.dll")) }.map_err(|e| e.to_string())?;
    let f = unsafe { GetProcAddress(lib, s!("CreateFX")) }.ok_or("xaudio2_9.dll has no CreateFX")?;
    let f: CreateFx = unsafe { std::mem::transmute(f) };
    let mut raw: *mut c_void = std::ptr::null_mut();
    unsafe { f(&FXMasteringLimiter, &mut raw, std::ptr::null(), 0) }.ok().map_err(|e| e.to_string())?;
    if raw.is_null() {
        return Err("CreateFX returned nothing".into());
    }
    let fx = unsafe { windows::core::IUnknown::from_raw(raw) };
    let mut desc = XAUDIO2_EFFECT_DESCRIPTOR { pEffect: std::mem::ManuallyDrop::new(Some(fx)), InitialState: true.into(), OutputChannels: channels };
    let chain = XAUDIO2_EFFECT_CHAIN { EffectCount: 1, pEffectDescriptors: &mut desc };
    let r = unsafe { master.SetEffectChain(Some(&chain)) };
    // XAudio2 keeps its own reference.
    drop(std::mem::ManuallyDrop::into_inner(unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(desc.pEffect)) }));
    r.map_err(|e| e.to_string())?;
    let p = FXMASTERINGLIMITER_PARAMETERS { Release: FXMASTERINGLIMITER_DEFAULT_RELEASE, Loudness: FXMASTERINGLIMITER_DEFAULT_LOUDNESS };
    unsafe { master.SetEffectParameters(0, &p as *const _ as *const c_void, std::mem::size_of::<FXMASTERINGLIMITER_PARAMETERS>() as u32, XAUDIO2_COMMIT_NOW) }
        .map_err(|e| e.to_string())
}

/// XAudio2 2.9 (in Windows 10 and 11), loaded by hand so a missing DLL can't stop the mod loading.
unsafe fn create_xaudio2() -> Result<IXAudio2, String> {
    let lib = unsafe { LoadLibraryW(w!("xaudio2_9.dll")) }.map_err(|e| format!("xaudio2_9.dll: {e}"))?;
    let mut raw: *mut c_void = std::ptr::null_mut();
    let hr = if let Some(f) = unsafe { GetProcAddress(lib, s!("XAudio2CreateWithVersionInfo")) } {
        let f: CreateWithVersionInfo = unsafe { std::mem::transmute(f) };
        unsafe { f(&mut raw, 0, XAUDIO2_DEFAULT_PROCESSOR, 0x0A00_0000) }
    } else if let Some(f) = unsafe { GetProcAddress(lib, s!("XAudio2Create")) } {
        let f: Create = unsafe { std::mem::transmute(f) };
        unsafe { f(&mut raw, 0, XAUDIO2_DEFAULT_PROCESSOR) }
    } else {
        return Err("xaudio2_9.dll has no XAudio2Create".into());
    };
    hr.ok().map_err(|e| e.to_string())?;
    if raw.is_null() {
        return Err("XAudio2Create returned nothing".into());
    }
    Ok(unsafe { IXAudio2::from_raw(raw) })
}

impl Engine {
    unsafe fn new(user_volume: f32) -> Result<Engine, String> {
        // The mastering voice opens the audio device through COM, on this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let xa = unsafe { create_xaudio2() }?;
        let mut master = None;
        unsafe { xa.CreateMasteringVoice(&mut master, 0, 0, 0, PCWSTR::null(), None, AudioCategory_GameEffects) }
            .map_err(|e| format!("mastering voice: {e}"))?;
        let master = master.ok_or("no mastering voice")?;
        let out = unsafe { master.GetVoiceDetails() }.InputChannels.max(1);
        match unsafe { add_limiter(&master, out) } {
            Ok(()) => log("SOUND: mastering limiter on"),
            Err(e) => log(&format!("SOUND: no mastering limiter ({e})")),
        }
        let mut e = Engine {
            cache: HashMap::new(),
            xa,
            master,
            out,
            live: Vec::new(),
            pool: HashMap::new(),
            user_volume,
            master_volume: -1.0,
            last_volume_check: None,
            music: None,
        };
        e.update_volume();
        Ok(e)
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        loop {
            match rx.recv_timeout(Duration::from_millis(15)) {
                Ok(c) => {
                    self.handle(c);
                    while let Ok(c) = rx.try_recv() {
                        self.handle(c);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.update();
        }
    }

    /// The game's master and effects volumes (0..10 each) times ours.
    fn update_volume(&mut self) {
        let now = Instant::now();
        if self.last_volume_check.is_some_and(|t| now.duration_since(t) < Duration::from_millis(500)) {
            return;
        }
        self.last_volume_check = Some(now);
        let v = self.user_volume * crate::eldenhud::effects_volume().unwrap_or(1.0);
        if (v - self.master_volume).abs() > 1e-3 {
            self.master_volume = v;
            let _ = unsafe { self.master.SetVolume(v, XAUDIO2_COMMIT_NOW) };
        }
    }

    fn voice_for(&mut self, channels: u16, rate: u32) -> Option<IXAudio2SourceVoice> {
        if let Some(v) = self.pool.get_mut(&(channels, rate)).and_then(|p| p.pop()) {
            // A faded voice comes back silent.
            let _ = unsafe { v.SetVolume(1.0, XAUDIO2_COMMIT_NOW) };
            return Some(v);
        }
        let format = WAVEFORMATEX {
            wFormatTag: 1, // PCM
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * channels as u32 * 2,
            nBlockAlign: channels * 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut v = None;
        let r = unsafe {
            self.xa.CreateSourceVoice(&mut v, &format, 0, XAUDIO2_DEFAULT_FREQ_RATIO, None::<&IXAudio2VoiceCallback>, None, None)
        };
        if let Err(e) = r {
            log(&format!("SOUND: could not create a voice ({channels} ch, {rate} Hz): {e}"));
            return None;
        }
        v
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Play { id, sound, perm, at, gain, looping } => {
                let Some(bank) = BANK.get() else { return };
                let s = &bank.sounds[sound];
                let Some(p) = s.perms.get(perm) else { return };
                if !p.playable(s.channels as usize) {
                    return;
                }
                let channels = s.channels as usize;
                let gain = gain * p.level();
                let pcm = self.cache.entry((sound, perm)).or_insert_with(|| p.pcm(channels).into_boxed_slice());
                let (data, bytes) = (pcm.as_ptr() as *const u8, (pcm.len() * 2) as u32);
                // The game's limit for this sound: past it, the oldest copy is cut (once it has
                // played the preemption time) or the new one is dropped.
                if let (Some((max, pre)), false) = (s.limit, looping) {
                    let mut same: Vec<usize> = (0..self.live.len()).filter(|&i| self.live[i].sound == sound && !self.live[i].stopping && !self.live[i].looping).collect();
                    if same.len() >= max as usize {
                        same.sort_by_key(|&i| self.live[i].born);
                        let old = &mut self.live[same[0]];
                        if old.born.elapsed().as_millis() < pre as u128 {
                            return;
                        }
                        fade_out(old);
                    }
                }
                // Too many at once: cut the oldest one-shot.
                if self.live.iter().filter(|v| !v.stopping).count() >= MAX_VOICES {
                    if let Some(old) = self.live.iter_mut().find(|v| !v.looping && !v.stopping) {
                        fade_out(old);
                    }
                }
                let Some(v) = self.voice_for(s.channels, s.rate) else { return };
                let buffer = XAUDIO2_BUFFER {
                    Flags: XAUDIO2_END_OF_STREAM,
                    AudioBytes: bytes,
                    pAudioData: data,
                    PlayBegin: 0,
                    PlayLength: 0,
                    LoopBegin: 0,
                    LoopLength: 0,
                    LoopCount: if looping { XAUDIO2_LOOP_INFINITE } else { 0 },
                    pContext: std::ptr::null_mut(),
                };
                let voice = Voice {
                    id,
                    sound,
                    born: Instant::now(),
                    v,
                    format: (s.channels, s.rate),
                    channels: s.channels,
                    at,
                    gain,
                    looping,
                    stopping: false,
                    fade: None,
                    touched: Instant::now(),
                };
                let cam = crate::combat::camera_snap();
                self.apply_mix(&voice, cam.as_ref());
                unsafe {
                    let _ = voice.v.SetFrequencyRatio(1.0, XAUDIO2_COMMIT_NOW);
                    if let Err(e) = voice.v.SubmitSourceBuffer(&buffer, None) {
                        log(&format!("SOUND: {}: {e}", s.tag));
                        voice.v.DestroyVoice();
                        return;
                    }
                    let _ = voice.v.Start(0, XAUDIO2_COMMIT_NOW);
                }
                self.live.push(voice);
            }
            Cmd::Move { id, pos } => {
                if let Some(v) = self.live.iter_mut().find(|v| v.id == id) {
                    if let At::World { near, far, .. } = v.at {
                        v.at = At::World { pos, near, far };
                    }
                    v.touched = Instant::now();
                }
            }
            Cmd::Pitch { id, ratio } => {
                if let Some(v) = self.live.iter().find(|v| v.id == id) {
                    let _ = unsafe { v.v.SetFrequencyRatio(ratio.clamp(0.5, 2.0), XAUDIO2_COMMIT_NOW) };
                }
            }
            Cmd::Music { intro, looped, gain, in_order } => {
                self.music_end();
                let Some(bank) = BANK.get() else { return };
                let s = &bank.sounds[looped];
                if s.perms.is_empty() {
                    return;
                }
                let format = (s.channels, s.rate);
                let Some(v) = self.voice_for(s.channels, s.rate) else { return };
                let out = self.out as usize;
                let src = s.channels as usize;
                let mut m = vec![0.0f32; src * out];
                if out == 1 {
                    m.iter_mut().for_each(|x| *x = 1.0 / src as f32);
                } else if src == 1 {
                    m[0] = 1.0;
                    m[1] = 1.0;
                } else {
                    m[0] = 1.0;
                    m[1 + src] = 1.0;
                }
                unsafe {
                    let _ = v.SetOutputMatrix(&self.master, src as u32, out as u32, m.as_ptr(), XAUDIO2_COMMIT_NOW);
                    let _ = v.SetFrequencyRatio(1.0, XAUDIO2_COMMIT_NOW);
                    let _ = v.SetVolume(gain, XAUDIO2_COMMIT_NOW);
                }
                self.music = Some(Music { v, looped, last: None, gain, fade: None, parts: Vec::new(), in_order });
                if let Some(i) = intro.filter(|&i| (bank.sounds[i].channels, bank.sounds[i].rate) == format) {
                    self.music_queue(i, 0);
                }
                self.music_fill();
                if let Some(m) = &self.music {
                    let _ = unsafe { m.v.Start(0, XAUDIO2_COMMIT_NOW) };
                }
                log(&format!("SOUND: music started ({})", s.tag));
            }
            Cmd::MusicGain { gain } => {
                if let Some(m) = self.music.as_mut() {
                    m.gain = gain;
                    if m.fade.is_none() {
                        let _ = unsafe { m.v.SetVolume(gain, XAUDIO2_COMMIT_NOW) };
                    }
                }
            }
            Cmd::MusicStop { fade } => {
                if let Some(m) = self.music.as_mut() {
                    if m.fade.is_none() {
                        m.fade = Some((Instant::now(), fade.max(0.01)));
                        log("SOUND: music fading out");
                    }
                }
            }
            Cmd::Stop { id, tail } => {
                if let Some(v) = self.live.iter_mut().find(|v| v.id == id) {
                    unsafe {
                        if tail && v.looping {
                            let _ = v.v.ExitLoop(XAUDIO2_COMMIT_NOW);
                        } else {
                            fade_out(v);
                        }
                    }
                    v.id = 0;
                }
            }
        }
    }

    /// Volume per output channel: world sounds fade with distance and pan left/right from the
    /// camera; the rest play centred. Only the front left/right speakers are used.
    fn apply_mix(&self, v: &Voice, cam: Option<&crate::combat::CamSnap>) {
        let (gain, pan) = match (v.at, cam) {
            (At::World { pos, near, far }, Some(c)) => spatial(c.eye, c.right, pos, near, far),
            (At::World { .. }, None) => (0.0, 0.0),
            (At::Head, _) => (1.0, 0.0),
        };
        let g = gain * v.gain;
        let (l, r) = ((1.0 - pan).min(1.0) * g, (1.0 + pan).min(1.0) * g);
        let src = v.channels as usize;
        let out = self.out as usize;
        let mut m = vec![0.0f32; src * out];
        if out == 1 {
            for s in 0..src {
                m[s] = g / src as f32;
            }
        } else if src == 1 {
            m[0] = l;
            m[1] = r;
        } else {
            // Stereo: left to front left, right to front right.
            m[0] = l;
            m[1 + src] = r;
        }
        let _ = unsafe { v.v.SetOutputMatrix(&self.master, src as u32, out as u32, m.as_ptr(), XAUDIO2_COMMIT_NOW) };
    }

    /// Queues one part of the music (decoded once, kept while the music plays).
    fn music_queue(&mut self, sound: usize, perm: usize) {
        let Some(bank) = BANK.get() else { return };
        let s = &bank.sounds[sound];
        let Some(p) = s.perms.get(perm) else { return };
        let channels = s.channels as usize;
        let piece = match self.music.as_ref() {
            Some(m) if m.looped == sound => Piece::Loop { only: s.perms.len() == 1 },
            _ => Piece::Intro,
        };
        let pcm = self.cache.entry((sound, perm)).or_insert_with(|| {
            let (pcm, note) = seamless(p.pcm(channels), channels, s.rate, piece);
            if let Some(note) = note {
                log(&format!("SOUND: music {} perm {perm}: {note}", s.tag));
            }
            pcm.into_boxed_slice()
        });
        let (data, bytes) = (pcm.as_ptr() as *const u8, (pcm.len() * 2) as u32);
        let Some(m) = self.music.as_mut() else { return };
        if !m.parts.contains(&(sound, perm)) {
            m.parts.push((sound, perm));
        }
        let buffer = XAUDIO2_BUFFER {
            Flags: 0,
            AudioBytes: bytes,
            pAudioData: data,
            PlayBegin: 0,
            PlayLength: 0,
            LoopBegin: 0,
            LoopLength: 0,
            LoopCount: 0,
            pContext: std::ptr::null_mut(),
        };
        if let Err(e) = unsafe { m.v.SubmitSourceBuffer(&buffer, None) } {
            log(&format!("SOUND: music: {}: {e}", s.tag));
        }
    }

    /// Keeps two parts queued: a random loop permutation, not the one just played.
    fn music_fill(&mut self) {
        let Some(bank) = BANK.get() else { return };
        for _ in 0..2 {
            let Some(m) = self.music.as_ref() else { return };
            let mut state = XAUDIO2_VOICE_STATE::default();
            unsafe { m.v.GetState(&mut state, XAUDIO2_VOICE_NOSAMPLESPLAYED) };
            if state.BuffersQueued >= 2 {
                return;
            }
            let n = bank.sounds[m.looped].perms.len();
            let mut perm = rand_below(n);
            if m.in_order {
                perm = m.last.map_or(0, |l| (l + 1) % n.max(1));
            } else if n > 1 && Some(perm) == m.last {
                perm = (perm + 1 + rand_below(n - 1)) % n;
            }
            let looped = m.looped;
            if let Some(m) = self.music.as_mut() {
                m.last = Some(perm);
            }
            self.music_queue(looped, perm);
        }
    }

    /// Stops the music now and frees its samples.
    fn music_end(&mut self) {
        if let Some(m) = self.music.take() {
            unsafe {
                let _ = m.v.Stop(0, XAUDIO2_COMMIT_NOW);
                let _ = m.v.FlushSourceBuffers();
                m.v.DestroyVoice();
            }
            for k in m.parts {
                self.cache.remove(&k);
            }
            log("SOUND: music stopped");
        }
    }

    fn music_update(&mut self) {
        let Some(m) = self.music.as_ref() else { return };
        if let Some((since, secs)) = m.fade {
            let left = 1.0 - since.elapsed().as_secs_f32() / secs;
            if left <= 0.0 {
                self.music_end();
                return;
            }
            let _ = unsafe { m.v.SetVolume(m.gain * left * left, XAUDIO2_COMMIT_NOW) };
            return;
        }
        self.music_fill();
    }

    fn update(&mut self) {
        self.update_volume();
        self.music_update();
        let cam = crate::combat::camera_snap();
        let mut i = 0;
        while i < self.live.len() {
            let mut state = XAUDIO2_VOICE_STATE::default();
            unsafe { self.live[i].v.GetState(&mut state, XAUDIO2_VOICE_NOSAMPLESPLAYED) };
            if state.BuffersQueued == 0 {
                let v = self.live.swap_remove(i);
                unsafe {
                    let _ = v.v.Stop(0, XAUDIO2_COMMIT_NOW);
                }
                let pool = self.pool.entry(v.format).or_default();
                if pool.len() < POOL_PER_FORMAT {
                    pool.push(v.v);
                } else {
                    unsafe { v.v.DestroyVoice() };
                }
                continue;
            }
            let v = &mut self.live[i];
            if let Some(since) = v.fade {
                let t = since.elapsed().as_secs_f32() / FADE_SECS;
                unsafe {
                    if t >= 1.0 {
                        let _ = v.v.Stop(0, XAUDIO2_COMMIT_NOW);
                        let _ = v.v.FlushSourceBuffers();
                        v.fade = None;
                    } else {
                        let _ = v.v.SetVolume((1.0 - t) * (1.0 - t), XAUDIO2_COMMIT_NOW);
                    }
                }
                i += 1;
                continue;
            }
            if !v.stopping && matches!(v.at, At::World { .. }) {
                if v.looping && v.touched.elapsed() > Duration::from_secs(1) {
                    // Nobody is moving this loop any more (its grenade is gone): end it.
                    fade_out(v);
                } else {
                    self.apply_mix(&self.live[i], cam.as_ref());
                }
            }
            i += 1;
        }
    }
}

const ADPCM_STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157,
    173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707,
    1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635,
    13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const ADPCM_INDEX: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

/// Xbox ADPCM (IMA ADPCM) to interleaved 16-bit samples. Per block, each channel's header (first
/// sample, step index, pad), then eight groups of four bytes per channel, low nibble first:
/// 65 frames a block.
fn decode_xbox_adpcm(data: &[u8], channels: usize) -> Vec<i16> {
    let channels = channels.max(1);
    let block = 36 * channels;
    let blocks = data.len() / block;
    let mut out = vec![0i16; blocks * 65 * channels];
    let mut tmp = vec![0i16; channels * 64];
    for b in 0..blocks {
        let base = b * block;
        let mut pred = vec![0i32; channels];
        let mut index = vec![0i32; channels];
        let o = b * 65 * channels;
        for c in 0..channels {
            let h = base + c * 4;
            pred[c] = i16::from_le_bytes([data[h], data[h + 1]]) as i32;
            index[c] = (data[h + 2] as i32).clamp(0, 88);
            out[o + c] = pred[c] as i16;
        }
        let mut p = base + 4 * channels;
        for g in 0..8 {
            for c in 0..channels {
                for k in 0..4 {
                    let v = data[p];
                    p += 1;
                    for (half, nib) in [(0, v & 15), (1, v >> 4)] {
                        let step = ADPCM_STEPS[index[c] as usize];
                        let mut diff = step >> 3;
                        if nib & 1 != 0 {
                            diff += step >> 2;
                        }
                        if nib & 2 != 0 {
                            diff += step >> 1;
                        }
                        if nib & 4 != 0 {
                            diff += step;
                        }
                        pred[c] = if nib & 8 != 0 { pred[c] - diff } else { pred[c] + diff }.clamp(-32768, 32767);
                        index[c] = (index[c] + ADPCM_INDEX[nib as usize]).clamp(0, 88);
                        tmp[c * 64 + g * 8 + k * 2 + half] = pred[c] as i16;
                    }
                }
            }
        }
        for s in 0..64 {
            for c in 0..channels {
                out[o + (s + 1) * channels + c] = tmp[c * 64 + s];
            }
        }
    }
    out
}

/// Gain and pan (-1 left .. 1 right) for a world sound heard from `eye`.
fn spatial(eye: [f32; 3], right: [f32; 3], pos: [f32; 3], near: f32, far: f32) -> (f32, f32) {
    let d = [pos[0] - eye[0], pos[1] - eye[1], pos[2] - eye[2]];
    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !dist.is_finite() || dist >= far {
        return (0.0, 0.0);
    }
    let near = near.max(0.1);
    let mut gain = if dist <= near { 1.0 } else { near / dist };
    // Fade out over the last quarter of the range so sounds don't cut off at `far`.
    gain *= ((far - dist) / (far * 0.25).max(0.1)).clamp(0.0, 1.0);
    let pan = if dist > 0.05 { ((d[0] * right[0] + d[1] * right[1] + d[2] * right[2]) / dist).clamp(-1.0, 1.0) * 0.8 } else { 0.0 };
    (gain, pan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_pans_and_fades() {
        let eye = [0.0, 0.0, 0.0];
        let right = [1.0, 0.0, 0.0];
        let (g, p) = spatial(eye, right, [0.0, 0.0, 3.0], 5.0, 100.0);
        assert!((g - 1.0).abs() < 1e-5 && p.abs() < 1e-5);
        let (g, p) = spatial(eye, right, [20.0, 0.0, 0.0], 5.0, 100.0);
        assert!((g - 0.25).abs() < 1e-5 && (p - 0.8).abs() < 1e-5);
        let (g, _) = spatial(eye, right, [0.0, 0.0, 99.0], 5.0, 100.0);
        assert!(g < 0.01);
        let (g, _) = spatial(eye, right, [0.0, 0.0, 150.0], 5.0, 100.0);
        assert_eq!(g, 0.0);
    }

    /// Plays a Battle Rifle burst through XAudio2 at zero volume and checks it renders, then
    /// that the finished voice goes back to the pool.
    #[test]
    fn engine_plays() {
        let Ok(bytes) = crate::mapped::map_file(path()) else { return };
        let _ = BANK.set(parse(bytes).expect("parse"));
        let mut e = unsafe { Engine::new(0.0) }.expect("XAudio2");
        let bank = BANK.get().unwrap();
        let sound = bank.table["weapon:battle_rifle:fire"][0].unwrap();
        e.handle(Cmd::Play { id: 7, sound, perm: 0, at: At::Head, gain: 1.0, looping: false });
        e.handle(Cmd::Play { id: 8, sound, perm: 1, at: At::World { pos: [5.0, 0.0, 0.0], near: 2.0, far: 50.0 }, gain: 1.0, looping: true });
        assert_eq!(e.live.len(), 2);
        std::thread::sleep(Duration::from_millis(300));
        let mut st = XAUDIO2_VOICE_STATE::default();
        unsafe { e.live[0].v.GetState(&mut st, 0) };
        let played = st.SamplesPlayed;
        println!("played {played} samples in 0.3 s, {} output channels", e.out);
        assert!(played > 4000, "XAudio2 isn't rendering");
        e.handle(Cmd::Stop { id: 7, tail: false });
        e.handle(Cmd::Stop { id: 8, tail: false });
        // Stopping fades out first (FADE_SECS), then stops; the next update takes the voices back.
        assert!(e.live.iter().all(|v| v.fade.is_some()), "stopped voices fade out");
        std::thread::sleep(Duration::from_millis(100));
        e.update();
        std::thread::sleep(Duration::from_millis(30));
        e.update();
        assert!(e.live.is_empty(), "{} voices still live", e.live.len());
        assert_eq!(e.pool.values().map(|p| p.len()).sum::<usize>(), 2);
    }

    /// The mod's ADPCM decoder gives exactly the samples the converter's decoder gave (a copy of the
    /// old decoded sounds.bin: SOUNDS_PCM_REFERENCE=<file>).
    /// $SOUNDS_LIMITS_TEST=<a Reach sounds_reach.bin>: the play limits load and hold (Reach AR:
    /// at most 2 shots and 1 exterior tail at once), and the mastering limiter attaches.
    #[test]
    fn reach_limits_hold() {
        let Ok(p) = std::env::var("SOUNDS_LIMITS_TEST") else { return };
        let bytes: &'static [u8] = Box::leak(std::fs::read(p).expect("bank").into_boxed_slice());
        let bank = parse(bytes).expect("parse");
        let find = |t: &str| bank.sounds.iter().position(|s| s.tag.ends_with(t)).unwrap_or_else(|| panic!("{t}"));
        let (fire, tail) = (find("assault_rifle/ar_fire".replace('/', "\\").as_str()), find("assault_rifle/ar_tail_ext".replace('/', "\\").as_str()));
        assert_eq!(bank.sounds[fire].limit, Some((2, 0)));
        assert_eq!(bank.sounds[tail].limit, Some((1, 200)));
        let _ = BANK.set(bank);
        let mut e = unsafe { Engine::new(0.0) }.expect("XAudio2");
        unsafe { add_limiter(&e.master, e.out) }.expect("limiter");
        for id in 0..6 {
            e.handle(Cmd::Play { id: 100 + id, sound: fire, perm: 0, at: At::Head, gain: 1.0, looping: false });
            e.handle(Cmd::Play { id: 200 + id, sound: tail, perm: 0, at: At::Head, gain: 1.0, looping: false });
        }
        fn live(e: &Engine, s: usize) -> usize {
            e.live.iter().filter(|v| v.sound == s && !v.stopping).count()
        }
        assert_eq!(live(&e, fire), 2, "shots at once");
        assert_eq!(live(&e, tail), 1, "tails at once");
        std::thread::sleep(Duration::from_millis(250));
        e.handle(Cmd::Play { id: 300, sound: tail, perm: 1, at: At::Head, gain: 1.0, looping: false });
        assert_eq!(live(&e, tail), 1, "a later tail replaces the first");
        assert!(e.live.iter().any(|v| v.id == 300), "the new tail plays");
    }

    #[test]
    fn adpcm_matches_reference() {
        let (Ok(refpath), Ok(bytes)) = (std::env::var("SOUNDS_PCM_REFERENCE"), crate::mapped::map_file(path())) else { return };
        let bank = parse(bytes).expect("parse");
        // The reference file, version 1: per permutation str name, u32 frames, i16 samples.
        let old = std::fs::read(refpath).expect("reference");
        let mut r = Reader { b: &old, o: 8 };
        let n = r.u32().unwrap() as usize;
        let mut checked = 0;
        for _ in 0..n {
            let tag = r.str().unwrap();
            let _rate = r.u32().unwrap();
            let ch = r.u16().unwrap() as usize;
            let np = r.u16().unwrap() as usize;
            let s = bank.sounds.iter().find(|s| s.tag == tag).expect(&tag);
            for pi in 0..np {
                let _ = r.str().unwrap();
                let frames = r.u32().unwrap() as usize;
                let raw = r.take(frames * ch * 2).unwrap();
                let want: Vec<i16> = raw.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
                let got = s.perms[pi].pcm(ch);
                assert_eq!(got, want, "{tag} permutation {pi}");
                checked += 1;
            }
        }
        println!("{checked} permutations decode identically");
    }

    /// SOUNDS_KEY=<key> [SOUNDS_BANK=<file>]: what a table entry holds (tags, permutations, seconds,
    /// peak of the 16-bit PCM ones).
    #[test]
    fn sound_entry() {
        let Ok(key) = std::env::var("SOUNDS_KEY") else { return };
        let file = std::env::var("SOUNDS_BANK").unwrap_or_else(|_| path());
        let bank = parse(crate::mapped::map_file(file).expect("bank")).expect("parse");
        let Some(list) = bank.table.get(&key) else { return println!("{key}: not in the table") };
        for (i, s) in list.iter().enumerate() {
            let Some(si) = s else { println!("{key}[{i}]: blank"); continue };
            let snd = &bank.sounds[*si];
            for (k, p) in snd.perms.iter().enumerate() {
                let frames = if p.codec == 2 { p.data.len() / 2 / snd.channels as usize } else { p.data.len() / 36 / snd.channels as usize * 64 };
                let peak = if p.codec == 2 { p.data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap_or(0) } else { 0 };
                println!("{key}[{i}] {} perm {k}: codec {} {} Hz x{} {:.2} s peak {peak}", snd.tag, p.codec, snd.rate, snd.channels, frames as f32 / snd.rate as f32);
            }
        }
    }

    /// MUSIC_GAPS=1: every music piece's silence at its start and end (ms below -50 dB) and the jump
    /// in level where one loop piece meets the next: the audible gaps and seams the user hears
    /// (2026-11-11: "you can tell when the track loops or theres a few seconds where the music stops").
    #[test]
    fn music_gaps() {
        if std::env::var("MUSIC_GAPS").is_err() {
            return;
        }
        let file = std::path::Path::new(&path()).with_file_name("sounds_music.bin");
        let bank = parse(crate::mapped::map_file(&file.to_string_lossy()).expect("bank")).expect("parse");
        let mut keys: Vec<&String> = bank.table.keys().collect();
        keys.sort();
        for key in keys {
            for si in bank.table[key].iter().flatten() {
                let snd = &bank.sounds[*si];
                let ch = snd.channels as usize;
                for (k, p) in snd.perms.iter().enumerate() {
                    let mut pcm = p.pcm(ch);
                    // MUSIC_GAPS=after: as the player queues them (seamless).
                    if std::env::var("MUSIC_GAPS").as_deref() == Ok("after") && !key.ends_with(":out") {
                        let piece = if key.ends_with(":in") { Piece::Intro } else { Piece::Loop { only: snd.perms.len() == 1 } };
                        let (out, note) = seamless(pcm, ch, snd.rate, piece);
                        if let Some(note) = note {
                            println!("  {key} perm {k}: {note}");
                        }
                        pcm = out;
                    }
                    let frames = pcm.len() / ch.max(1);
                    let loud = |f: usize| (0..ch).any(|c| pcm[f * ch + c].unsigned_abs() > 100);
                    let head = (0..frames).find(|&f| loud(f)).unwrap_or(frames);
                    let tail = (0..frames).rev().find(|&f| loud(f)).map_or(frames, |f| frames - 1 - f);
                    let ms = |n: usize| n as f32 * 1000.0 / snd.rate as f32;
                    let rms = |a: usize, b: usize| {
                        let n = (b.saturating_sub(a)).max(1) * ch;
                        ((a..b.min(frames)).flat_map(|f| (0..ch).map(move |c| (f, c))).map(|(f, c)| (pcm[f * ch + c] as f64).powi(2)).sum::<f64>() / n as f64).sqrt()
                    };
                    let w = snd.rate as usize / 10;
                    println!(
                        "{key} {} perm {k}: {:.1} s, silent start {:.0} ms, silent end {:.0} ms, level start {:.0} end {:.0}",
                        snd.tag,
                        frames as f32 / snd.rate as f32,
                        ms(head),
                        ms(tail),
                        rms(0, w),
                        rms(frames.saturating_sub(w), frames)
                    );
                }
            }
        }
    }

    /// Reads the real sounds.bin when it's there: every table entry resolves and the weapons
    /// have their shots.
    #[test]
    fn bank_parses() {
        let Ok(bytes) = crate::mapped::map_file(path()) else { return };
        let bank = parse(bytes).expect("parse");
        assert!(bank.sounds.len() > 50);
        for key in ["weapon:battle_rifle:fire", "weapon:smg:fire", "grenade:frag:explode", "ui:shield_depleted"] {
            let e = bank.table.get(key).unwrap_or_else(|| panic!("{key} missing"));
            assert!(e.iter().flatten().count() > 0, "{key} empty");
        }
        let missing: usize = bank.table.values().map(|l| l.iter().filter(|s| s.is_none()).count()).sum();
        println!("{} sounds, {} cues, {missing} blank slots", bank.sounds.len(), bank.table.len());
        for s in &bank.sounds {
            assert!(s.rate >= 8000 && s.channels <= 2, "{}", s.tag);
            for p in &s.perms {
                let block = if p.codec == 2 { 2 } else { 36 } * s.channels as usize;
                assert_eq!(p.data.len() % block, 0, "{}", s.tag);
            }
        }
    }
}
