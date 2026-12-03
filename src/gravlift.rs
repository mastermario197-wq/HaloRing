//! Halo 3's grav lifts on Elden Ring's spirit springs (user, 2026-11-06: "change all spirit springs
//! to halo grav lifts ... i want them to be able to lift chief or chiefs warthog up the lift like it
//! would in halo with elden rings spring height").
//!
//! The springs are the loaded maps' MountJump regions (MSB POINT_PARAM_ST type 46, "騎乗大ジャンプ
//! ポイント": a 5 m sphere, type data = the jump height, 24-47 m in Limgrave / Liurnia), read from the
//! map files the game holds (MsbRepository). Each gets Halo 3's Forge grav lift (pack
//! world:gravlift) and its hum (sounds_h3 gravlift:loop).
//!
//! - On foot: walking in carries Chief straight up the column (movement.rs: `lift`) to the spring's
//!   height, easing in at the top, then lets go (gravlift:up as he rises); the fall after it doesn't
//!   hurt (Elden Ring's spring has its own safe-fall zone).
//! - In the Warthog: driving in presses jump for it (input.rs `force_jump`), so Elden Ring's own
//!   spirit-spring jump throws Torrent up to that height and lands it safely.
//!
//! Test hook (settings file "gravlifttest", read and deleted): `scan` logs the springs found.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use eldenring::cs::{BlockId, MsbRepository, PlayerIns};
use fromsoftware_shared::FromStatic;
use windows::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};

use crate::combat::V3;
use crate::log;

/// MSB region type of the spirit springs (SoulsFormats MSBE.Region MountJump).
const MOUNT_JUMP: i32 = 46;
/// Up the column at this speed (m/s), slowing over the last few metres.
const LIFT_SPEED: f32 = 14.0;
/// Below the top by this much (m), Chief is let go (still rising a little).
const RELEASE_BELOW_TOP: f32 = 0.6;
/// Lifted when the feet are this far below / above the spring's centre (m) and inside its radius.
const ENTER_BELOW: f32 = 2.0;
const ENTER_ABOVE: f32 = 3.0;
/// Walking out sideways this far past the radius (m) ends the lift.
const LEAVE_SLACK: f32 = 1.5;
/// Look for new map files this often (s).
const SCAN_SECS: f32 = 3.0;
/// Lifts are drawn and hum within this distance (m).
const NEAR: f32 = 120.0;
const HUM_FAR: f32 = 40.0;
/// The Warthog: jump held this long when it is well inside (this share of the radius), once per
/// this cooldown (s). Pressed at the sphere's edge for 0.25 s, Elden Ring didn't jump (2026-11-06).
const HOG_JUMP_SECS: f32 = 0.5;
const HOG_INSIDE: f32 = 0.6;
const HOG_COOLDOWN_SECS: f32 = 4.0;

#[derive(Clone, Debug)]
struct Spring {
    block: BlockId,
    local: V3,
    radius: f32,
    height: f32,
}

/// A spring where it is now (physics space).
#[derive(Clone, Copy, Debug)]
pub struct Near {
    pub pos: V3,
    pub radius: f32,
    pub height: f32,
    /// The ground under the spring (y), once its collision has loaded: the pad stands there (the
    /// region's centre is up to a metre under the terrain, which buried it).
    pub ground: Option<f32>,
    key: u64,
}

struct Lift {
    key: u64,
    top: f32,
    centre: [f32; 2],
    radius: f32,
}

