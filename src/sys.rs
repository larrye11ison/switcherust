//! Small Win32 helpers shared by the switcher and the settings process.

use std::ffi::c_void;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const MAIN_CLASS: &str = "Switcherust.Main";
pub const SETTINGS_TITLE: &str = "switcherust, the Rust Switcher — Settings";
pub const RUN_VALUE: &str = "Switcherust";

/// Messages understood by the main (tray) window.
pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_RELOAD: u32 = WM_APP + 2;
pub const WM_APP_HOOK_TAB: u32 = WM_APP + 3;
pub const WM_APP_HOOK_ALT_UP: u32 = WM_APP + 4;
pub const WM_APP_REFRESH_ICONS: u32 = WM_APP + 5;
pub const WM_APP_TABS_READY: u32 = WM_APP + 6;
pub const WM_APP_SHOW: u32 = WM_APP + 7;

/// Bits returned by WM_APP_RELOAD.
pub const RELOAD_OK: isize = 1;
pub const RELOAD_HOTKEY_OK: isize = 2;
pub const RELOAD_HOOK_OK: isize = 4;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn reg_dword(subkey: &str, value: &str) -> Option<u32> {
    let mut data: u32 = 0;
    let mut size = 4u32;
    let k = wide(subkey);
    let v = wide(value);
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut data as *mut u32 as *mut c_void, &mut size)
    };
    (r == ERROR_SUCCESS).then_some(data)
}

fn reg_binary(subkey: &str, value: &str, out: &mut [u8]) -> bool {
    let mut size = out.len() as u32;
    let k = wide(subkey);
    let v = wide(value);
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), out.as_mut_ptr() as *mut c_void, &mut size)
    };
    r == ERROR_SUCCESS
}

pub fn reg_string(subkey: &str, value: &str) -> Option<String> {
    let k = wide(subkey);
    let v = wide(value);
    let mut buf = vec![0u16; 2048];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut c_void, &mut size)
    };
    (r == ERROR_SUCCESS).then(|| from_wide(&buf))
}

/// True when Windows "app mode" is dark.
pub fn system_dark() -> bool {
    reg_dword(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme") == Some(0)
}

/// Accent colors as (r,g,b): (accent, lighter variant for dark backgrounds, darker variant for light backgrounds).
pub fn accent_colors() -> ((u8, u8, u8), (u8, u8, u8), (u8, u8, u8)) {
    let mut pal = [0u8; 32];
    if reg_binary(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent", "AccentPalette", &mut pal) {
        let c = |i: usize| (pal[i * 4], pal[i * 4 + 1], pal[i * 4 + 2]);
        // Palette order: Light3, Light2, Light1, Accent, Dark1, Dark2, Dark3, (unused)
        return (c(3), c(1), c(4));
    }
    if let Some(abgr) = reg_dword(r"Software\Microsoft\Windows\DWM", "AccentColor") {
        let rgb = ((abgr & 0xFF) as u8, ((abgr >> 8) & 0xFF) as u8, ((abgr >> 16) & 0xFF) as u8);
        return (rgb, rgb, rgb);
    }
    ((0, 103, 192), (76, 194, 255), (0, 90, 158))
}

pub fn resolve_dark(choice: crate::config::ThemeChoice) -> bool {
    match choice {
        crate::config::ThemeChoice::System => system_dark(),
        crate::config::ThemeChoice::Dark => true,
        crate::config::ThemeChoice::Light => false,
    }
}

/// Undocumented-but-stable uxtheme ordinals (used by Explorer, Notepad++, Windows Terminal...)
/// that make Win32 popup menus follow dark mode.
pub fn enable_dark_menus(mode: u32 /* 0 default, 1 allow dark, 2 force dark, 3 force light */) {
    unsafe {
        let name = wide("uxtheme.dll");
        let h = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if h.is_null() {
            return;
        }
        // #135 SetPreferredAppMode, #136 FlushMenuThemes
        if let Some(f) = GetProcAddress(h, 135usize as *const u8) {
            let set: extern "system" fn(u32) -> u32 = std::mem::transmute(f);
            set(mode);
        }
        if let Some(f) = GetProcAddress(h, 136usize as *const u8) {
            let flush: extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// One-time move of the "run at sign-in" entry from the pre-rename value name.
pub fn migrate_run_key() {
    const OLD: &str = "SwitcherooRust";
    if reg_string(RUN_KEY, OLD).is_some() {
        let k = wide(RUN_KEY);
        let v = wide(OLD);
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr()) };
        set_run_on_startup(true);
    }
}

pub fn run_on_startup_enabled() -> bool {
    reg_string(RUN_KEY, RUN_VALUE).is_some()
}

pub fn set_run_on_startup(on: bool) -> bool {
    let k = wide(RUN_KEY);
    let v = wide(RUN_VALUE);
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = wide(&format!("\"{}\" --autostart", exe.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), REG_SZ, cmd.as_ptr() as *const c_void, (cmd.len() * 2) as u32) == ERROR_SUCCESS
        } else {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr());
            r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND
        }
    }
}

pub fn find_main_window() -> HWND {
    let c = wide(MAIN_CLASS);
    unsafe { FindWindowW(c.as_ptr(), std::ptr::null()) }
}

pub fn find_settings_window() -> HWND {
    let t = wide(SETTINGS_TITLE);
    unsafe { FindWindowW(std::ptr::null(), t.as_ptr()) }
}

/// Bring an existing window to the front (restoring if minimised).
pub fn focus_window(h: HWND) {
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        SetForegroundWindow(h);
    }
}

/// Open the settings window: focus an existing one or launch `exe --settings`.
pub fn open_settings(page: Option<&str>, welcome: bool) {
    let h = find_settings_window();
    if !h.is_null() {
        focus_window(h);
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--settings");
    if let Some(p) = page {
        cmd.arg(format!("--page={p}"));
    }
    if welcome {
        cmd.arg("--welcome");
    }
    let _ = cmd.spawn();
}

/// Ask the running switcher to reload its config. Returns RELOAD_* bits, or None if not running.
pub fn notify_reload() -> Option<isize> {
    let h = find_main_window();
    if h.is_null() {
        return None;
    }
    let mut result: usize = 0;
    let ok = unsafe { SendMessageTimeoutW(h, WM_APP_RELOAD, 0, 0, SMTO_ABORTIFHUNG, 2000, &mut result) };
    (ok != 0).then_some(result as isize)
}

pub fn open_in_explorer(path: &std::path::Path, select: bool) {
    let mut cmd = std::process::Command::new("explorer.exe");
    if select {
        cmd.arg(format!("/select,{}", path.display()));
    } else {
        cmd.arg(path);
    }
    let _ = cmd.spawn();
}
