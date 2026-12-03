//! The Halo Ring mods of the players in a Seamless Co-op session talking to each other, as in Halo's
//! co-op campaign and multiplayer (user, 2026-11-21: "i cant see what gun my friend is holding or
//! bullets they fire", "i also want to be able to see any weapons my friend sees", "like how it is in
//! co-op campaign/multiplayer"). Seamless shares Elden Ring's own state only; each mod's Halo guns,
//! shots and pickups lived on one machine.
//!
//! Steam's peer-to-peer messages (ISteamNetworkingMessages, from the game's own steam_api64.dll) on a
//! channel of the mod's own, to the session's other players by Steam ID (coop.rs). Each mod sends:
//!   - its state ten times a second: the gun in Chief's hands and where he aims (invaders.rs draws
//!     the partner's Spartan holding it, facing there), and the vehicle he drives (warthog.rs: the
//!     partner sees it, not his Torrent; user: "vehicles too");
//!   - every shot's contrail (from, to, speed: the partner sees the bullets fly) and the gun's firing
//!     sound;
//!   - pickups appearing and going (pickups.rs: a gun one of you sees lies there for both; taken by
//!     one, gone for the other);
//!   - invasions (pvp.rs): which side it's on, Chief's shield and body, his hits on the other side's
//!     players (their mod takes them), his death and who caused it, the invader's "Game Over".
//! Positions go relative to the sender's own feet: each game keeps its own physics space (origin.rs),
//! and the receiver puts them back relative to where it sees the sender's character.
//!
//! Messages are queued from any thread and sent from the game thread (tick); received ones handled
//! there. Unreliable, no-delay sends: a lost state is replaced a tenth of a second later.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::log;

type V3 = [f32; 3];

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

/// The mod's own message channel ("HALO").
const CHANNEL: i32 = 0x4841_4C4F;
/// k_nSteamNetworkingSend_NoNagle | AutoRestartBrokenSession (unreliable).
const SEND_FLAGS: i32 = 1 | 32;
/// The same, reliable (k_nSteamNetworkingSend_Reliable 8): hits, deaths, the game's end must arrive.
const SEND_RELIABLE: i32 = 8 | 1 | 32;
/// Every message starts with these two bytes (the mod, its message version).
const MAGIC: [u8; 2] = [b'H', 1];
const STATE_SECS: f32 = 0.1;

const MSG_STATE: u8 = 1;
const MSG_SHOT: u8 = 2;
const MSG_FIRE: u8 = 3;
const MSG_PICKUP_ADD: u8 = 4;
const MSG_PICKUP_GONE: u8 = 5;
const MSG_HIT: u8 = 6;
const MSG_DIED: u8 = 7;
const MSG_GAME_OVER: u8 = 8;

type SendFn = unsafe extern "C" fn(*mut c_void, *const u8, *const c_void, u32, i32, i32) -> i32;
type RecvFn = unsafe extern "C" fn(*mut c_void, i32, *mut *mut u8, i32) -> i32;
type AcceptFn = unsafe extern "C" fn(*mut c_void, *const u8) -> bool;
type ReleaseFn = unsafe extern "C" fn(*mut u8);
type SetIdFn = unsafe extern "C" fn(*mut u8, u64);
type GetIdFn = unsafe extern "C" fn(*const u8) -> u64;

struct Api {
    msgs: usize,
    send: SendFn,
    recv: RecvFn,
    accept: AcceptFn,
    release: ReleaseFn,
    set_id: SetIdFn,
    get_id: GetIdFn,
}

static API: OnceLock<Option<Api>> = OnceLock::new();

