//! Halo 2's main menu music on Elden Ring's title menu (user, 2026-10-30: "i want to change elden
//! rings main menu music to halo 2s main menu music").
//!
//! Elden Ring's title music (sd/wem/48/485927883.wem, the one file Wwise streams there) is replaced
//! with silence by the title package; this plays Halo 2's instead through the mod's sound engine:
//! its intro, then its four loop parts at random, as Halo 2's looping sound does. It plays while the
//! game has no world (WorldChrMan absent: the title and its menus; in-world loads keep it) and fades
//! out once the world loads. Its volume follows the game's Master and Music settings.
//!
//! Each game's own menu music with its menu behind the title (user, 2026-11-14: "whatever title screen
//! you get at the beginning of the game to have its matching title screen music (not just halo 2s
//! anymore)"): the Master Chief Collection's menu suite of Halo CE, 3, ODST, Reach or 4
//! (sounds_title.bin, TitleMusic.cs), its pieces in order; Halo 2's menu keeps Halo 2's own. A new
//! menu after quitting to the title brings its music.
//!
//! Settings: menu_music=0 in halomod_sound.txt turns it off.

use std::time::Duration;

use eldenring::cs::WorldChrMan;
use fromsoftware_shared::FromStatic;

use crate::log;

const FADE_SECS: f32 = 2.0;
/// Halo 2 mixed its menu music a little hot next to Elden Ring's.
const LEVEL: f32 = 0.8;

fn enabled() -> bool {
    let text = std::fs::read_to_string(crate::paths::settings("sound")).unwrap_or_default();
    !text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "menu_music" && v.trim() == "0"))
}

/// The music voice's gain: the game's music volume over its effects volume (the engine's master
/// voice already carries master x effects).
pub(crate) fn gain() -> f32 {
    let music = crate::eldenhud::music_volume().unwrap_or(1.0);
    let fx = crate::eldenhud::effects_volume().unwrap_or(1.0);
    if fx <= 0.001 { 0.0 } else { (LEVEL * music / fx).min(8.0) }
}

pub fn start() {
    if !enabled() {
        log("MUSIC: menu music off (menu_music=0)");
        return;
    }
    let _ = std::thread::Builder::new().name("halomod-menumusic".into()).spawn(|| {
        let mut playing = false;
        let mut missing_logged = false;
        let mut last_gain = -1.0f32;
        // The menu (game) whose music plays.
        let mut played: Option<String> = None;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            if !crate::sound::ready() {
                continue;
            }
            let title = unsafe { WorldChrMan::instance() }.is_err();
            if title {
                crate::eldenhud::log_title_ui();
                crate::eldenhud::title_probe();
            }
            let menu = crate::titlevideo::current();
            // Back at the title with another game's menu: its music.
            if title && playing && menu != played {
                playing = false;
            }
            if title && !playing {
                let g = gain();
                let own = menu.as_deref().filter(|k| *k != "h2").map(|k| format!("music:title_{k}:loop"));
                if let Some(key) = own.as_ref().filter(|k| crate::sound::has(k)) {
                    if crate::sound::music_start_in_order(key, g) {
                        playing = true;
                        last_gain = g;
                        log(&format!("MUSIC: title menu: {}'s menu music", menu.as_deref().unwrap_or("?")));
                    }
                } else if crate::sound::music_start("music:menu:in", "music:menu:loop", g) {
                    playing = true;
                    last_gain = g;
                    if let Some(k) = own {
                        log(&format!("MUSIC: no {k} in the sound packs (sounds_title.bin; run the setup again): Halo 2's"));
                    }
                    log("MUSIC: title menu: Halo 2's menu music");
                } else if !missing_logged {
                    missing_logged = true;
                    log("MUSIC: no menu music in the sound packs (sounds_menu.bin; run the setup again)");
                }
                played = menu;
            } else if !title && playing {
                crate::sound::music_stop(FADE_SECS);
                playing = false;
                log("MUSIC: world loaded: menu music fading out");
            } else if playing {
                let g = gain();
                if (g - last_gain).abs() > 0.01 {
                    crate::sound::music_gain(g);
                    last_gain = g;
                }
            }
        }
    });
}
