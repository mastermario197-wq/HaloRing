//! Elden Ring re-centres its physics (Havok) space as you travel: every few dozen metres, and on
//! loads, every Havok position (characters, the camera, ray casts) jumps by the same amount (the
//! log's "MOVE: warped 33.0 m"). Block positions (the map's own coordinates) don't. The mod keeps
//! things in Havok space between frames (pickups, flying projectiles, grenades, effects,
//! contrails), so without this they jump away, float or sink.
//!
//! Each tick: the gap between the player's Havok position and block position only changes when the
//! Havok space moved (walking moves both alike). When it changes within the same block, everything
//! stored is moved by the same amount.
//!
//! Loads (deaths, warps, quitting to the title) pass through a few frames where the player is back
//! in another block and an in-between Havok state (seen 2026-10-23: a bogus 79 m jump right after
//! Continue). So when the player reappears, nothing is moved for SETTLE_SECS; then the settled state
//! is compared with the one from before the load, and the net difference applied once.
//!
//! Across a block change the gap can't be compared (the block position starts over in the new
//! block), so there a re-centring is the player's Havok position jumping more than a body moves in a
//! frame; the jump less the last frame's own motion is the shift. A long fall under Leyndell crossed
//! blocks on every one of ~50 re-centrings, none was followed, and the guns Chief had dropped ended
//! up far above the city (user, 2026-11-08: "the weapons that were there before i died seemed to
//! have went really high").

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eldenring::cs::PlayerIns;

use crate::combat::V3;
use crate::log;

/// Smaller gap changes are the two positions updating a frame apart, not a re-centring.
const MIN_SHIFT: f32 = 0.5;
/// How long after a load before the physics space is trusted again.
const SETTLE_SECS: f32 = 3.0;
/// A Havok position jump between two ticks within these is a re-centring (a body moves less than
/// the lower one in a frame; farther than the upper one is a warp).
const JUMP_MIN: f32 = 3.0;
const JUMP_MAX: f32 = 100.0;

struct State {
    /// The last trusted (block, gap).
    last: Option<(i32, V3)>,
    /// The player was gone (a load); set while they're missing.
    gone: bool,
    /// Back from a load: ignore changes until then.
    settle_until: Option<Instant>,
    /// The player's Havok position last tick, and how far it moved in the last ordinary tick.
    last_h: Option<V3>,
    motion: V3,
}
static STATE: Mutex<State> =
    Mutex::new(State { last: None, gone: false, settle_until: None, last_h: None, motion: [0.0; 3] });

pub fn tick() {
    let Ok(mut st) = STATE.try_lock() else { return };
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else {
        st.gone = true;
        st.last_h = None;
        return;
    };
    let now = Instant::now();
    if std::mem::take(&mut st.gone) || (st.last.is_none() && st.settle_until.is_none()) {
        st.settle_until = Some(now + Duration::from_secs_f32(SETTLE_SECS));
    }
    let h = &player.chr_ins.modules.physics.position;
    let b = &player.block_position;
    // BlockId's value is private: compare its four bytes.
    let block: i32 = unsafe { std::ptr::read_unaligned(&player.current_block_id as *const _ as *const i32) };
    let gap = [h.0 - b.x, h.1 - b.y, h.2 - b.z];
    if !gap.iter().all(|v| v.is_finite()) {
        return;
    }
    let hp = [h.0, h.1, h.2];
    // Last tick's Havok position (the motion tracked for ordinary ticks).
    let prev_h = st.last_h.replace(hp);
    let jump = prev_h.map(|q| [hp[0] - q[0], hp[1] - q[1], hp[2] - q[2]]);
    let jump_len = jump.map_or(0.0, |j| (j[0] * j[0] + j[1] * j[1] + j[2] * j[2]).sqrt());
    let motion = st.motion;
    if let Some(j) = jump.filter(|_| jump_len < JUMP_MIN) {
        st.motion = j;
    }
    if st.settle_until.is_some_and(|t| now < t) {
        return;
    }
    let after_load = st.settle_until.take().is_some();
    if let Some((pb, pg)) = st.last {
        if pb == block {
            let d = [gap[0] - pg[0], gap[1] - pg[1], gap[2] - pg[2]];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if len > MIN_SHIFT {
                log(&format!(
                    "ORIGIN: the physics space moved by ({:.1}, {:.1}, {:.1}){}; moving pickups, projectiles and effects with it",
                    d[0],
                    d[1],
                    d[2],
                    if after_load { " across a load" } else { "" }
                ));
                shift_all(d);
            } else if after_load {
                log("ORIGIN: same physics space after the load");
            }
        } else if after_load {
            log("ORIGIN: back in another block after a load; pickups stay where they were");
        } else if let Some(j) = jump.filter(|_| jump_len > JUMP_MIN && jump_len < JUMP_MAX) {
            // Into another block in the same tick as a re-centring: the Havok jump tells it.
            let d = [j[0] - motion[0], j[1] - motion[1], j[2] - motion[2]];
            log(&format!(
                "ORIGIN: the physics space moved by ({:.1}, {:.1}, {:.1}) while crossing into another block; moving pickups, projectiles and effects with it",
                d[0], d[1], d[2]
            ));
            shift_all(d);
        }
    }
    st.last = Some((block, gap));
}

fn shift_all(d: V3) {
    crate::pickups::shift(d);
    crate::combat::shift(d);
    crate::fx::shift(d);
    crate::trails::shift(d);
}