/// Steam's messages interface, once Steam is up (asked for only in a session).
fn api() -> Option<&'static Api> {
    API.get_or_init(|| unsafe {
        let m = GetModuleHandleA(b"steam_api64.dll\0".as_ptr());
        if m.is_null() {
            log("NET: steam_api64.dll isn't loaded: no co-op sync");
            return None;
        }
        let f = |n: &[u8]| GetProcAddress(m, n.as_ptr());
        let ptrs = [
            f(b"SteamAPI_SteamNetworkingMessages_SteamAPI_v002\0"),
            f(b"SteamAPI_ISteamNetworkingMessages_SendMessageToUser\0"),
            f(b"SteamAPI_ISteamNetworkingMessages_ReceiveMessagesOnChannel\0"),
            f(b"SteamAPI_ISteamNetworkingMessages_AcceptSessionWithUser\0"),
            f(b"SteamAPI_SteamNetworkingMessage_t_Release\0"),
            f(b"SteamAPI_SteamNetworkingIdentity_SetSteamID64\0"),
            f(b"SteamAPI_SteamNetworkingIdentity_GetSteamID64\0"),
        ];
        if ptrs.iter().any(|p| p.is_null()) {
            log("NET: Steam's messages aren't in this steam_api64.dll: no co-op sync");
            return None;
        }
        let getter: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(ptrs[0]);
        let msgs = getter();
        if msgs.is_null() {
            log("NET: Steam's messages interface isn't up: no co-op sync");
            return None;
        }
        log("NET: Steam peer-to-peer messages ready (co-op sync on)");
        Some(Api {
            msgs: msgs as usize,
            send: std::mem::transmute::<*mut c_void, SendFn>(ptrs[1]),
            recv: std::mem::transmute::<*mut c_void, RecvFn>(ptrs[2]),
            accept: std::mem::transmute::<*mut c_void, AcceptFn>(ptrs[3]),
            release: std::mem::transmute::<*mut c_void, ReleaseFn>(ptrs[4]),
            set_id: std::mem::transmute::<*mut c_void, SetIdFn>(ptrs[5]),
            get_id: std::mem::transmute::<*mut c_void, GetIdFn>(ptrs[6]),
        })
    })
    .as_ref()
}

/// A SteamNetworkingIdentity (type, size, then the Steam ID; 136 bytes).
#[repr(C, align(8))]
struct Ident([u8; 136]);

impl Ident {
    fn of(a: &Api, steam_id: u64) -> Ident {
        let mut i = Ident([0; 136]);
        unsafe { (a.set_id)(i.0.as_mut_ptr(), steam_id) };
        i
    }
}

/// What a partner's mod last said about them.
#[derive(Clone)]
pub struct Remote {
    /// The gun in their hands (its key in weapons_<game>.txt).
    pub weapon: String,
    /// Where they aim (unit vector; world axes are the same in both games).
    pub aim: V3,
    /// The vehicle they drive (its position relative to their feet).
    pub vehicle: Option<crate::warthog::Snap>,
    /// Crouching (user, 2026-11-21: "we cant see when we crouch").
    pub crouch: bool,
    /// Their character is an invader in their own game (None: an older mod that doesn't say).
    pub invader: Option<bool>,
    /// Their Chief is dead (death camera up, or no HP).
    pub dead: bool,
    /// Their Chief's shield and body health (0..1).
    pub shield: f32,
    pub body: f32,
    /// Their character's type and team in their own game (logged: what Seamless makes an invader).
    pub chr_type: i32,
    pub team: u8,
    pub at: Instant,
}

/// The partners' vehicles to draw here (positions in this game's space).
pub fn remote_vehicles() -> Vec<crate::warthog::Snap> {
    let Ok(r) = REMOTES.try_lock() else { return Vec::new() };
    r.iter()
        .filter(|(_, s)| s.at.elapsed().as_secs_f32() < 1.0)
        .filter_map(|(id, s)| {
            let mut v = s.vehicle?;
            let base = crate::invaders::ally_feet(*id)?;
            v.pos = add(base, v.pos);
            Some(v)
        })
        .collect()
}

/// A partner is driving (their Spartan isn't drawn on foot, their Torrent is hidden).
pub fn driving(steam_id: u64) -> bool {
    remote(steam_id).is_some_and(|r| r.vehicle.is_some())
}

