//! Frame timer: how long the game's frames take and how much of that is the mod's own work, part by
//! part (user, 2026-11-11: "when close to a terminal the frames drop", then at a door). Every 5 s
//! while frames run slow (under 50 fps), and once a minute otherwise, one log line:
//! "PERF: 15 fps (frames 66.7 ms, longest 80.1 ms); mod per frame: render 1.20 ms (longest 3.10), ...".
//! When the mod's parts add up to little of the frame, the time goes to the game or the GPU.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use crate::log;

#[derive(Default)]
struct Part {
    total_us: u64,
    longest_us: u64,
}

struct Acc {
    since: Instant,
    last_frame: Option<Instant>,
    frames: u32,
    longest_frame_us: u64,
    parts: HashMap<&'static str, Part>,
    quiet_reports: u32,
}

static ACC: Mutex<Option<Acc>> = Mutex::new(None);

/// Times the rest of the scope as `name`.
pub struct Span {
    name: &'static str,
    start: Instant,
}

pub fn span(name: &'static str) -> Span {
    Span { name, start: Instant::now() }
}

impl Drop for Span {
    fn drop(&mut self) {
        let us = self.start.elapsed().as_micros() as u64;
        if let Ok(mut g) = ACC.lock() {
            let a = g.get_or_insert_with(new_acc);
            let p = a.parts.entry(self.name).or_default();
            p.total_us += us;
            p.longest_us = p.longest_us.max(us);
        }
    }
}

fn new_acc() -> Acc {
    Acc { since: Instant::now(), last_frame: None, frames: 0, longest_frame_us: 0, parts: HashMap::new(), quiet_reports: 0 }
}

/// Once per game frame (the frame task).
pub fn frame() {
    let now = Instant::now();
    let Ok(mut g) = ACC.lock() else { return };
    let a = g.get_or_insert_with(new_acc);
    if let Some(t) = a.last_frame {
        let us = now.duration_since(t).as_micros() as u64;
        a.frames += 1;
        a.longest_frame_us = a.longest_frame_us.max(us);
    }
    a.last_frame = Some(now);
    let secs = now.duration_since(a.since).as_secs_f32();
    if secs < 5.0 || a.frames == 0 {
        return;
    }
    let frame_ms = secs * 1000.0 / a.frames as f32;
    let fps = a.frames as f32 / secs;
    let slow = fps < 50.0;
    a.quiet_reports += 1;
    if slow || a.quiet_reports >= 12 {
        a.quiet_reports = 0;
        let mut parts: Vec<_> = a.parts.iter().collect();
        parts.sort_by(|x, y| y.1.total_us.cmp(&x.1.total_us));
        let n = a.frames as f32;
        let mod_ms: f32 = parts.iter().map(|(_, p)| p.total_us as f32 / 1000.0 / n).sum();
        let list: Vec<String> = parts
            .iter()
            .take(8)
            .map(|(k, p)| format!("{k} {:.2} ms (longest {:.2})", p.total_us as f32 / 1000.0 / n, p.longest_us as f32 / 1000.0))
            .collect();
        log(&format!(
            "PERF: {fps:.0} fps (frames {frame_ms:.1} ms, longest {:.1} ms){}; mod {mod_ms:.2} ms per frame: {}",
            a.longest_frame_us as f32 / 1000.0,
            if slow { " SLOW" } else { "" },
            list.join(", ")
        ));
    }
    let q = a.quiet_reports;
    *a = new_acc();
    a.quiet_reports = q;
    a.last_frame = Some(now);
}
