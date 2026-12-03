//! Tester tools (user, 2026-11-13: "for my friend to test can i also make him the tools like dropping
//! every weapon, respawning bosses, unlock all graces"). The package's "Tester tools" folder holds .bat
//! files that write the test hooks' settings files (droptest "all", laddertest "graces" / "bosses here"
//! / "bosses all" / "god on" / "god off"); the hooks confirm on screen here, with the HUD's prompts,
//! for a few seconds (the log alone was no use to a tester).

use std::sync::Mutex;
use std::time::Instant;

const SHOW_SECS: f32 = 6.0;

static MESSAGE: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// Shows `m` on screen for a few seconds (and logs it).
pub fn say(m: impl Into<String>) {
    let m = m.into();
    crate::log(&format!("TESTER: {m}"));
    if let Ok(mut g) = MESSAGE.lock() {
        *g = Some((m, Instant::now()));
    }
}

/// The message to show now, if any.
pub fn message() -> Option<String> {
    let g = MESSAGE.lock().ok()?;
    g.as_ref().filter(|(_, t)| t.elapsed().as_secs_f32() < SHOW_SECS).map(|(m, _)| m.clone())
}