static REMOTES: Mutex<Vec<(u64, Remote)>> = Mutex::new(Vec::new());
static OUTBOX: Mutex<Vec<(Vec<u8>, i32)>> = Mutex::new(Vec::new());
/// Test (cooptest "pvp rival"): everything sent comes back as from pvp::FAKE_ID, with the Steam IDs
/// in hits and deaths swapped (you and the stand-in): one game plays both ends.
static LOOPBACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_loopback(on: bool) {
    LOOPBACK.store(on, std::sync::atomic::Ordering::Relaxed);
    log(&format!("NET: loopback test {}", if on { "on (messages come back as from the stand-in rival)" } else { "off" }));
}

fn loopback() -> bool {
    LOOPBACK.load(std::sync::atomic::Ordering::Relaxed)
}

/// This player's Steam ID (the session's local player; the loopback test's own when testing).
pub fn my_steam_id() -> Option<u64> {
    let mine = crate::coop::session().and_then(|s| s.players.iter().find(|p| p.local && p.steam_id != 0).map(|p| p.steam_id));
    mine.or_else(|| loopback().then_some(crate::pvp::FAKE_SELF_ID))
}
static PEERS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static LAST_STATE: Mutex<Option<Instant>> = Mutex::new(None);

/// A partner's latest state (fresh within a second), by Steam ID.
pub fn remote(steam_id: u64) -> Option<Remote> {
    let r = REMOTES.try_lock().ok()?;
    r.iter().find(|(id, s)| *id == steam_id && s.at.elapsed().as_secs_f32() < 1.0).map(|(_, s)| s.clone())
}

/// A player's last state however old (within a minute): which side they are on.
pub fn remote_known(steam_id: u64) -> Option<Remote> {
    let r = REMOTES.try_lock().ok()?;
    r.iter().find(|(id, s)| *id == steam_id && s.at.elapsed().as_secs_f32() < 60.0).map(|(_, s)| s.clone())
}

fn active() -> bool {
    loopback() || PEERS.try_lock().is_ok_and(|p| !p.is_empty())
}

// ---- Encoding ----

