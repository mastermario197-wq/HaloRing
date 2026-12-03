//! Where the mod's files are. A shared install keeps everything next to the mod's DLL:
//!
//!   <mod folder>\halomod_rs.dll
//!   <mod folder>\data\        Halo 2 data built from the player's own maps (setup.bat)
//!   <mod folder>\settings\    optional halomod_<name>.txt settings files
//!   <mod folder>\halomod.log
//!
//! The original development setup (data in C:\Modding\halo2-converted\runtime, settings and the log
//! in C:\Users\Public) is used whenever the mod folder has no data folder.

use std::path::PathBuf;
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};

const LEGACY_DATA: &str = "C:\\Modding\\halo2-converted\\runtime";
const LEGACY_SETTINGS: &str = "C:\\Users\\Public";

/// The folder holding this DLL.
pub fn mod_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let mut module = HMODULE::default();
        let here = mod_dir as *const () as *const u16;
        let found = unsafe {
            GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, PCWSTR(here), &mut module)
        };
        if found.is_ok() {
            let mut buf = [0u16; 1024];
            let n = unsafe { GetModuleFileNameW(Some(module), &mut buf) } as usize;
            if n > 0 && n < buf.len() {
                let p = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
                if let Some(dir) = p.parent() {
                    return dir.to_path_buf();
                }
            }
        }
        PathBuf::from(".")
    })
}

/// True when the mod runs from a shared install (a data folder next to the DLL).
pub fn packaged() -> bool {
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| mod_dir().join("data").join("viewmodels.bin").exists())
}

/// The Halo 2 data folder.
pub fn data_dir() -> String {
    if packaged() {
        mod_dir().join("data").to_string_lossy().into_owned()
    } else {
        LEGACY_DATA.to_string()
    }
}

/// A file in the Halo 2 data folder.
pub fn data(file: &str) -> String {
    format!("{}\\{file}", data_dir())
}

/// The folder the Tester tools write their requests to, wherever the tools themselves are
/// (%PUBLIC%\HaloRing): run from inside the zip or another copy of the mod they used to write into
/// a settings folder the game never read (user, 2026-11-20: a friend "says they dont work").
pub fn tester_dir() -> String {
    let public = std::env::var("PUBLIC").unwrap_or_else(|_| LEGACY_SETTINGS.to_string());
    format!("{public}\\HaloRing")
}

/// A Tester tools request, halomod_<name>.txt: the settings file when it's there, else the one in
/// the Tester tools' own folder. Returns the path to read (and delete).
pub fn request(name: &str) -> String {
    let own = settings(name);
    if std::path::Path::new(&own).exists() {
        return own;
    }
    let shared = format!("{}\\halomod_{name}.txt", tester_dir());
    if std::path::Path::new(&shared).exists() { shared } else { own }
}

/// A settings file, halomod_<name>.txt: in the mod's settings folder when it's there, else the
/// development location.
pub fn settings(name: &str) -> String {
    let file = format!("halomod_{name}.txt");
    let local = mod_dir().join("settings").join(&file);
    if packaged() || local.exists() {
        local.to_string_lossy().into_owned()
    } else {
        format!("{LEGACY_SETTINGS}\\{file}")
    }
}

/// Sets `key=value` lines in a settings file (the pause menu's Settings, pausemenu.rs): each key's
/// line is replaced where it is (comments and other lines kept), or added at the end.
pub fn set_settings(name: &str, pairs: &[(&str, String)]) {
    let path = settings(name);
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (key, value) in pairs {
        let line = format!("{key}={value}");
        let at = lines.iter().position(|l| {
            let l = l.split('#').next().unwrap_or("");
            l.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        });
        match at {
            Some(i) => lines[i] = line,
            None => lines.push(line),
        }
    }
    if let Some(dir) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::write(&path, lines.join("\r\n") + "\r\n") {
        Ok(()) => crate::log(&format!("SETTINGS: {path}: {}", pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "))),
        Err(e) => crate::log(&format!("SETTINGS: could not write {path}: {e}")),
    }
}

/// The log file.
pub fn log_file() -> String {
    if packaged() {
        mod_dir().join("halomod.log").to_string_lossy().into_owned()
    } else {
        format!("{LEGACY_SETTINGS}\\halomod_rs.log")
    }
}
