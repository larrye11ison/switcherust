//! Persistent settings (JSON in %APPDATA%\Switcherust\config.json).

use crate::matching::MatchSettings;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Win32 virtual-key code.
    pub vk: u32,
}

impl Default for Hotkey {
    fn default() -> Self {
        Hotkey { ctrl: false, alt: true, shift: false, win: false, vk: 0x20 }
    }
}

impl Hotkey {
    pub fn label(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.win {
            s.push_str("Win+");
        }
        s.push_str(&key_name(self.vk));
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortMode {
    /// Most recently used first (Windows' own Alt+Tab order).
    Recent,
    Title,
    Process,
}

/// Which monitor the switcher opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MonitorChoice {
    /// The monitor marked "Make this my main display" in Windows display settings.
    Primary,
    /// The monitor showing the window that currently has keyboard focus.
    ActiveWindow,
    /// The monitor under the mouse pointer.
    MouseCursor,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub monitor: MonitorChoice,
    /// Initial order each time the switcher opens (Alt+S cycles it while open).
    pub default_sort: SortMode,
    pub hotkey_enabled: bool,
    pub hotkey: Hotkey,
    /// Replace Windows' Alt+Tab (low-level keyboard hook).
    pub alt_tab: bool,
    pub startup_notification: bool,
    pub theme: ThemeChoice,
    /// Logical (96-dpi) pixels.
    pub width: u32,
    pub max_rows: u32,
    pub show_icons: bool,
    pub show_process: bool,
    pub show_numbers: bool,
    /// Search inside browser windows for their tabs (UI Automation, background).
    pub search_tabs: bool,
    /// Process names (e.g. "chrome.exe") whose tabs are enumerated.
    pub tab_processes: Vec<String>,
    /// Process names whose windows are never listed.
    pub excluded: Vec<String>,
    pub matching: MatchSettings,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            monitor: MonitorChoice::Primary,
            default_sort: SortMode::Recent,
            hotkey_enabled: true,
            hotkey: Hotkey::default(),
            alt_tab: false,
            startup_notification: true,
            theme: ThemeChoice::System,
            width: 720,
            max_rows: 12,
            show_icons: true,
            show_process: true,
            show_numbers: true,
            search_tabs: false,
            tab_processes: ["chrome.exe", "msedge.exe", "brave.exe", "vivaldi.exe", "firefox.exe", "opera.exe"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            excluded: vec![],
            matching: MatchSettings::default(),
        }
    }
}

pub fn dir() -> PathBuf {
    // Override for screenshots/testing, so the real settings are never touched.
    if let Some(d) = std::env::var_os("SWITCHERUST_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("Switcherust")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

/// One-time move from the app's pre-rename folder (%APPDATA%\SwitcherooRust).
fn migrate_old_dir() {
    if path().exists() || std::env::var_os("SWITCHERUST_CONFIG_DIR").is_some() {
        return;
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let old = base.join("SwitcherooRust").join("config.json");
    if old.exists() && std::fs::create_dir_all(dir()).is_ok() {
        let _ = std::fs::copy(&old, path());
    }
}

/// Returns the config and whether the file existed.
pub fn load() -> (Config, bool) {
    migrate_old_dir();
    match std::fs::read_to_string(path()) {
        Ok(s) => (serde_json::from_str(&s).unwrap_or_default(), true),
        Err(_) => (Config::default(), false),
    }
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    std::fs::create_dir_all(dir())?;
    let tmp = dir().join("config.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(cfg).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, path())
}

/// Keys offered in the settings UI, (vk, name).
pub fn bindable_keys() -> Vec<(u32, String)> {
    let mut v: Vec<(u32, String)> = vec![
        (0x20, "Space".into()),
        (0x09, "Tab".into()),
        (0xC0, "` (backtick)".into()),
        (0x0D, "Enter".into()),
        (0xBC, ", (comma)".into()),
        (0xBE, ". (period)".into()),
        (0xBF, "/ (slash)".into()),
        (0xBA, "; (semicolon)".into()),
        (0xDE, "' (quote)".into()),
        (0xDB, "[".into()),
        (0xDD, "]".into()),
        (0xDC, "\\ (backslash)".into()),
        (0xBD, "- (minus)".into()),
        (0xBB, "= (equals)".into()),
        (0x2D, "Insert".into()),
        (0x24, "Home".into()),
        (0x23, "End".into()),
        (0x21, "Page Up".into()),
        (0x22, "Page Down".into()),
        (0x13, "Pause".into()),
        (0x91, "Scroll Lock".into()),
    ];
    for c in b'A'..=b'Z' {
        v.push((c as u32, (c as char).to_string()));
    }
    for c in b'0'..=b'9' {
        v.push((c as u32, (c as char).to_string()));
    }
    for f in 1..=24u32 {
        v.push((0x6F + f, format!("F{f}")));
    }
    v
}

pub fn key_name(vk: u32) -> String {
    match vk {
        0x20 => "Space".into(),
        0x09 => "Tab".into(),
        0xC0 => "`".into(),
        0x0D => "Enter".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xBA => ";".into(),
        0xDE => "'".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        0xDC => "\\".into(),
        0xBD => "-".into(),
        0xBB => "=".into(),
        0x2D => "Insert".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PgUp".into(),
        0x22 => "PgDn".into(),
        0x13 => "Pause".into(),
        0x91 => "ScrollLock".into(),
        0x41..=0x5A | 0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => format!("VK 0x{vk:02X}"),
    }
}
