//! The game window's keyboard focus. Elden Ring reads the pad only while its window is the
//! foreground window, but the mod reads the pad itself: with focus elsewhere (the launcher's
//! console, another app) every Halo control still worked and only the game's own menu (Start) did
//! nothing (user, 2026-11-06: "the pause menu wouldnt pop up", Alt+F4 to quit; the log showed
//! the game polling the pad 60 times a second and never opening its menu).

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PeekMessageW,
    PostMessageW, SetForegroundWindow, ShowWindow, MSG, PM_NOREMOVE, SW_RESTORE, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
};

use crate::log;

static GAME_WINDOW: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn find_window(h: HWND, out: LPARAM) -> BOOL {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    if pid == unsafe { GetCurrentProcessId() } && unsafe { IsWindowVisible(h) }.as_bool() {
        unsafe { *(out.0 as *mut isize) = h.0 as isize };
        return BOOL(0); // found: stop
    }
    BOOL(1)
}

/// The game's main (visible) window.
fn game_window() -> Option<HWND> {
    let cached = GAME_WINDOW.load(Ordering::Relaxed);
    if cached != 0 {
        return Some(HWND(cached as *mut _));
    }
    let mut found: isize = 0;
    let _ = unsafe { EnumWindows(Some(find_window), LPARAM(&mut found as *mut isize as isize)) };
    if found == 0 {
        return None;
    }
    GAME_WINDOW.store(found, Ordering::Relaxed);
    Some(HWND(found as *mut _))
}

/// A key press (down, then up) posted to the game's window: only that window gets it, wherever the
/// focus is (newgame.rs: End in the reopened name field).
pub fn post_key(vk: u32) -> bool {
    let Some(h) = game_window() else { return false };
    let down = unsafe { PostMessageW(Some(h), WM_KEYDOWN, WPARAM(vk as usize), LPARAM(1)) }.is_ok();
    let _ = unsafe { PostMessageW(Some(h), WM_KEYUP, WPARAM(vk as usize), LPARAM(0xC000_0001u32 as i32 as isize)) };
    down
}

/// Whether one of the game's windows has the keyboard focus.
pub fn focused() -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
    pid == unsafe { GetCurrentProcessId() }
}

/// Brings the game window to the front with the keyboard focus (Windows only lets the foreground
/// process do that, so this thread borrows the foreground thread's input state for the call).
pub fn refocus() -> bool {
    let Some(h) = game_window() else {
        log("FOCUS: the game window wasn't found");
        return false;
    };
    unsafe {
        // AttachThreadInput needs this thread to have a message queue.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let fg = GetForegroundWindow();
        let fg_thread = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = BringWindowToTop(h);
        let ok = SetForegroundWindow(h).as_bool();
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        ok
    }
}

/// Closes the game as its window's close button does (the pause menu's Quit to desktop, from the
/// title screen once the game has saved).
pub fn close_game() -> bool {
    let Some(h) = game_window() else {
        log("FOCUS: the game window wasn't found (close)");
        return false;
    };
    let ok = unsafe { PostMessageW(Some(h), WM_CLOSE, Default::default(), Default::default()) }.is_ok();
    log(&format!("FOCUS: close the game: {ok}"));
    ok
}