#[derive(Default)]
struct State {
    last_scan: Option<Instant>,
    near: Vec<Near>,
    lift: Option<Lift>,
    safe_landing: bool,
    hog_jump_until: Option<Instant>,
    hog_last: Option<Instant>,
    hums: HashMap<u64, u64>,
    /// Ground height under each spring, relative to its centre (found once).
    ground_dy: HashMap<u64, f32>,
    /// After a ride Chief must step out of the lift before it takes him again (he fell straight back
    /// down the beam and rode it over and over, 2026-11-06).
    needs_exit: bool,
    /// Let go at the top this frame: movement throws him forward off it.
    released: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Halo 3's Grav Lift equipment (abilities.rs): lifts put down for a while (where, until, key).
static PLACED: Mutex<Vec<(V3, Instant, u64)>> = Mutex::new(Vec::new());
/// A placed lift's column (m): radius and how high it throws.
const PLACED_RADIUS: f32 = 1.0;
const PLACED_HEIGHT: f32 = 9.0;

/// Puts a lift down at `ground` (its foot) for `secs`.
pub fn place(ground: V3, secs: f32) {
    if let Ok(mut p) = PLACED.lock() {
        let key = 0xE0_0000 + p.len() as u64 + (ground[0].to_bits() as u64);
        p.push((ground, Instant::now() + std::time::Duration::from_secs_f32(secs), key));
        log(&format!("GRAVLIFT: Halo 3 grav lift put down at ({:.1}, {:.1}, {:.1}) for {secs:.0} s", ground[0], ground[1], ground[2]));
    }
}
/// The pads to draw this frame (written by the game tick, read by the renderer: a try_lock on
/// STATE from the render thread mostly lost to the tick, and no pad showed, 2026-11-06).
static DRAWS: Mutex<Vec<(V3, f32)>> = Mutex::new(Vec::new());

/// A committed, readable memory region (VirtualQuery), so reads inside it need no further checks.
#[derive(Clone, Copy)]
struct Region {
    lo: usize,
    hi: usize,
}

impl Region {
    fn of(p: usize) -> Option<Region> {
        if p < 0x10000 || p > 0x7FFF_FFFF_FFFF {
            return None;
        }
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        let got = unsafe { VirtualQuery(Some(p as *const _), &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || mbi.State != MEM_COMMIT || mbi.Protect.0 == 0 || (mbi.Protect.0 & (PAGE_NOACCESS.0 | PAGE_GUARD.0)) != 0 {
            return None;
        }
        let lo = mbi.BaseAddress as usize;
        Some(Region { lo, hi: lo + mbi.RegionSize })
    }

    fn rd<T: Copy>(&self, p: usize) -> Option<T> {
        (p >= self.lo && p + std::mem::size_of::<T>() <= self.hi).then(|| unsafe { std::ptr::read_unaligned(p as *const T) })
    }
}

/// One read anywhere (its own VirtualQuery).
fn rd<T: Copy>(p: usize) -> Option<T> {
    Region::of(p)?.rd(p)
}

/// "m60_38_42_00" (anywhere in the resource name) as a block id.
fn block_of(name: &str) -> Option<BlockId> {
    let stem = name.rsplit(['/', '\\']).next()?;
    let start = stem.find('m')?;
    let parts: Vec<u8> = stem[start + 1..].split(['_', '.']).take(4).filter_map(|p| p.parse().ok()).collect();
    match parts.as_slice() {
        [a, b, r, i] => Some(BlockId::from_parts(*a, *b, *r, *i)),
        _ => None,
    }
}

/// The map file's bytes: the MsbFileCap holds a pointer to them (found by their "MSB " magic).
fn msb_base(cap: usize) -> Option<(usize, usize)> {
    let r = Region::of(cap)?;
    (0..0x200 / 8).find_map(|i| {
        let p: usize = r.rd(cap + i * 8)?;
        let magic: [u8; 12] = rd(p)?;
        (&magic[..4] == b"MSB " && magic[4..8] == [1, 0, 0, 0] && magic[8..12] == [0x10, 0, 0, 0]).then_some((p, i * 8))
    })
}

/// The springs of one map file in memory (offsets there may be fixed up into pointers). Reads
/// stay inside the file's memory region; only its POINT_PARAM_ST entries are walked (the other
/// tables are skipped by their last entry, the next table).
fn read_springs(base: usize) -> Vec<Spring> {
    let mut out = Vec::new();
    let Some(m) = Region::of(base) else { return out };
    let at = |v: i64| -> usize { if (0..0x1000_0000).contains(&v) { base + v as usize } else { v as usize } };
    let utf16 = |p: usize| -> String {
        let mut s = Vec::new();
        for i in 0..32 {
            match m.rd::<u16>(p + i * 2) {
                Some(0) | None => break,
                Some(c) => s.push(c),
            }
        }
        String::from_utf16_lossy(&s)
    };
    let mut param = base + 0x10;
    for _ in 0..12 {
        let (Some(count), Some(name)) = (m.rd::<i32>(param + 4), m.rd::<i64>(param + 8)) else { break };
        if !(1..=100_000).contains(&count) {
            break;
        }
        let count = count as usize;
        if utf16(at(name)) == "POINT_PARAM_ST" {
            for i in 0..count - 1 {
                let Some(e) = m.rd::<i64>(param + 16 + i * 8).map(at) else { break };
                if m.rd::<i32>(e + 8) != Some(MOUNT_JUMP) {
                    continue;
                }
                let pos: Option<[f32; 3]> = m.rd(e + 0x14);
                let field = |off: usize| m.rd::<i64>(e + off).filter(|v| *v != 0).map(at).and_then(|p| m.rd::<f32>(p).or_else(|| rd::<f32>(p)));
                if let (Some(pos), Some(radius), Some(height)) = (pos, field(0x48), field(0x58)) {
                    if pos.iter().all(|v| v.is_finite()) && (0.5..50.0).contains(&radius) && (1.0..500.0).contains(&height) {
                        out.push(Spring { block: BlockId::none(), local: pos, radius, height });
                    }
                }
            }
            break;
        }
        let Some(next) = m.rd::<i64>(param + 16 + (count - 1) * 8) else { break };
        let next = at(next);
        if next <= param || next >= m.hi {
            break;
        }
        param = next;
    }
    out
}

/// The map files read so far: resource name -> its springs (written by the scan thread).
static FILES: Mutex<Option<HashMap<String, Vec<Spring>>>> = Mutex::new(None);

/// The scan thread: every SCAN_SECS, any map file not read yet (off the game thread: a scan on it
/// froze the game, 2026-11-06).
fn scan_loop() {
    let mut logged_ptr = false;
    loop {
        std::thread::sleep(std::time::Duration::from_secs_f32(SCAN_SECS));
        let Ok(repo) = (unsafe { MsbRepository::instance() }) else { continue };
        let known: Vec<String> = FILES.lock().ok().and_then(|f| f.as_ref().map(|f| f.keys().cloned().collect())).unwrap_or_default();
        let mut found: Vec<(String, Vec<Spring>)> = Vec::new();
        for cap in repo.res_cap_holder.entries().take(2048) {
            let name = cap.file_cap.res_cap.name.to_string();
            if known.contains(&name) || found.iter().any(|(n, _)| n == &name) {
                continue;
            }
            let Some(block) = block_of(&name) else {
                found.push((name, Vec::new()));
                continue;
            };
            let Some((base, off)) = msb_base(cap as *const _ as usize) else { continue };
            if !logged_ptr {
                logged_ptr = true;
                log(&format!("GRAVLIFT: map files' bytes at MsbFileCap +0x{off:X}"));
            }
            let mut springs = read_springs(base);
            for sp in &mut springs {
                sp.block = block;
            }
            if !springs.is_empty() {
                log(&format!(
                    "GRAVLIFT: {name}: {} spirit spring(s): {}",
                    springs.len(),
                    springs.iter().map(|s| format!("({:.1}, {:.1}, {:.1}) r {:.1} up {:.0} m", s.local[0], s.local[1], s.local[2], s.radius, s.height)).collect::<Vec<_>>().join(", ")
                ));
            }
            found.push((name, springs));
        }
        if let Ok(mut f) = FILES.lock() {
            let f = f.get_or_insert_with(HashMap::new);
            for (n, s) in found {
                f.insert(n, s);
            }
        }
    }
}

fn hash(name: &str, i: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (name, i).hash(&mut h);
    h.finish()
}

/// Every frame (game thread): finds the springs, places them, hums, and presses the Warthog's jump.
pub fn tick() {
    let Ok(mut guard) = STATE.try_lock() else { return };
    let st = guard.get_or_insert_with(State::default);
    let now = Instant::now();
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else {
        st.near.clear();
        return;
    };
    if st.last_scan.is_none() {
        st.last_scan = Some(now);
        std::thread::spawn(scan_loop);
    }
    // Test hook.
    let path = crate::paths::settings("gravlifttest");
    if std::fs::read_to_string(&path).is_ok() {
        let _ = std::fs::remove_file(&path);
        let (files, total) = FILES.try_lock().ok().and_then(|f| f.as_ref().map(|f| (f.len(), f.values().map(|v| v.len()).sum::<usize>()))).unwrap_or((0, 0));
        log(&format!("GRAVLIFT TEST: {files} map files read, {total} springs; {} within {NEAR:.0} m", st.near.len()));
        let p = &player.chr_ins.modules.physics.position;
        for n in &st.near {
            log(&format!("GRAVLIFT TEST: spring at ({:.1}, {:.1}, {:.1}), {:.0} m away, up {:.0} m", n.pos[0], n.pos[1], n.pos[2], dist([p.0, p.1, p.2], n.pos), n.height));
        }
    }
    let p = &player.chr_ins.modules.physics.position;
    let me = [p.0, p.1, p.2];
    st.near.clear();
    let Ok(files) = FILES.try_lock() else { return };
    let empty = HashMap::new();
    for (name, springs) in files.as_ref().unwrap_or(&empty) {
        for (i, s) in springs.iter().enumerate() {
            if let Some(pos) = crate::ladder::block_to_phys(&player, s.block, s.local) {
                if dist(pos, me) <= NEAR {
                    let key = hash(name, i);
                    let ground = match st.ground_dy.get(&key) {
                        Some(dy) => Some(pos[1] + dy),
                        None => crate::combat::cast([pos[0], pos[1] + 6.0, pos[2]], [0.0, -12.0, 0.0]).map(|g| {
                            log(&format!("GRAVLIFT: spring {key:x}: ground {:.2} m from its centre; the pad stands there", g[1] - pos[1]));
                            st.ground_dy.insert(key, g[1] - pos[1]);
                            g[1]
                        }),
                    };
                    st.near.push(Near { pos, radius: s.radius, height: s.height, ground, key });
                }
            }
        }
    }
    drop(files);
    if let Ok(mut placed) = PLACED.lock() {
        placed.retain(|(_, until, _)| *until > now);
        for (g, _, key) in placed.iter() {
            st.near.push(Near { pos: *g, radius: PLACED_RADIUS, height: PLACED_HEIGHT, ground: Some(g[1]), key: *key });
        }
    }
    // Only lifts the camera can see: rays from the eye to the pad and 3 m above it through the
    // game's collision, every 0.2 s each (the depth test missed far hills: lifts showed through
    // the map, user 2026-11-07: "grav lifts appear through map geometry").
    let eye = crate::combat::world_view().map(|v| v.cam.eye);
    let drawn: Vec<(V3, f32)> = st
        .near
        .iter()
        .filter_map(|n| {
            let y = n.ground?;
            let base = [n.pos[0], y, n.pos[2]];
            eye.is_none_or(|e| seen(n.key, e, base)).then_some((base, n.radius))
        })
        .collect();
    if let Ok(mut d) = DRAWS.lock() {
        *d = drawn;
    }

    // The hum of the lifts close by.
    let keep: Vec<u64> = st.near.iter().filter(|n| dist(n.pos, me) <= HUM_FAR).map(|n| n.key).collect();
    st.hums.retain(|k, id| {
        let stay = keep.contains(k);
        if !stay {
            crate::sound::stop(*id);
        }
        stay
    });
    for n in st.near.iter().filter(|n| keep.contains(&n.key)) {
        let at = [n.pos[0], n.pos[1] + 1.0, n.pos[2]];
        match st.hums.get(&n.key) {
            Some(id) => crate::sound::move_to(*id, at),
            None => {
                if let Some(id) = crate::sound::play_loop("gravlift:loop", crate::sound::At::World { pos: at, near: 4.0, far: HUM_FAR }, 0.8) {
                    st.hums.insert(n.key, id);
                }
            }
        }
    }

    // The Warthog drives in: Elden Ring's own spirit-spring jump (jump pressed for it).
    if crate::warthog::active() {
        let inside = st.near.iter().find(|n| inside(n, me, -n.radius * (1.0 - HOG_INSIDE)));
        if let Some(n) = inside {
            if st.hog_last.is_none_or(|t| now.duration_since(t).as_secs_f32() >= HOG_COOLDOWN_SECS) {
                st.hog_last = Some(now);
                st.hog_jump_until = Some(now + std::time::Duration::from_secs_f32(HOG_JUMP_SECS));
                crate::sound::play("gravlift:up", crate::sound::At::World { pos: n.pos, near: 4.0, far: 60.0 }, 1.0);
                log(&format!("GRAVLIFT: the Warthog takes the lift (Elden Ring's spring jump, up {:.0} m)", n.height));
            }
        }
    }
}

/// Whether the camera at `eye` sees the lift standing at `base` (cached 0.2 s per lift).
fn seen(key: u64, eye: V3, base: V3) -> bool {
    static CACHE: Mutex<Option<HashMap<u64, (Instant, bool)>>> = Mutex::new(None);
    let Ok(mut c) = CACHE.lock() else { return true };
    let map = c.get_or_insert_with(HashMap::new);
    if let Some((t, v)) = map.get(&key) {
        if t.elapsed().as_secs_f32() < 0.2 {
            return *v;
        }
    }
    let v = [0.5f32, 3.0].iter().any(|h| {
        let t = [base[0], base[1] + h, base[2]];
        let d = [t[0] - eye[0], t[1] - eye[1], t[2] - eye[2]];
        let len = dist(t, eye);
        crate::combat::cast(eye, d).is_none_or(|hit| dist(hit, eye) >= len - 1.5)
    });
    map.insert(key, (Instant::now(), v));
    v
}

fn dist(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn inside(n: &Near, feet: V3, slack: f32) -> bool {
    let h = (feet[0] - n.pos[0]).hypot(feet[2] - n.pos[2]);
    h <= n.radius + slack && feet[1] >= n.pos[1] - ENTER_BELOW && feet[1] <= n.pos[1] + ENTER_ABOVE
}

/// Halo movement (movement.rs, on foot): the upward speed while Chief rides a lift, and the
/// column's centre (x, z) he is drawn to, if he rides one.
pub fn lift(feet: V3) -> Option<(f32, [f32; 2])> {
    let Ok(mut guard) = STATE.try_lock() else { return None };
    let st = guard.as_mut()?;
    if let Some(l) = &st.lift {
        let side = (feet[0] - l.centre[0]).hypot(feet[2] - l.centre[1]);
        if feet[1] >= l.top - RELEASE_BELOW_TOP || side > l.radius + LEAVE_SLACK {
            log(&format!("GRAVLIFT: Chief let go at {:.1} m below the top", (l.top - feet[1]).max(0.0)));
            st.released = feet[1] >= l.top - RELEASE_BELOW_TOP;
            st.lift = None;
            st.safe_landing = true;
            st.needs_exit = true;
            return None;
        }
        // Slowing over the last metres so he tops out gently, as Halo's lifts do.
        return Some((((l.top - feet[1]) * 2.0).clamp(2.5, LIFT_SPEED), l.centre));
    }
    // Not again until he has stepped out of every lift since the last ride.
    if st.needs_exit {
        if !st.near.iter().any(|n| inside(n, feet, 1.0)) {
            st.needs_exit = false;
        }
        return None;
    }
    let n = *st.near.iter().find(|n| inside(n, feet, 0.0))?;
    st.lift = Some(Lift { key: n.key, top: n.pos[1] + n.height, centre: [n.pos[0], n.pos[2]], radius: n.radius });
    crate::sound::play("gravlift:up", crate::sound::At::World { pos: n.pos, near: 4.0, far: 60.0 }, 1.0);
    log(&format!("GRAVLIFT: Chief rides the lift up {:.0} m (spring {:x})", n.height, n.key));
    Some((LIFT_SPEED.min((n.height * 2.0).max(2.5)), [n.pos[0], n.pos[2]]))
}

/// Movement: true once when Chief tops out (he is thrown forward off the lift, as in Halo).
pub fn take_release() -> bool {
    let Ok(mut guard) = STATE.try_lock() else { return false };
    guard.as_mut().is_some_and(|st| std::mem::take(&mut st.released))
}

/// Movement landed: true once after a lift (no hard-landing damage).
pub fn take_safe_landing() -> bool {
    let Ok(mut guard) = STATE.try_lock() else { return false };
    guard.as_mut().is_some_and(|st| std::mem::take(&mut st.safe_landing))
}

/// Input: the Warthog's jump is pressed for the lift.
pub fn force_jump() -> bool {
    STATE.try_lock().ok().and_then(|g| g.as_ref().and_then(|st| st.hog_jump_until)).is_some_and(|t| Instant::now() < t)
}

/// The lifts to draw (physics space, on the ground under each spring): position, radius.
pub fn draws() -> Vec<(V3, f32)> {
    DRAWS.lock().map(|d| d.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_names() {
        let b = block_of("m60_38_42_00").unwrap();
        assert_eq!((b.area(), b.block(), b.region(), b.index()), (60, 38, 42, 0));
        let b = block_of("map:/mapstudio/m60_13_13_02.msb").unwrap();
        assert_eq!((b.area(), b.block(), b.region(), b.index()), (60, 13, 13, 2));
    }
}
