//! Scripted controller input, so an agent can test the mod in the real game without a pad in
//! its hands. Write lines to the "testinput" settings file (development:
//! C:\Users\Public\halomod_testinput.txt), one press per line:
//!
//!   <start_ms> <control> <duration_ms> [value]
//!   0 RT 800          right trigger from now for 0.8 s
//!   1000 RX 300 0.6   right stick x = 0.6 from 1.0 s to 1.3 s
//!
//! Controls: A B X Y LB RB LS RS BACK START DUP DDOWN DLEFT DRIGHT (buttons), LT RT (value 0..1,
//! default 1), LX LY RX RY (value -1..1, default 1). The mod reads and deletes the file (checked
//! every 100 ms) and logs TESTINPUT lines. Presses are added on top of the real controller, and
//! work with no controller connected.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::log;

#[derive(Clone, Copy)]
enum Control {
    Button(u16),
    LeftTrigger,
    RightTrigger,
    Stick(usize), // 0 LX, 1 LY, 2 RX, 3 RY
}

struct Press {
    from: Instant,
    to: Instant,
    control: Control,
    value: f32,
}

static PRESSES: Mutex<Vec<Press>> = Mutex::new(Vec::new());
static LAST_POLL: Mutex<Option<Instant>> = Mutex::new(None);

fn control(name: &str) -> Option<Control> {
    Some(match name.to_ascii_uppercase().as_str() {
        "DUP" => Control::Button(0x0001),
        "DDOWN" => Control::Button(0x0002),
        "DLEFT" => Control::Button(0x0004),
        "DRIGHT" => Control::Button(0x0008),
        "START" => Control::Button(0x0010),
        "BACK" => Control::Button(0x0020),
        "LS" => Control::Button(0x0040),
        "RS" => Control::Button(0x0080),
        "LB" => Control::Button(0x0100),
        "RB" => Control::Button(0x0200),
        "A" => Control::Button(0x1000),
        "B" => Control::Button(0x2000),
        "X" => Control::Button(0x4000),
        "Y" => Control::Button(0x8000),
        "LT" => Control::LeftTrigger,
        "RT" => Control::RightTrigger,
        "LX" => Control::Stick(0),
        "LY" => Control::Stick(1),
        "RX" => Control::Stick(2),
        "RY" => Control::Stick(3),
        _ => return None,
    })
}

/// Picks up a new script file. Called often from the input thread; reads the disk every 100 ms.
pub fn poll() {
    {
        let mut last = LAST_POLL.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let path = crate::paths::settings("testinput");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    let added = queue(&text);
    log(&format!("TESTINPUT: {added} presses queued"));
}

/// Presses from the mod itself, in the file's line format (the "Return to entrance" question
/// answered YES: input.rs). Returns how many were queued.
pub fn queue(text: &str) -> usize {
    let now = Instant::now();
    let mut added = 0;
    let mut presses = PRESSES.lock().unwrap();
    presses.retain(|p| p.to + Duration::from_millis(1500) > now);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let parsed = (|| {
            let start: u64 = f.first()?.parse().ok()?;
            let c = control(f.get(1)?)?;
            let dur: u64 = f.get(2)?.parse().ok()?;
            let value: f32 = match f.get(3) {
                Some(v) => v.parse().ok()?,
                None => 1.0,
            };
            Some((start, c, dur, value))
        })();
        match parsed {
            Some((start, c, dur, value)) => {
                let from = now + Duration::from_millis(start);
                presses.push(Press { from, to: from + Duration::from_millis(dur), control: c, value: value.clamp(-1.0, 1.0) });
                added += 1;
            }
            None => log(&format!("TESTINPUT: line ignored: {line}")),
        }
    }
    added
}

/// True while scripted presses run, and for a moment after the last one ends: with no real
/// controller the scripted pad stays connected (idle) then, so its button releases are seen.
pub fn active() -> bool {
    let now = Instant::now();
    PRESSES
        .lock()
        .map(|p| p.iter().any(|x| x.from <= now && now < x.to + Duration::from_millis(1500)))
        .unwrap_or(false)
}

/// Adds the presses held right now to a pad state: (buttons, left trigger, right trigger, sticks).
/// Returns false when nothing is held (the state is left alone).
pub fn apply(buttons: &mut u16, lt: &mut u8, rt: &mut u8, mut sticks: [&mut i16; 4]) -> bool {
    let now = Instant::now();
    let Ok(presses) = PRESSES.lock() else { return false };
    let mut any = false;
    for p in presses.iter().filter(|p| p.from <= now && now < p.to) {
        any = true;
        let trigger = (p.value.abs() * 255.0).round() as u8;
        match p.control {
            Control::Button(bit) => *buttons |= bit,
            Control::LeftTrigger => *lt = (*lt).max(trigger),
            Control::RightTrigger => *rt = (*rt).max(trigger),
            Control::Stick(i) => *sticks[i] = (p.value * 32767.0).round() as i16,
        }
    }
    any
}