struct W(Vec<u8>);
impl W {
    fn new(kind: u8) -> W {
        let mut v = MAGIC.to_vec();
        v.push(kind);
        W(v)
    }
    fn u8(&mut self, x: u8) -> &mut W {
        self.0.push(x);
        self
    }
    fn u32(&mut self, x: u32) -> &mut W {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn u64(&mut self, x: u64) -> &mut W {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn f32(&mut self, x: f32) -> &mut W {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn v3(&mut self, v: V3) -> &mut W {
        self.f32(v[0]).f32(v[1]).f32(v[2])
    }
    fn str(&mut self, s: &str) -> &mut W {
        let b = &s.as_bytes()[..s.len().min(255)];
        self.0.push(b.len() as u8);
        self.0.extend_from_slice(b);
        self
    }
}

struct R<'a>(&'a [u8], usize);
impl R<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.0.get(self.1..self.1 + n)?;
        self.1 += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?)).filter(|x| x.is_finite())
    }
    fn v3(&mut self) -> Option<V3> {
        Some([self.f32()?, self.f32()?, self.f32()?])
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u8()? as usize;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

fn queue(w: &W) {
    queue_with(w, SEND_FLAGS);
}

fn queue_with(w: &W, flags: i32) {
    if !active() {
        return;
    }
    if let Ok(mut o) = OUTBOX.lock() {
        if o.len() < 256 || flags == SEND_RELIABLE {
            o.push((w.0.clone(), flags));
        }
    }
}

/// Chief's feet in this game's physics space (positions go relative to them).
fn my_feet() -> Option<V3> {
    let p = unsafe { eldenring::cs::PlayerIns::local_player() }.ok()?;
    let q = &p.chr_ins.modules.physics.position;
    Some([q.0, q.1, q.2])
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

// ---- What this mod tells the others ----

/// One of Chief's shots: its contrail from `from` to `to` at `speed` (combat.rs; game thread).
pub fn shot(proj: &str, from: V3, to: V3, speed: f32) {
    if proj.is_empty() || !active() {
        return;
    }
    let Some(f) = my_feet() else { return };
    static SENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 5 {
        log(&format!("NET: shot sent: {proj} from {:.1?} to {:.1?} (relative to Chief's feet) at {speed:.0} m/s", sub(from, f), sub(to, f)));
    }
    queue(W::new(MSG_SHOT).str(proj).v3(sub(from, f)).v3(sub(to, f)).f32(speed));
}

/// A round fired: the gun's firing sound for the others (weapons.rs; input thread).
pub fn fire(weapon_key: &str) {
    queue(W::new(MSG_FIRE).str(weapon_key));
}

/// A pickup appeared here (pickups.rs): `id` names it for both games.
pub fn pickup_added(id: u64, weapon_key: Option<&str>, frag: u32, plasma: u32, mag: u32, reserve: u32, pos: V3) {
    if !active() {
        return;
    }
    let Some(f) = my_feet() else { return };
    let mut w = W::new(MSG_PICKUP_ADD);
    w.u64(id);
    match weapon_key {
        Some(k) => w.u8(0).str(k).u32(mag).u32(reserve),
        None => w.u8(1).u32(frag).u32(plasma),
    };
    w.v3(sub(pos, f));
    queue(&w);
}

/// A pickup went (taken, or it lay too long).
pub fn pickup_gone(id: u64) {
    queue(W::new(MSG_PICKUP_GONE).u64(id));
}

/// Chief's hit on another player (pvp.rs): Halo points for their mod to take; `gun` names it.
pub fn hit(victim: u64, points: f32, gun: &str) {
    queue_with(W::new(MSG_HIT).u64(victim).f32(points).str(gun), SEND_RELIABLE);
}

/// Chief died; `killer` the player who did it (0: nobody's), with what.
pub fn died(killer: u64, gun: &str) {
    queue_with(W::new(MSG_DIED).u64(killer).str(gun), SEND_RELIABLE);
}

/// The invader won: everyone hears "Game Over".
pub fn game_over() {
    queue_with(&W::new(MSG_GAME_OVER), SEND_RELIABLE);
}

// ---- Each frame (game thread) ----

pub fn tick() {
    // Who to talk to: the session's other players.
    let session = crate::coop::session();
    let peers: Vec<u64> = session.as_ref().map_or(Vec::new(), |s| s.players.iter().filter(|p| !p.local && p.steam_id != 0).map(|p| p.steam_id).collect());
    if let Ok(mut p) = PEERS.try_lock() {
        if *p != peers {
            log(&format!("NET: {} partner(s) to sync with", peers.len()));
            *p = peers.clone();
        }
    }
    if loopback() {
        loopback_tick();
        return;
    }
    if peers.is_empty() {
        if let Ok(mut o) = OUTBOX.try_lock() {
            o.clear();
        }
        return;
    }
    let Some(a) = api() else { return };

    // Our state, ten times a second.
    let due = LAST_STATE.try_lock().map_or(false, |mut l| {
        let due = l.is_none_or(|t| t.elapsed().as_secs_f32() >= STATE_SECS);
        if due {
            *l = Some(Instant::now());
        }
        due
    });
    if due {
        let weapon = crate::weapons::held().map_or(String::new(), |w| crate::weapons::def(w).key.clone());
        let aim = crate::combat::camera_snap().map_or([0.0, 0.0, 1.0], |c| c.fwd);
        let mut w = W::new(MSG_STATE);
        w.v3(aim).str(&weapon);
        match (crate::warthog::snapshot(), my_feet()) {
            (Some(s), Some(f)) => {
                let kind = crate::warthog::KINDS.iter().position(|k| *k == s.kind).unwrap_or(0) as u8;
                w.u8(kind + 1).v3(sub(s.pos, f)).v3(s.fwd).f32(s.pitch).f32(s.roll).f32(s.speed).f32(s.turn).f32(s.distance).f32(s.since_mount);
            }
            _ => {
                w.u8(0);
            }
        }
        // Crouching (an older partner's message just ends before it).
        w.u8((crate::movement::crouch_amount() > 0.5) as u8);
        // Invasions (pvp.rs): side and death, shield and body, character type and team; last.
        let st = crate::pvp::my_status();
        w.u8(st.invader as u8 | (st.dead as u8) << 1).u8(st.shield).u8(st.body).u32(st.chr_type as u32).u8(st.team);
        queue(&w);
        // Sessions open both ways once each side has sent; accepting covers a first message.
        static ACCEPTED: Mutex<Option<Instant>> = Mutex::new(None);
        if ACCEPTED.try_lock().is_ok_and(|mut t| {
            let go = t.is_none_or(|t| t.elapsed().as_secs_f32() > 2.0);
            if go {
                *t = Some(Instant::now());
            }
            go
        }) {
            for &id in &peers {
                let i = Ident::of(a, id);
                unsafe { (a.accept)(a.msgs as *mut c_void, i.0.as_ptr()) };
            }
        }
    }

    // Send what's queued, to everyone.
    let out = OUTBOX.try_lock().map(|mut o| std::mem::take(&mut *o)).unwrap_or_default();
    for (m, flags) in &out {
        for &id in &peers {
            let i = Ident::of(a, id);
            unsafe { (a.send)(a.msgs as *mut c_void, i.0.as_ptr(), m.as_ptr() as *const c_void, m.len() as u32, *flags, CHANNEL) };
        }
    }

    // What came in.
    let mut ptrs = [std::ptr::null_mut::<u8>(); 64];
    let n = unsafe { (a.recv)(a.msgs as *mut c_void, CHANNEL, ptrs.as_mut_ptr(), ptrs.len() as i32) };
    for &m in ptrs.iter().take(n.max(0) as usize) {
        if m.is_null() {
            continue;
        }
        unsafe {
            let data = *(m as *const *const u8);
            let size = *(m.add(8) as *const i32);
            let from = (a.get_id)(m.add(16));
            if !data.is_null() && size > 0 {
                let bytes = std::slice::from_raw_parts(data, size as usize).to_vec();
                handle(from, &bytes);
            }
            (a.release)(m);
        }
    }
}

/// The loopback test: the stand-in's state ten times a second (your gun and aim, the other side, its
/// test vitality) and everything queued come straight back.
fn loopback_tick() {
    let due = LAST_STATE.try_lock().map_or(false, |mut l| {
        let due = l.is_none_or(|t| t.elapsed().as_secs_f32() >= STATE_SECS);
        if due {
            *l = Some(Instant::now());
        }
        due
    });
    if due {
        let weapon = crate::weapons::held().map_or(String::new(), |w| crate::weapons::def(w).key.clone());
        let aim = crate::combat::camera_snap().map_or([0.0, 0.0, 1.0], |c| c.fwd);
        let mut w = W::new(MSG_STATE);
        w.v3(aim).str(&weapon).u8(0).u8(0);
        let st = crate::pvp::my_status();
        let (shield, body, dead) = crate::pvp::test_rival_vitality();
        w.u8(!st.invader as u8 | (dead as u8) << 1).u8(shield).u8(body).u32(0).u8(0);
        queue(&w);
    }
    let out = OUTBOX.try_lock().map(|mut o| std::mem::take(&mut *o)).unwrap_or_default();
    // Pickups stay this game's own (they'd come back as a second copy).
    for (m, _) in out.iter().filter(|(m, _)| !matches!(m.get(2), Some(&MSG_PICKUP_ADD) | Some(&MSG_PICKUP_GONE))) {
        handle(crate::pvp::FAKE_ID, m);
    }
}

/// In the loopback test the stand-in and you trade places in hits and deaths (what you send about
/// them comes back as about you).
fn swap_test_ids(id: u64) -> u64 {
    if !loopback() {
        return id;
    }
    match id {
        crate::pvp::FAKE_ID => crate::pvp::FAKE_SELF_ID,
        crate::pvp::FAKE_SELF_ID => crate::pvp::FAKE_ID,
        x => x,
    }
}

fn handle(from: u64, bytes: &[u8]) {
    if bytes.len() < 3 || bytes[..2] != MAGIC {
        return;
    }
    static SEEN: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    if let Ok(mut s) = SEEN.try_lock() {
        if !s.contains(&from) {
            s.push(from);
            log(&format!("NET: first message from partner {from}"));
        }
    }
    let mut r = R(bytes, 3);
    match bytes[2] {
        MSG_STATE => {
            let (Some(aim), Some(weapon)) = (r.v3(), r.str()) else { return };
            let vehicle = match r.u8() {
                Some(k) if k > 0 => (|| {
                    let kind = *crate::warthog::KINDS.get(k as usize - 1)?;
                    let (pos, fwd) = (r.v3()?, r.v3()?);
                    let (pitch, roll, speed, turn, distance, since_mount) = (r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f32()?, r.f32()?);
                    Some(crate::warthog::Snap { pos, fwd, pitch, roll, speed, turn, distance, since_mount, kind, trick: None })
                })(),
                _ => None,
            };
            let crouch = r.u8() == Some(1);
            let flags = r.u8();
            let (shield, body) = (r.u8().unwrap_or(255), r.u8().unwrap_or(255));
            let (chr_type, team) = (r.u32().map_or(-1, |t| t as i32), r.u8().unwrap_or(0));
            if let Ok(mut rs) = REMOTES.try_lock() {
                let st = Remote {
                    weapon,
                    aim,
                    vehicle,
                    crouch,
                    invader: flags.map(|f| f & 1 != 0),
                    dead: flags.is_some_and(|f| f & 2 != 0),
                    shield: shield as f32 / 255.0,
                    body: body as f32 / 255.0,
                    chr_type,
                    team,
                    at: Instant::now(),
                };
                match rs.iter_mut().find(|(id, _)| *id == from) {
                    Some(e) => e.1 = st,
                    None => rs.push((from, st)),
                }
            }
        }
        MSG_SHOT => {
            let (Some(proj), Some(f), Some(t), Some(speed)) = (r.str(), r.v3(), r.v3(), r.f32()) else { return };
            static GOT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let say = GOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8;
            let Some(base) = crate::invaders::ally_feet(from) else {
                if say {
                    log(&format!("NET: shot from {from} dropped: their character isn't found here"));
                }
                return;
            };
            let vis = crate::viewmodel::has_projectile_visuals(&proj);
            if say {
                log(&format!("NET: shot from {from}: {proj} from {:.1?} to {:.1?}{}", add(base, f), add(base, t), if vis { "" } else { " (no visuals here: not drawn)" }));
            }
            if vis {
                crate::trails::tracer(&proj, add(base, f), add(base, t), speed.max(30.0));
            }
        }
        MSG_FIRE => {
            let Some(key) = r.str() else { return };
            let Some(base) = crate::invaders::ally_feet(from) else { return };
            crate::sound::play(&format!("weapon:{key}:fire"), crate::sound::At::World { pos: add(base, [0.0, 1.4, 0.0]), near: 5.0, far: 90.0 }, 0.9);
        }
        MSG_PICKUP_ADD => {
            let Some(id) = r.u64() else { return };
            let Some(kind) = r.u8() else { return };
            let item = if kind == 0 {
                let (Some(key), Some(mag), Some(reserve)) = (r.str(), r.u32(), r.u32()) else { return };
                let Some(w) = crate::h2data::weapon_index(&key) else { return };
                crate::pickups::Kind::Weapon { weapon: w, mag, reserve }
            } else {
                let (Some(frag), Some(plasma)) = (r.u32(), r.u32()) else { return };
                crate::pickups::Kind::Grenades { frag, plasma }
            };
            let Some(rel) = r.v3() else { return };
            let Some(base) = crate::invaders::ally_feet(from) else { return };
            crate::pickups::net_add(id, item, add(base, rel));
        }
        MSG_PICKUP_GONE => {
            let Some(id) = r.u64() else { return };
            crate::pickups::net_remove(id);
        }
        MSG_HIT => {
            let (Some(victim), Some(points), Some(gun)) = (r.u64(), r.f32(), r.str()) else { return };
            crate::pvp::on_hit(from, swap_test_ids(victim), points, &gun);
        }
        MSG_DIED => {
            let (Some(killer), Some(gun)) = (r.u64(), r.str()) else { return };
            crate::pvp::on_died(from, swap_test_ids(killer), &gun);
        }
        MSG_GAME_OVER => crate::pvp::on_game_over(from),
        _ => {}
    }
}
