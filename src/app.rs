//! The resident switcher: tray icon, hotkey, Alt+Tab hook and the GDI-painted popup.
//!
//! Speed notes:
//! * The popup window, fonts and back-buffer are created once and reused.
//! * Showing = EnumWindows + a few cached lookups + one paint (typically a few ms).
//! * Icons come from a per-HWND cache; uncached icons are fetched with a 25ms-bounded
//!   SendMessageTimeout after the first paint, so a hung app never delays the popup.
//! * Browser tabs (opt-in) are enumerated on a background thread and merged in when ready.

use crate::config::{self, Config, SortMode};
use crate::matching::{self, Matcher, Ranked};
use crate::sys::*;
use crate::tabs::TabService;
use crate::winlist::{self, ProcCache, WinInfo};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const HOTKEY_ID: i32 = 1;
const TRAY_ID: u32 = 1;
const NIN_KEYSELECT: u32 = WM_USER + 1; // NIN_SELECT | NINF_KEY
const WM_MOUSELEAVE: u32 = 0x02A3;

// Tray menu command ids
const CMD_SHOW: usize = 1;
const CMD_SETTINGS: usize = 2;
const CMD_STARTUP: usize = 3;
const CMD_SHORTCUTS: usize = 4;
const CMD_EXIT: usize = 5;
// Row context-menu ids
const CMD_ROW_SWITCH: usize = 100;
const CMD_ROW_CLOSE: usize = 101;
const CMD_ROW_MIN: usize = 102;
const CMD_ROW_LOCATION: usize = 103;
const CMD_ROW_NEW: usize = 104;
const CMD_ROW_EXCLUDE: usize = 105;
const CMD_ROW_COPY: usize = 106;

static HOOK_TARGET: AtomicIsize = AtomicIsize::new(0);
static PERF_LOG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Timing/diagnostic log, enabled with `--perflog` (written to %LOCALAPPDATA%\Switcherust\perf.log).
fn plog(msg: &str) {
    if !PERF_LOG.load(Ordering::Relaxed) {
        return;
    }
    use std::io::Write;
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Switcherust");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("perf.log")) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let _ = writeln!(f, "{}.{:03} {}", now.as_secs(), now.subsec_millis(), msg);
    }
}

// Layout in logical (96 dpi) pixels.
const PAD: i32 = 8;
const SEARCH_H: i32 = 46;
const ROW_H: i32 = 36;
const FOOTER_H: i32 = 30;

#[derive(Clone)]
struct Item {
    hwnd: HWND,
    title: String,
    process: String,
    process_file: String,
    exe_path: String,
    tab: Option<u32>,
}

struct Fonts {
    dpi: u32,
    title: HFONT,
    title_bold: HFONT,
    small: HFONT,
    small_bold: HFONT,
    search: HFONT,
    glyph: HFONT,
    title_h: i32,
    small_h: i32,
    search_h: i32,
    glyph_h: i32,
}

#[derive(Clone, Copy)]
struct Colors {
    bg: u32,
    search_bg: u32,
    search_border: u32,
    text: u32,
    dim: u32,
    sel: u32,
    hover: u32,
    accent: u32,
    accent_text: u32,
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

fn make_colors(dark: bool) -> Colors {
    let (_, light, darkv) = accent_colors();
    if dark {
        Colors {
            bg: rgb(32, 32, 32),
            search_bg: rgb(45, 45, 45),
            search_border: rgb(60, 60, 60),
            text: rgb(255, 255, 255),
            dim: rgb(160, 160, 160),
            sel: rgb(58, 58, 58),
            hover: rgb(45, 45, 45),
            accent: rgb(light.0, light.1, light.2),
            accent_text: rgb(light.0, light.1, light.2),
        }
    } else {
        Colors {
            bg: rgb(249, 249, 249),
            search_bg: rgb(255, 255, 255),
            search_border: rgb(222, 222, 222),
            text: rgb(27, 27, 27),
            dim: rgb(96, 96, 96),
            sel: rgb(230, 230, 230),
            hover: rgb(240, 240, 240),
            accent: rgb(darkv.0, darkv.1, darkv.2),
            accent_text: rgb(darkv.0, darkv.1, darkv.2),
        }
    }
}

pub struct App {
    hwnd: HWND,
    cfg: Config,
    proc_cache: ProcCache,
    icon_cache: HashMap<isize, HICON>,
    exe_icon_cache: HashMap<String, HICON>,
    windows: Vec<WinInfo>,
    items: Vec<Item>,
    results: Vec<Ranked>,
    query: String,
    sel: usize,
    scroll: usize,
    hover: Option<usize>,
    visible: bool,
    alt_tab_session: bool,
    sort: SortMode,
    fonts: Option<Fonts>,
    colors: Colors,
    dark: bool,
    hotkey_ok: bool,
    hook: HHOOK,
    tray_added: bool,
    taskbar_created: u32,
    rows_visible: usize,
    width: i32,
    height: i32,
    buf_dc: HDC,
    buf_bmp: HBITMAP,
    buf_size: (i32, i32),
    gear_rect: RECT,
    tabs: TabService,
    tracking_mouse: bool,
    /// Native Win32 EDIT control for the search text (full Windows text editing).
    edit: HWND,
    edit_brush: HBRUSH,
    /// Set while we change the edit text ourselves, so EN_CHANGE doesn't re-enter.
    suppress_change: bool,
    /// Off-screen rendering for README screenshots (`--render-demo`): draws the query text itself.
    demo: bool,
    glyph_face: &'static str,
}

thread_local! {
    static APP: std::cell::Cell<*mut App> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}

#[allow(clippy::mut_from_ref)]
fn app() -> Option<&'static mut App> {
    let p = APP.with(|a| a.get());
    if p.is_null() { None } else { Some(unsafe { &mut *p }) }
}

pub fn run(autostart: bool, perflog: bool) {
    PERF_LOG.store(perflog, Ordering::Relaxed);
    // Single instance: a second launch opens Settings instead (very discoverable).
    let mutex_name = wide("Local\\Switcherust.Main");
    unsafe {
        CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            open_settings(None, false);
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    migrate_run_key();
    let (cfg, existed) = config::load();
    let first_run = !existed;
    if first_run {
        let _ = config::save(&cfg);
    }
    let dark = resolve_dark(cfg.theme);
    enable_dark_menus(match cfg.theme {
        config::ThemeChoice::System => 1,
        config::ThemeChoice::Dark => 2,
        config::ThemeChoice::Light => 3,
    });

    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class = wide(MAIN_CLASS);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_DROPSHADOW,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: unsafe { LoadIconW(hinst, 1 as _) },
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    unsafe { RegisterClassExW(&wc) };
    let title = wide("switcherust");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            100,
            100,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let pref: i32 = DWMWCP_ROUND;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const i32 as *const c_void, 4);
    }
    HOOK_TARGET.store(hwnd as isize, Ordering::SeqCst);

    let mut boxed = Box::new(App::new(hwnd, cfg, dark));
    APP.with(|a| a.set(&mut *boxed as *mut App));
    let a = app().unwrap();
    unsafe {
        let edit_class = wide("EDIT");
        a.edit = CreateWindowExW(
            0,
            edit_class.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
            0,
            0,
            10,
            10,
            hwnd,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        SetWindowSubclass(a.edit, Some(edit_subclass), 1, 0);
    }
    a.apply_dark_frame();
    a.add_tray();
    a.apply_config();
    run_tail(boxed, first_run, autostart);
}

fn run_tail(boxed: Box<App>, first_run: bool, autostart: bool) {
    let a = app().unwrap();
    // Warm caches so the very first popup is as fast as later ones.
    a.windows = winlist::enumerate(&mut a.proc_cache, a.hwnd, &a.cfg.excluded);

    if first_run {
        open_settings(Some("start"), true);
    } else if !a.hotkey_ok && a.cfg.hotkey_enabled {
        a.balloon(
            "Shortcut unavailable",
            &format!("{} is already used by another app. Click here to choose a different shortcut.", a.cfg.hotkey.label()),
        );
    } else if !autostart && a.cfg.startup_notification {
        a.balloon("switcherust is running", &format!("Press {} to switch windows. Click here for settings.", a.activation_label()));
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    unsafe {
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let a = app().unwrap();
    a.remove_tray();
    a.unhook();
    APP.with(|p| p.set(std::ptr::null_mut()));
    drop(boxed);
}

impl App {
    fn new(hwnd: HWND, cfg: Config, dark: bool) -> App {
    let glyph_face = if std::path::Path::new(r"C:\Windows\Fonts\SegoeIcons.ttf").exists() { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
    let sort = cfg.default_sort;
    App {
        hwnd,
        cfg,
        proc_cache: ProcCache::default(),
        icon_cache: HashMap::new(),
        exe_icon_cache: HashMap::new(),
        windows: vec![],
        items: vec![],
        results: vec![],
        query: String::new(),
        sel: 0,
        scroll: 0,
        hover: None,
        visible: false,
        alt_tab_session: false,
        sort,
        fonts: None,
        colors: make_colors(dark),
        dark,
        hotkey_ok: false,
        hook: std::ptr::null_mut(),
        tray_added: false,
        taskbar_created: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
        rows_visible: 0,
        width: 0,
        height: 0,
        buf_dc: std::ptr::null_mut(),
        buf_bmp: std::ptr::null_mut(),
        buf_size: (0, 0),
        gear_rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
        tabs: TabService::start(hwnd),
        tracking_mouse: false,
        edit: std::ptr::null_mut(),
        edit_brush: std::ptr::null_mut(),
        suppress_change: false,
        glyph_face,
        demo: false,
    }
    }
}

// ---------------------------------------------------------------------------
// Low-level keyboard hook (Alt+Tab replacement)
// ---------------------------------------------------------------------------

unsafe extern "system" fn ll_keyboard(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = unsafe { &*(lp as *const KBDLLHOOKSTRUCT) };
        let msg = wp as u32;
        let target = HOOK_TARGET.load(Ordering::Relaxed) as HWND;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if k.vkCode == VK_TAB as u32 && down && (k.flags & LLKHF_ALTDOWN) != 0 {
            let shift = unsafe { GetAsyncKeyState(VK_SHIFT as i32) } < 0;
            let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL as i32) } < 0;
            unsafe { PostMessageW(target, WM_APP_HOOK_TAB, (shift as usize) | ((ctrl as usize) << 1), 0) };
            return 1;
        }
        // Only a real Alt release ends an Alt+Tab session; injected ones (ours or other apps') don't.
        if up
            && (k.flags & LLKHF_INJECTED) == 0
            && (k.vkCode == VK_LMENU as u32 || k.vkCode == VK_RMENU as u32 || k.vkCode == VK_MENU as u32)
        {
            unsafe { PostMessageW(target, WM_APP_HOOK_ALT_UP, 0, 0) };
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
}

// ---------------------------------------------------------------------------

impl App {
    fn activation_label(&self) -> String {
        match (self.cfg.hotkey_enabled, self.cfg.alt_tab) {
            (true, true) => format!("{} or Alt+Tab", self.cfg.hotkey.label()),
            (true, false) => self.cfg.hotkey.label(),
            (false, true) => "Alt+Tab".into(),
            (false, false) => "the tray icon".into(),
        }
    }

    /// (Re)apply hotkey, hook and theme from `self.cfg`. Returns RELOAD_* bits.
    fn apply_config(&mut self) -> isize {
        let mut bits = RELOAD_OK;
        unsafe { UnregisterHotKey(self.hwnd, HOTKEY_ID) };
        self.hotkey_ok = false;
        if self.cfg.hotkey_enabled {
            let h = self.cfg.hotkey;
            let mut mods = MOD_NOREPEAT;
            if h.alt {
                mods |= MOD_ALT;
            }
            if h.ctrl {
                mods |= MOD_CONTROL;
            }
            if h.shift {
                mods |= MOD_SHIFT;
            }
            if h.win {
                mods |= MOD_WIN;
            }
            self.hotkey_ok = unsafe { RegisterHotKey(self.hwnd, HOTKEY_ID, mods, h.vk) } != 0;
            if self.hotkey_ok {
                bits |= RELOAD_HOTKEY_OK;
            }
        }
        self.unhook();
        if self.cfg.alt_tab {
            self.hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard), GetModuleHandleW(std::ptr::null()), 0) };
            if !self.hook.is_null() {
                bits |= RELOAD_HOOK_OK;
            }
        }
        self.reload_theme();
        self.update_tray_tip();
        self.tabs.set_enabled(self.cfg.search_tabs, self.cfg.tab_processes.clone());
        bits
    }

    fn unhook(&mut self) {
        if !self.hook.is_null() {
            unsafe { UnhookWindowsHookEx(self.hook) };
            self.hook = std::ptr::null_mut();
        }
    }

    fn reload_theme(&mut self) {
        self.dark = resolve_dark(self.cfg.theme);
        self.colors = make_colors(self.dark);
        enable_dark_menus(match self.cfg.theme {
            config::ThemeChoice::System => 1,
            config::ThemeChoice::Dark => 2,
            config::ThemeChoice::Light => 3,
        });
        self.apply_dark_frame();
        unsafe {
            if !self.edit_brush.is_null() {
                DeleteObject(self.edit_brush);
            }
            self.edit_brush = CreateSolidBrush(self.colors.search_bg);
            if !self.edit.is_null() {
                InvalidateRect(self.edit, std::ptr::null(), 1);
            }
        }
        if self.visible {
            self.invalidate();
        }
    }

    fn apply_dark_frame(&self) {
        let v: i32 = self.dark as i32;
        unsafe { DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &v as *const i32 as *const c_void, 4) };
    }

    // ---------------- Tray ----------------

    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = self.hwnd;
        d.uID = TRAY_ID;
        d
    }

    fn add_tray(&mut self) {
        let mut d = self.tray_data();
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_APP_TRAY;
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let cx = GetSystemMetrics(SM_CXSMICON);
            d.hIcon = LoadImageW(hinst, 1 as _, IMAGE_ICON, cx, cx, LR_DEFAULTCOLOR) as HICON;
        }
        copy_wide(&mut d.szTip, &self.tip_text());
        unsafe {
            self.tray_added = Shell_NotifyIconW(NIM_ADD, &d) != 0;
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    fn tip_text(&self) -> String {
        format!("switcherust, the Rust Switcher — {} to switch windows", self.activation_label())
    }

    fn update_tray_tip(&self) {
        if !self.tray_added {
            return;
        }
        let mut d = self.tray_data();
        d.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy_wide(&mut d.szTip, &self.tip_text());
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    fn remove_tray(&mut self) {
        let d = self.tray_data();
        unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
        self.tray_added = false;
    }

    fn balloon(&self, title: &str, text: &str) {
        let mut d = self.tray_data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    fn tray_menu(&mut self, x: i32, y: i32) {
        unsafe {
            let m = CreatePopupMenu();
            let show = wide(&format!("Show switcher\t{}", if self.cfg.hotkey_enabled { self.cfg.hotkey.label() } else { String::new() }));
            AppendMenuW(m, MF_STRING, CMD_SHOW, show.as_ptr());
            AppendMenuW(m, MF_STRING, CMD_SETTINGS, wide("&Settings…").as_ptr());
            AppendMenuW(m, MF_STRING, CMD_SHORTCUTS, wide("&Keyboard shortcuts…").as_ptr());
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            let flags = MF_STRING | if run_on_startup_enabled() { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(m, flags, CMD_STARTUP, wide("Run when Windows &starts").as_ptr());
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(m, MF_STRING, CMD_EXIT, wide("E&xit").as_ptr());
            SetMenuDefaultItem(m, CMD_SETTINGS as u32, 0);
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenuEx(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, self.hwnd, std::ptr::null()) as usize;
            DestroyMenu(m);
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            match cmd {
                CMD_SHOW => self.show(false),
                CMD_SETTINGS => open_settings(None, false),
                CMD_SHORTCUTS => open_settings(Some("shortcuts"), false),
                CMD_STARTUP => {
                    set_run_on_startup(!run_on_startup_enabled());
                }
                CMD_EXIT => {
                    DestroyWindow(self.hwnd);
                }
                _ => {}
            }
        }
    }

    // ---------------- Show / hide ----------------

    fn show(&mut self, alt_tab: bool) {
        let t0 = std::time::Instant::now();
        let fg = unsafe { GetForegroundWindow() };
        self.windows = winlist::enumerate(&mut self.proc_cache, self.hwnd, &self.cfg.excluded);
        // Like the original: the window you are in goes last, so Enter/Alt+Tab returns to the previous one.
        if let Some(pos) = self.windows.iter().position(|w| w.hwnd == fg) {
            if pos == 0 && self.windows.len() > 1 {
                let w = self.windows.remove(0);
                self.windows.push(w);
            }
        }
        let alive: Vec<isize> = self.windows.iter().map(|w| w.hwnd as isize).collect();
        self.icon_cache.retain(|h, _| alive.contains(h));
        self.set_edit_text("");
        self.query.clear();
        self.sel = 0;
        self.scroll = 0;
        self.hover = None;
        self.alt_tab_session = alt_tab;
        self.rebuild_items();

        if self.cfg.search_tabs {
            self.tabs.refresh(self.windows.iter().map(|w| (w.hwnd, w.process.clone(), w.title.clone())).collect());
        }

        unsafe {
            let mon = match self.cfg.monitor {
                // The primary monitor always contains the origin (0,0) of the virtual screen.
                config::MonitorChoice::Primary => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
                config::MonitorChoice::ActiveWindow if !fg.is_null() => MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY),
                config::MonitorChoice::ActiveWindow => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
                config::MonitorChoice::MouseCursor => {
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY)
                }
            };
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.ensure_fonts(dx);
            let wa = mi.rcWork;
            let s = |v: i32| v * dx as i32 / 96;
            let work_w = wa.right - wa.left;
            let work_h = wa.bottom - wa.top;
            let w = s(self.cfg.width as i32).min(work_w - s(32));
            let max_rows = self.cfg.max_rows.max(3) as usize;
            let rows = self.windows.len().clamp(1, max_rows);
            self.rows_visible = rows;
            let h = (s(PAD) * 2 + s(SEARCH_H) + s(PAD) + s(ROW_H) * rows as i32 + s(FOOTER_H)).min(work_h - s(32));
            self.width = w;
            self.height = h;
            let x = wa.left + (work_w - w) / 2;
            let y = wa.top + (work_h - h) / 3;
            // Search text box: between the magnifier glyph and the gear button.
            if let Some(f) = self.fonts.as_ref() {
                let sx = s(PAD);
                let sh = s(SEARCH_H);
                let tx = sx + s(40);
                let right = w - s(PAD) - s(48);
                let eh = f.search_h + s(2);
                MoveWindow(self.edit, tx, s(PAD) + (sh - eh) / 2, right - tx, eh, 0);
                let cue = wide(&format!("Search {} windows…", self.windows.len()));
                SendMessageW(self.edit, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM);
            }
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            self.visible = true;
            force_foreground(self.hwnd);
            SetFocus(self.edit);
            self.invalidate();
            UpdateWindow(self.hwnd);
            PostMessageW(self.hwnd, WM_APP_REFRESH_ICONS, 0, 0);
            plog(&format!(
                "show: {} windows, visible+painted in {:.2} ms, foreground={}",
                self.windows.len(),
                t0.elapsed().as_secs_f64() * 1000.0,
                GetForegroundWindow() == self.hwnd
            ));
        }
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.alt_tab_session = false;
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.set_edit_text("");
        self.query.clear();
    }

    fn set_edit_text(&mut self, s: &str) {
        self.suppress_change = true;
        let w = wide(s);
        unsafe { SetWindowTextW(self.edit, w.as_ptr()) };
        self.suppress_change = false;
    }

    /// EN_CHANGE from the search box.
    fn on_edit_changed(&mut self) {
        if self.suppress_change {
            return;
        }
        let q = winlist::window_title(self.edit);
        if q != self.query {
            self.set_query(q);
        }
    }

    /// Ctrl+Backspace: the classic EDIT control doesn't support it, so do it ourselves.
    fn delete_word_before_caret(&mut self) {
        unsafe {
            let (mut start, mut end) = (0u32, 0u32);
            SendMessageW(self.edit, EM_GETSEL, &mut start as *mut u32 as WPARAM, &mut end as *mut u32 as LPARAM);
            if start != end {
                SendMessageW(self.edit, EM_REPLACESEL, 1, wide("").as_ptr() as LPARAM);
                return;
            }
            let text: Vec<u16> = winlist::window_title(self.edit).encode_utf16().collect();
            let mut i = (end as usize).min(text.len());
            let is_word = |c: u16| char::from_u32(c as u32).map(|c| c.is_alphanumeric()).unwrap_or(true);
            while i > 0 && !is_word(text[i - 1]) {
                i -= 1;
            }
            while i > 0 && is_word(text[i - 1]) {
                i -= 1;
            }
            SendMessageW(self.edit, EM_SETSEL, i, end as LPARAM);
            SendMessageW(self.edit, EM_REPLACESEL, 1, wide("").as_ptr() as LPARAM);
        }
    }

    fn rebuild_items(&mut self) {
        let mut items: Vec<Item> = self
            .windows
            .iter()
            .map(|w| Item {
                hwnd: w.hwnd,
                title: w.title.clone(),
                process: display_process(&w.process),
                process_file: w.process.clone(),
                exe_path: w.exe_path.clone(),
                tab: None,
            })
            .collect();
        match self.sort {
            SortMode::Recent => {}
            SortMode::Title => items.sort_by_key(|i| i.title.to_lowercase()),
            SortMode::Process => items.sort_by(|a, b| a.process.to_lowercase().cmp(&b.process.to_lowercase()).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))),
        }
        // Tabs only take part while searching, so the plain list stays one row per window.
        if self.cfg.search_tabs && !self.query.trim().is_empty() {
            let tabs = self.tabs.snapshot();
            for t in &tabs {
                if let Some(w) = self.windows.iter().find(|w| w.hwnd == t.hwnd) {
                    // The window's own row already is its active tab: skip that tab.
                    // Prefer the browser's own "selected" flag; fall back to comparing titles
                    // only for windows where no tab reported it.
                    let window_reports_active = tabs.iter().any(|o| o.hwnd == t.hwnd && o.active);
                    if t.active || (!window_reports_active && same_tab_title(&w.title, &t.title)) {
                        continue;
                    }
                    items.push(Item {
                        hwnd: t.hwnd,
                        title: t.title.clone(),
                        process: format!("{} tab", display_process(&w.process)),
                        process_file: w.process.clone(),
                        exe_path: w.exe_path.clone(),
                        tab: Some(t.id),
                    });
                }
            }
        }
        self.items = items;
        self.refilter();
    }

    fn refilter(&mut self) {
        let m = &self.cfg.matching;
        let matcher = Matcher::new(&self.query, m);
        self.results = matching::rank_with(
            &matcher,
            self.items.iter().map(|i| (i.title.as_str(), i.process.as_str())),
            m.min_score(matcher.algorithm),
            m.keep_recency_order,
        );
        if self.sel >= self.results.len() {
            self.sel = self.results.len().saturating_sub(1);
        }
        self.ensure_visible();
        self.invalidate();
    }

    fn set_query(&mut self, q: String) {
        let had_tabs = !self.query.trim().is_empty();
        self.query = q;
        self.sel = 0;
        self.scroll = 0;
        let has_tabs = !self.query.trim().is_empty();
        if self.cfg.search_tabs && had_tabs != has_tabs {
            self.rebuild_items();
        } else {
            self.refilter();
        }
    }

    fn ensure_visible(&mut self) {
        let rv = self.rows_visible.max(1);
        if self.sel < self.scroll {
            self.scroll = self.sel;
        } else if self.sel >= self.scroll + rv {
            self.scroll = self.sel + 1 - rv;
        }
        let max_scroll = self.results.len().saturating_sub(rv);
        self.scroll = self.scroll.min(max_scroll);
    }

    fn move_sel(&mut self, delta: i32, wrap: bool) {
        let n = self.results.len() as i32;
        if n == 0 {
            return;
        }
        let mut s = self.sel as i32 + delta;
        if wrap {
            s = s.rem_euclid(n);
        } else {
            s = s.clamp(0, n - 1);
        }
        self.sel = s as usize;
        self.ensure_visible();
        self.invalidate();
    }

    fn activate_index(&mut self, idx: usize) {
        let Some(r) = self.results.get(idx) else { return };
        let it = self.items[r.index].clone();
        if !winlist::is_window(it.hwnd) {
            self.hide();
            return;
        }
        winlist::activate(it.hwnd);
        if let Some(id) = it.tab {
            self.tabs.select(id);
        }
        self.hide();
    }

    fn close_index(&mut self, idx: usize) {
        let Some(r) = self.results.get(idx).cloned() else { return };
        let it = &self.items[r.index];
        if it.tab.is_some() {
            return;
        }
        let h = it.hwnd;
        winlist::close(h);
        self.windows.retain(|w| w.hwnd != h);
        self.items.retain(|i| i.hwnd != h);
        self.refilter();
        if self.items.is_empty() {
            self.hide();
        }
    }

    fn cycle_sort(&mut self) {
        self.sort = match self.sort {
            SortMode::Recent => SortMode::Process,
            SortMode::Process => SortMode::Title,
            SortMode::Title => SortMode::Recent,
        };
        self.sel = 0;
        self.rebuild_items();
    }

    fn invalidate(&self) {
        if self.hwnd.is_null() {
            return; // (NULL would invalidate every window on the desktop)
        }
        unsafe { InvalidateRect(self.hwnd, std::ptr::null(), 0) };
    }

    // ---------------- Input ----------------

    fn on_key(&mut self, vk: u32) -> bool {
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
        let alt = unsafe { GetKeyState(VK_MENU as i32) } < 0;
        let page = self.rows_visible.max(1) as i32;
        match vk as u16 {
            VK_ESCAPE => self.hide(),
            VK_RETURN => self.activate_index(self.sel),
            VK_UP => self.move_sel(-1, true),
            VK_DOWN => self.move_sel(1, true),
            VK_TAB => self.move_sel(if shift { -1 } else { 1 }, true),
            VK_PRIOR => self.move_sel(-page, false),
            VK_NEXT => self.move_sel(page, false),
            // Plain Home/End move the text caret; with Ctrl they jump in the list.
            VK_HOME if ctrl => self.move_sel(-(self.results.len() as i32), false),
            VK_END if ctrl => self.move_sel(self.results.len() as i32, false),
            VK_F1 => {
                self.hide();
                open_settings(Some("shortcuts"), false);
            }
            VK_F4 if alt => self.hide(),
            VK_BACK if ctrl => self.delete_word_before_caret(),
            VK_OEM_COMMA if ctrl => {
                self.hide();
                open_settings(None, false);
            }
            k if (ctrl && k == b'W' as u16) || (alt && k == b'X' as u16) => self.close_index(self.sel),
            k if ctrl && k == b'U' as u16 => {
                self.set_edit_text("");
                self.set_query(String::new());
            }
            k if ctrl && (k == b'N' as u16 || k == b'J' as u16) => self.move_sel(1, true),
            k if ctrl && (k == b'P' as u16 || k == b'K' as u16) => self.move_sel(-1, true),
            k if alt && k == b'J' as u16 => self.move_sel(1, true),
            k if alt && k == b'K' as u16 => self.move_sel(-1, true),
            k if alt && k == b'S' as u16 => self.cycle_sort(),
            k if alt && k == b'O' as u16 => {
                self.hide();
                open_settings(None, false);
            }
            k if alt && (b'0' as u16..=b'9' as u16).contains(&k) => {
                let n = if k == b'0' as u16 { 9 } else { (k - b'1' as u16) as usize };
                self.activate_index(n);
            }
            _ => return false,
        }
        true
    }


    fn row_at(&self, y: i32) -> Option<usize> {
        let f = self.fonts.as_ref()?;
        let s = |v: i32| v * f.dpi as i32 / 96;
        let top = s(PAD) + s(SEARCH_H) + s(PAD);
        if y < top {
            return None;
        }
        let r = ((y - top) / s(ROW_H)) as usize;
        if r >= self.rows_visible {
            return None;
        }
        let idx = self.scroll + r;
        (idx < self.results.len()).then_some(idx)
    }

    fn row_menu(&mut self, idx: usize, x: i32, y: i32) {
        let Some(r) = self.results.get(idx) else { return };
        let it = self.items[r.index].clone();
        unsafe {
            let m = CreatePopupMenu();
            AppendMenuW(m, MF_STRING, CMD_ROW_SWITCH, wide("&Switch to\tEnter").as_ptr());
            if it.tab.is_none() {
                AppendMenuW(m, MF_STRING, CMD_ROW_CLOSE, wide("&Close window\tCtrl+W").as_ptr());
                AppendMenuW(m, MF_STRING, CMD_ROW_MIN, wide("&Minimize").as_ptr());
            }
            AppendMenuW(m, MF_STRING, CMD_ROW_COPY, wide("Copy &title").as_ptr());
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(m, MF_STRING, CMD_ROW_LOCATION, wide("Open file &location").as_ptr());
            AppendMenuW(m, MF_STRING, CMD_ROW_NEW, wide("Start &new instance").as_ptr());
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            let ex = wide(&format!("&Hide {} windows from this list", it.process_file));
            AppendMenuW(m, MF_STRING, CMD_ROW_EXCLUDE, ex.as_ptr());
            SetMenuDefaultItem(m, CMD_ROW_SWITCH as u32, 0);
            let mut pt = POINT { x, y };
            ClientToScreen(self.hwnd, &mut pt);
            let cmd = TrackPopupMenuEx(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, self.hwnd, std::ptr::null()) as usize;
            DestroyMenu(m);
            match cmd {
                CMD_ROW_SWITCH => self.activate_index(idx),
                CMD_ROW_CLOSE => self.close_index(idx),
                CMD_ROW_MIN => {
                    ShowWindowAsync(it.hwnd, SW_MINIMIZE);
                }
                CMD_ROW_COPY => set_clipboard_text(self.hwnd, &it.title),
                CMD_ROW_LOCATION => {
                    self.hide();
                    open_in_explorer(std::path::Path::new(&it.exe_path), true);
                }
                CMD_ROW_NEW => {
                    self.hide();
                    let _ = std::process::Command::new(&it.exe_path).spawn();
                }
                CMD_ROW_EXCLUDE => {
                    if !self.cfg.excluded.iter().any(|e| e.eq_ignore_ascii_case(&it.process_file)) {
                        self.cfg.excluded.push(it.process_file.clone());
                        let _ = config::save(&self.cfg);
                    }
                    let pf = it.process_file.clone();
                    self.windows.retain(|w| w.process != pf);
                    self.rebuild_items();
                }
                _ => {}
            }
        }
    }

    // ---------------- Icons ----------------

    fn icon_for(&mut self, it: &Item, big: bool) -> HICON {
        let key = it.hwnd as isize;
        if let Some(&i) = self.icon_cache.get(&key) {
            return i;
        }
        let mut i = winlist::class_icon(it.hwnd, big);
        if i.is_null() {
            i = self.exe_icon(&it.exe_path, big);
        }
        if !i.is_null() {
            self.icon_cache.insert(key, i);
        }
        i
    }

    fn exe_icon(&mut self, path: &str, big: bool) -> HICON {
        if let Some(&i) = self.exe_icon_cache.get(path) {
            return i;
        }
        let i = winlist::exe_icon(path, big);
        self.exe_icon_cache.insert(path.to_string(), i);
        i
    }

    /// After first paint: ask windows for their real (per-window) icons.
    fn refresh_icons(&mut self) {
        if !self.visible {
            return;
        }
        let big = self.fonts.as_ref().map(|f| f.dpi > 120).unwrap_or(false);
        let mut changed = false;
        let hwnds: Vec<HWND> = self.windows.iter().map(|w| w.hwnd).collect();
        for h in hwnds {
            let i = winlist::message_icon(h, big);
            if !i.is_null() && self.icon_cache.get(&(h as isize)) != Some(&i) {
                self.icon_cache.insert(h as isize, i);
                changed = true;
            }
        }
        if changed {
            self.invalidate();
        }
    }

    // ---------------- Painting ----------------

    fn ensure_fonts(&mut self, dpi: u32) {
        if self.fonts.as_ref().map(|f| f.dpi) == Some(dpi) {
            return;
        }
        if let Some(f) = self.fonts.take() {
            unsafe {
                for h in [f.title, f.title_bold, f.small, f.small_bold, f.search, f.glyph] {
                    DeleteObject(h);
                }
            }
        }
        let px = |v: i32| -(v * dpi as i32 / 96);
        let mk = |size: i32, weight: i32, face: &str| -> HFONT {
            let face = wide(face);
            unsafe {
                CreateFontW(px(size), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32, (DEFAULT_PITCH | FF_DONTCARE) as u32, face.as_ptr())
            }
        };
        let title = mk(14, 400, "Segoe UI");
        let title_bold = mk(14, 700, "Segoe UI");
        let small = mk(12, 400, "Segoe UI");
        let small_bold = mk(12, 700, "Segoe UI");
        let search = mk(18, 400, "Segoe UI");
        let glyph = mk(16, 400, self.glyph_face);
        let h = |f: HFONT| -> i32 {
            unsafe {
                let dc = GetDC(std::ptr::null_mut());
                let old = SelectObject(dc, f);
                let mut tm: TEXTMETRICW = std::mem::zeroed();
                GetTextMetricsW(dc, &mut tm);
                SelectObject(dc, old);
                ReleaseDC(std::ptr::null_mut(), dc);
                tm.tmHeight
            }
        };
        if !self.edit.is_null() {
            unsafe { SendMessageW(self.edit, WM_SETFONT, search as WPARAM, 1) };
        }
        self.fonts = Some(Fonts {
            dpi,
            title_h: h(title),
            small_h: h(small),
            search_h: h(search),
            glyph_h: h(glyph),
            title,
            title_bold,
            small,
            small_bold,
            search,
            glyph,
        });
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(self.hwnd, &mut rc);
            let (w, h) = (rc.right, rc.bottom);
            if self.buf_dc.is_null() {
                self.buf_dc = CreateCompatibleDC(hdc);
            }
            if self.buf_size != (w, h) {
                if !self.buf_bmp.is_null() {
                    DeleteObject(self.buf_bmp);
                }
                self.buf_bmp = CreateCompatibleBitmap(hdc, w.max(1), h.max(1));
                SelectObject(self.buf_dc, self.buf_bmp);
                self.buf_size = (w, h);
            }
            let dc = self.buf_dc;
            self.draw(dc, w, h);
            BitBlt(hdc, 0, 0, w, h, dc, 0, 0, SRCCOPY);
            EndPaint(self.hwnd, &ps);
        }
    }

    fn draw(&mut self, dc: HDC, w: i32, h: i32) {
        let dpi = self.fonts.as_ref().map(|f| f.dpi).unwrap_or(96);
        self.ensure_fonts(dpi);
        let c = self.colors;
        let s = |v: i32| v * dpi as i32 / 96;
        unsafe {
            fill(dc, 0, 0, w, h, c.bg);
            SetBkMode(dc, TRANSPARENT as i32);

            // --- search box ---
            let sx = s(PAD);
            let sy = s(PAD);
            let sw = w - s(PAD) * 2;
            let sh = s(SEARCH_H);
            fill(dc, sx, sy, sw, sh, c.search_border);
            fill(dc, sx + 1, sy + 1, sw - 2, sh - 2, c.search_bg);
            // accent underline like a focused Windows text box
            fill(dc, sx + 1, sy + sh - s(2), sw - 2, s(2), c.accent);
            let f = self.fonts.as_ref().unwrap();
            let (glyph, glyph_h, title_h, small_h) = (f.glyph, f.glyph_h, f.title_h, f.small_h);
            let (ftitle, ftitle_b, fsmall, fsmall_b) = (f.title, f.title_bold, f.small, f.small_bold);
            SelectObject(dc, glyph);
            SetTextColor(dc, c.dim);
            text_out(dc, sx + s(12), sy + (sh - glyph_h) / 2, "\u{E721}");
            // gear (settings) button
            let gx = sx + sw - s(40);
            self.gear_rect = RECT { left: gx, top: sy, right: sx + sw, bottom: sy + sh };
            text_out(dc, gx + s(12), sy + (sh - glyph_h) / 2, "\u{E713}");
            // The search text itself is the native EDIT child window (painted by Windows).
            if self.demo {
                let f = self.fonts.as_ref().unwrap();
                SelectObject(dc, f.search);
                let tx = sx + s(40);
                let ty = sy + (sh - f.search_h) / 2;
                if self.query.is_empty() {
                    SetTextColor(dc, c.dim);
                    text_out(dc, tx, ty, &format!("Search {} windows…", self.windows.len()));
                } else {
                    SetTextColor(dc, c.text);
                    text_out(dc, tx, ty, &self.query);
                    let qw = text_width(dc, &self.query);
                    fill(dc, tx + qw + s(1), ty + s(3), s(1).max(1), f.search_h - s(6), c.text);
                }
            }

            // --- rows ---
            let top = s(PAD) + sh + s(PAD);
            let row_h = s(ROW_H);
            let show_num = self.cfg.show_numbers;
            let num_w = if show_num { s(18) } else { 0 };
            let icon_sz = s(20);
            let big_icons = dpi > 120;
            if self.results.is_empty() {
                SelectObject(dc, ftitle);
                SetTextColor(dc, c.dim);
                let msg = if self.items.is_empty() { "No windows".to_string() } else { format!("No windows match \u{201C}{}\u{201D}", self.query) };
                text_out(dc, s(PAD) + s(16), top + (row_h - title_h) / 2, &msg);
                SelectObject(dc, fsmall);
                text_out(
                    dc,
                    s(PAD) + s(16),
                    top + row_h + (row_h - small_h) / 2,
                    "Tip: try a different matching algorithm in Settings (Ctrl+,)",
                );
            }
            let end = (self.scroll + self.rows_visible).min(self.results.len());
            for (vis_i, idx) in (self.scroll..end).enumerate() {
                let y = top + vis_i as i32 * row_h;
                let x0 = s(PAD);
                let rw = w - s(PAD) * 2;
                let selected = idx == self.sel;
                if selected {
                    fill(dc, x0, y + s(2), rw, row_h - s(4), c.sel);
                    fill(dc, x0, y + s(9), s(3), row_h - s(18), c.accent);
                } else if self.hover == Some(idx) {
                    fill(dc, x0, y + s(2), rw, row_h - s(4), c.hover);
                }
                let r = self.results[idx].clone();
                let it = self.items[r.index].clone();
                let mut x = x0 + s(10);
                if show_num {
                    if idx < 10 {
                        SelectObject(dc, fsmall);
                        SetTextColor(dc, c.dim);
                        let n = if idx == 9 { "0".to_string() } else { (idx + 1).to_string() };
                        text_out(dc, x, y + (row_h - small_h) / 2, &n);
                    }
                    x += num_w;
                }
                if self.cfg.show_icons {
                    let icon = self.icon_for(&it, big_icons);
                    if !icon.is_null() {
                        DrawIconEx(dc, x, y + (row_h - icon_sz) / 2, icon, icon_sz, icon_sz, 0, std::ptr::null_mut(), DI_NORMAL);
                    }
                    x += icon_sz + s(10);
                }
                let right = x0 + rw - s(12);
                let proc_w = if self.cfg.show_process { (rw as f32 * 0.26) as i32 } else { 0 };
                let title_right = right - proc_w - if proc_w > 0 { s(12) } else { 0 };
                let tchars: Vec<char> = it.title.chars().collect();
                draw_runs(dc, x, y + (row_h - title_h) / 2, title_right - x, &tchars, &r.title_pos, ftitle, ftitle_b, c.text, c.accent_text);
                if proc_w > 0 {
                    let pchars: Vec<char> = it.process.chars().collect();
                    // right-align the process name (measured bold so highlighted letters still fit)
                    SelectObject(dc, if r.process_pos.is_empty() { fsmall } else { fsmall_b });
                    let pw = (text_width(dc, &it.process) + s(1)).min(proc_w);
                    draw_runs(dc, right - pw, y + (row_h - small_h) / 2, pw, &pchars, &r.process_pos, fsmall, fsmall_b, c.dim, c.accent_text);
                }
            }

            // --- scrollbar hint ---
            if self.results.len() > self.rows_visible && self.rows_visible > 0 {
                let track_h = row_h * self.rows_visible as i32;
                let th = (track_h * self.rows_visible as i32 / self.results.len() as i32).max(s(16));
                let ty = top + (track_h - th) * self.scroll as i32 / (self.results.len() - self.rows_visible).max(1) as i32;
                fill(dc, w - s(PAD) / 2 - s(2), ty, s(3), th, c.search_border);
            }

            // --- footer ---
            let fy = h - s(FOOTER_H);
            fill(dc, s(PAD), fy, w - s(PAD) * 2, 1, c.search_border);
            SelectObject(dc, fsmall);
            SetTextColor(dc, c.dim);
            let count = if self.query.is_empty() {
                format!("{} windows", self.windows.len())
            } else {
                format!("{} of {}", self.results.len(), self.items.len())
            };
            let sort = match self.sort {
                SortMode::Recent => "recent",
                SortMode::Title => "title",
                SortMode::Process => "app",
            };
            let mut left = format!("{count}  ·  {}", self.cfg.matching.algorithm.name());
            if self.cfg.search_tabs && self.tabs.busy() {
                left.push_str("  ·  scanning tabs…");
            }
            let fty = fy + (s(FOOTER_H) - small_h) / 2;
            text_out(dc, s(PAD) + s(6), fty, &left);
            let lw = text_width(dc, &left);
            let hints = format!("Enter switch · Ctrl+W close · Alt+S sort: {sort} · Ctrl+, settings · F1 help");
            let mut rr = RECT { left: s(PAD) + s(6) + lw + s(16), top: fy, right: w - s(PAD) - s(6), bottom: h };
            let hw = wide(&hints);
            DrawTextW(dc, hw.as_ptr(), (hw.len() - 1) as i32, &mut rr, DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
    }
}

/// `switcherust.exe --render-demo <dir>`: draws the switcher off-screen with made-up windows
/// (never the user's real titles) and writes BMP screenshots for the README.
pub fn render_demo(out_dir: &str) {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let code = format!(r"{local}\Programs\Microsoft VS Code\Code.exe");
    let fake: Vec<(&str, &str, String)> = vec![
        ("README.md - switcherust - Visual Studio Code", "Code.exe", code.clone()),
        ("Inbox - Alex Example - Outlook - Microsoft Edge", "msedge.exe", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe".into()),
        ("Quarterly plan.docx - Word", "WINWORD.EXE", r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE".into()),
        ("Budget 2027.xlsx - Excel", "EXCEL.EXE", r"C:\Program Files\Microsoft Office\root\Office16\EXCEL.EXE".into()),
        ("Downloads - File Explorer", "explorer.exe", r"C:\Windows\explorer.exe".into()),
        ("notes.txt - Notepad", "notepad.exe", r"C:\Windows\System32\notepad.exe".into()),
        ("Windows PowerShell", "powershell.exe", r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into()),
        ("Task Manager", "Taskmgr.exe", r"C:\Windows\System32\Taskmgr.exe".into()),
        ("Registry Editor", "regedit.exe", r"C:\Windows\regedit.exe".into()),
        ("Settings", "SystemSettings.exe", r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe".into()),
    ];
    let fake_tabs = [
        "Pull requests · example/switcherust - GitHub",
        "Rust std::collections - Rust documentation",
        "Weather forecast - 10 day",
        "Outlook Calendar - Week view",
    ];
    // (file name, dark theme, query, include browser tabs)
    let scenarios = [
        ("switcher-dark", true, "", false),
        ("search-fuzzy-dark", true, "vsc", false),
        ("search-words-tabs-light", false, "ed outl", true),
        ("switcher-light", false, "", false),
    ];
    let _ = std::fs::create_dir_all(out_dir);
    for (name, dark, query, with_tabs) in scenarios {
        let mut cfg = Config::default();
        cfg.theme = if dark { config::ThemeChoice::Dark } else { config::ThemeChoice::Light };
        cfg.search_tabs = with_tabs;
        let mut a = App::new(std::ptr::null_mut(), cfg, dark);
        a.demo = true;
        a.windows = fake
            .iter()
            .enumerate()
            .map(|(i, (t, p, path))| WinInfo { hwnd: (i + 1) as HWND, title: t.to_string(), pid: 0, process: p.to_string(), exe_path: path.clone() })
            .collect();
        let mut items: Vec<Item> = a
            .windows
            .iter()
            .map(|w| Item { hwnd: w.hwnd, title: w.title.clone(), process: display_process(&w.process), process_file: w.process.clone(), exe_path: w.exe_path.clone(), tab: None })
            .collect();
        if with_tabs {
            let edge = &a.windows[1];
            for (i, t) in fake_tabs.iter().enumerate() {
                items.push(Item { hwnd: edge.hwnd, title: t.to_string(), process: "msedge tab".into(), process_file: edge.process.clone(), exe_path: edge.exe_path.clone(), tab: Some(i as u32 + 1) });
            }
        }
        a.items = items;
        a.query = query.to_string();
        let dpi = 144u32;
        a.ensure_fonts(dpi);
        let s = |v: i32| v * dpi as i32 / 96;
        a.rows_visible = a.windows.len().clamp(1, a.cfg.max_rows as usize);
        a.refilter();
        let w = s(a.cfg.width as i32);
        let h = s(PAD) * 2 + s(SEARCH_H) + s(PAD) + s(ROW_H) * a.rows_visible as i32 + s(FOOTER_H);
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(dc, bmp);
            a.draw(dc, w, h);
            GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            let mut file = Vec::with_capacity(54 + px.len());
            file.extend_from_slice(b"BM");
            file.extend_from_slice(&(54 + px.len() as u32).to_le_bytes());
            file.extend_from_slice(&0u32.to_le_bytes());
            file.extend_from_slice(&54u32.to_le_bytes());
            file.extend_from_slice(&40u32.to_le_bytes());
            file.extend_from_slice(&w.to_le_bytes());
            file.extend_from_slice(&(-h).to_le_bytes());
            file.extend_from_slice(&1u16.to_le_bytes());
            file.extend_from_slice(&32u16.to_le_bytes());
            file.extend_from_slice(&[0u8; 24]);
            // GDI leaves alpha at 0; make the image opaque.
            file.extend(px.chunks(4).flat_map(|p| [p[0], p[1], p[2], 255]));
            let _ = std::fs::write(std::path::Path::new(out_dir).join(format!("{name}.bmp")), file);
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
    }
}

/// Loose "is this tab the window's title?" check, tolerant of the browser-name suffix on the
/// window title ("Inbox - Outlook - Brave") and of extras on the tab name ("… - Audio playing").
fn same_tab_title(window_title: &str, tab: &str) -> bool {
    let w = window_title.trim().to_lowercase();
    let t = tab.trim().to_lowercase();
    if t.is_empty() {
        return false;
    }
    if w.starts_with(&t) {
        return true;
    }
    // Drop the final " - <Browser>" segment of the window title, then compare either way round.
    let core = w.rsplit_once(" - ").map(|(a, _)| a.trim()).unwrap_or(&w);
    core.chars().count() >= 3 && (t == core || t.starts_with(core) || core.starts_with(&t))
}

fn display_process(p: &str) -> String {
    p.strip_suffix(".exe").or_else(|| p.strip_suffix(".EXE")).unwrap_or(p).to_string()
}

#[cfg(test)]
mod tests {
    use super::same_tab_title;

    #[test]
    fn active_tab_title_matching() {
        assert!(same_tab_title("Inbox - Jane - Outlook - Brave", "Inbox - Jane - Outlook"));
        assert!(same_tab_title("Inbox - Jane - Outlook - Brave", "Inbox - Jane - Outlook - Audio playing"));
        assert!(same_tab_title("YouTube - Google Chrome", "YouTube"));
        assert!(!same_tab_title("Inbox - Jane - Outlook - Brave", "GitHub"));
        assert!(!same_tab_title("Inbox - Brave", ""));
    }
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

unsafe fn fill(dc: HDC, x: i32, y: i32, w: i32, h: i32, color: u32) {
    let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
    unsafe {
        SetDCBrushColor(dc, color);
        FillRect(dc, &r, GetStockObject(DC_BRUSH) as HBRUSH);
    }
}

unsafe fn text_out(dc: HDC, x: i32, y: i32, s: &str) {
    let w: Vec<u16> = s.encode_utf16().collect();
    unsafe { TextOutW(dc, x, y, w.as_ptr(), w.len() as i32) };
}

unsafe fn text_width(dc: HDC, s: &str) -> i32 {
    let w: Vec<u16> = s.encode_utf16().collect();
    let mut sz = SIZE { cx: 0, cy: 0 };
    unsafe { GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32, &mut sz) };
    sz.cx
}

/// Draw `chars`, emphasising `positions`, truncated with an ellipsis to `max_w`.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_runs(dc: HDC, x: i32, y: i32, max_w: i32, chars: &[char], positions: &[usize], font: HFONT, bold: HFONT, color: u32, hl: u32) {
    if max_w <= 0 || chars.is_empty() {
        return;
    }
    // Build runs of (start, end, highlighted).
    let mut runs: Vec<(usize, usize, bool)> = vec![];
    let mut pi = 0;
    let mut i = 0;
    while i < chars.len() {
        while pi < positions.len() && positions[pi] < i {
            pi += 1;
        }
        let hlr = pi < positions.len() && positions[pi] == i;
        let mut j = i + 1;
        let mut pj = if hlr { pi + 1 } else { pi };
        while j < chars.len() {
            while pj < positions.len() && positions[pj] < j {
                pj += 1;
            }
            let h2 = pj < positions.len() && positions[pj] == j;
            if h2 != hlr {
                break;
            }
            j += 1;
        }
        runs.push((i, j, hlr));
        i = j;
    }
    unsafe {
        let ell: Vec<u16> = "…".encode_utf16().collect();
        SelectObject(dc, font);
        let mut esz = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(dc, ell.as_ptr(), 1, &mut esz);
        // Measure total.
        let widths: Vec<(Vec<u16>, i32)> = runs
            .iter()
            .map(|&(a, b, h)| {
                let w: Vec<u16> = chars[a..b].iter().collect::<String>().encode_utf16().collect();
                SelectObject(dc, if h { bold } else { font });
                let mut sz = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32, &mut sz);
                (w, sz.cx)
            })
            .collect();
        let total: i32 = widths.iter().map(|w| w.1).sum();
        let truncate = total > max_w;
        let limit = if truncate { max_w - esz.cx } else { max_w };
        let mut cx = x;
        for (k, (w, width)) in widths.iter().enumerate() {
            let h = runs[k].2;
            SelectObject(dc, if h { bold } else { font });
            SetTextColor(dc, if h { hl } else { color });
            if cx - x + width <= limit {
                TextOutW(dc, cx, y, w.as_ptr(), w.len() as i32);
                cx += width;
                continue;
            }
            let mut fit = 0i32;
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentExPointW(dc, w.as_ptr(), w.len() as i32, (limit - (cx - x)).max(0), &mut fit, std::ptr::null_mut(), &mut sz);
            // avoid splitting a surrogate pair
            let mut fit = fit as usize;
            if fit > 0 && fit < w.len() && (0xDC00..=0xDFFF).contains(&w[fit]) {
                fit -= 1;
            }
            if fit > 0 {
                TextOutW(dc, cx, y, w.as_ptr(), fit as i32);
                let mut s2 = SIZE { cx: 0, cy: 0 };
                GetTextExtentPoint32W(dc, w.as_ptr(), fit as i32, &mut s2);
                cx += s2.cx;
            }
            break;
        }
        if truncate {
            SelectObject(dc, font);
            SetTextColor(dc, color);
            TextOutW(dc, cx, y, ell.as_ptr(), 1);
        }
    }
}

fn force_foreground(h: HWND) {
    unsafe {
        if SetForegroundWindow(h) != 0 && GetForegroundWindow() == h {
            return;
        }
        // Windows refuses SetForegroundWindow unless this process sent the last input. A
        // keyboard hook doesn't count, so Alt+Tab often lands here. A zero-length mouse event
        // satisfies the rule without touching keyboard state. (This used to inject an Alt tap,
        // whose key-up looked like "Alt released" and ended the Alt+Tab session instantly.)
        let mut input: INPUT = std::mem::zeroed();
        input.r#type = INPUT_MOUSE;
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
        if SetForegroundWindow(h) != 0 && GetForegroundWindow() == h {
            plog("force_foreground: ok after dummy input");
            SetFocus(h);
            return;
        }
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let me = GetCurrentThreadId();
        if fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, 1) != 0 {
            SetForegroundWindow(h);
            BringWindowToTop(h);
            AttachThreadInput(me, fg_thread, 0);
        }
        plog(&format!("force_foreground: fallback, foreground={}", GetForegroundWindow() == h));
        SetFocus(h);
    }
}

fn set_clipboard_text(owner: HWND, s: &str) {
    unsafe {
        if OpenClipboard(owner) == 0 {
            return;
        }
        EmptyClipboard();
        let w = wide(s);
        let bytes = w.len() * 2;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if !hmem.is_null() {
            let p = GlobalLock(hmem) as *mut u16;
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            GlobalUnlock(hmem);
            SetClipboardData(13, hmem as HANDLE);
        }
        CloseClipboard();
    }
}

const EM_GETSEL: u32 = 0x00B0;
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_SETCUEBANNER: u32 = 0x1501;
const EN_CHANGE: u32 = 0x0300;

/// Search box subclass: the EDIT control handles all text editing natively
/// (caret, Shift/Ctrl+arrow selection, Ctrl+A, mouse selection, undo, clipboard,
/// context menu, IME). We only steal the keys that drive the list or the app.
unsafe extern "system" fn edit_subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(a) = app() {
                if a.on_key(wp as u32) {
                    return 0;
                }
            }
            if msg == WM_SYSKEYDOWN {
                return 0; // no beeps / system menu for unhandled Alt combos
            }
        }
        // Keys we act on also generate WM_CHARs the EDIT would "ding" at or insert
        // (Enter, Esc, Tab, Ctrl+Backspace's 0x7F, Ctrl+letter control codes).
        WM_CHAR => {
            let c = wp as u32;
            if c == 0x0D || c == 0x1B || c == 0x09 || c == 0x7F || (c < 0x20 && c != 0x01 && c != 0x03 && c != 0x16 && c != 0x18 && c != 0x1A && c != 0x08) {
                return 0;
            }
        }
        WM_SYSCHAR => return 0,
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

fn loword(v: usize) -> u32 {
    (v & 0xFFFF) as u32
}
fn get_x(lp: LPARAM) -> i32 {
    (lp & 0xFFFF) as i16 as i32
}
fn get_y(lp: LPARAM) -> i32 {
    ((lp >> 16) & 0xFFFF) as i16 as i32
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = app() else { return unsafe { DefWindowProcW(hwnd, msg, wp, lp) } };
    match msg {
        WM_HOTKEY => {
            plog("WM_HOTKEY");
            if a.visible {
                a.move_sel(1, true);
            } else {
                a.show(false);
            }
            0
        }
        WM_APP_HOOK_TAB => {
            let shift = wp & 1 != 0;
            let ctrl = wp & 2 != 0;
            if a.visible {
                a.move_sel(if shift { -1 } else { 1 }, true);
            } else {
                a.show(!ctrl);
                if shift {
                    a.move_sel(-1, true);
                }
            }
            0
        }
        WM_APP_HOOK_ALT_UP => {
            if a.visible && a.alt_tab_session {
                a.activate_index(a.sel);
            }
            0
        }
        WM_APP_REFRESH_ICONS => {
            a.refresh_icons();
            0
        }
        WM_APP_TABS_READY => {
            if a.visible {
                if !a.query.trim().is_empty() {
                    let sel_hwnd = a.results.get(a.sel).map(|r| a.items[r.index].hwnd);
                    a.rebuild_items();
                    if let Some(h) = sel_hwnd {
                        if let Some(p) = a.results.iter().position(|r| a.items[r.index].hwnd == h) {
                            a.sel = p;
                        }
                    }
                } else {
                    a.invalidate();
                }
            }
            0
        }
        WM_APP_SHOW => {
            a.show(false);
            0
        }
        WM_APP_RELOAD => {
            let (cfg, _) = config::load();
            a.cfg = cfg;
            a.icon_cache.clear();
            a.apply_config()
        }
        WM_APP_TRAY => {
            let ev = loword(lp as usize);
            let x = get_x(wp as isize);
            let y = get_y(wp as isize);
            match ev {
                NIN_SELECT | NIN_KEYSELECT => a.show(false),
                WM_CONTEXTMENU => a.tray_menu(x, y),
                NIN_BALLOONUSERCLICK => open_settings(None, false),
                _ => {}
            }
            0
        }
        WM_ACTIVATE => {
            plog(&format!("WM_ACTIVATE {} visible={}", loword(wp), a.visible));
            if loword(wp) == WA_INACTIVE as u32 {
                a.hide();
            }
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if a.on_key(wp as u32) {
                return 0;
            }
            if msg == WM_SYSKEYDOWN {
                return 0; // swallow Alt combos (no system menu / beeps)
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_SYSKEYUP => 0,
        WM_CHAR => {
            // Focus somehow on the popup itself: hand typing to the search box.
            unsafe {
                SetFocus(a.edit);
                SendMessageW(a.edit, WM_CHAR, wp, lp);
            }
            0
        }
        WM_CTLCOLOREDIT if lp as HWND == a.edit => {
            let hdc = wp as HDC;
            unsafe {
                SetTextColor(hdc, a.colors.text);
                SetBkColor(hdc, a.colors.search_bg);
            }
            a.edit_brush as LRESULT
        }
        WM_COMMAND if lp as HWND == a.edit => {
            if ((wp >> 16) & 0xFFFF) as u32 == EN_CHANGE {
                a.on_edit_changed();
            }
            0
        }
        WM_SYSCHAR => 0,
        WM_SYSCOMMAND if (wp & 0xFFF0) as u32 == SC_KEYMENU => 0,
        WM_MOUSEMOVE => {
            if !a.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                unsafe { TrackMouseEvent(&mut tme) };
                a.tracking_mouse = true;
            }
            let hv = a.row_at(get_y(lp));
            if hv != a.hover {
                a.hover = hv;
                a.invalidate();
            }
            0
        }
        WM_MOUSELEAVE => {
            a.tracking_mouse = false;
            if a.hover.is_some() {
                a.hover = None;
                a.invalidate();
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = (get_x(lp), get_y(lp));
            let g = a.gear_rect;
            if x >= g.left && x < g.right && y >= g.top && y < g.bottom {
                a.hide();
                open_settings(None, false);
            } else if let Some(i) = a.row_at(y) {
                a.activate_index(i);
            }
            0
        }
        WM_MBUTTONUP => {
            if let Some(i) = a.row_at(get_y(lp)) {
                a.close_index(i);
            }
            0
        }
        WM_RBUTTONUP => {
            if let Some(i) = a.row_at(get_y(lp)) {
                a.sel = i;
                a.invalidate();
                a.row_menu(i, get_x(lp), get_y(lp));
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            let steps = -(delta / 120).signum() * 3;
            let max_scroll = a.results.len().saturating_sub(a.rows_visible) as i32;
            a.scroll = (a.scroll as i32 + steps).clamp(0, max_scroll) as usize;
            a.invalidate();
            0
        }
        WM_SETCURSOR => {
            unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_ARROW)) };
            1
        }
        WM_PAINT => {
            a.paint();
            0
        }
        WM_ERASEBKGND => 1,
        WM_DPICHANGED => 0,
        WM_SETTINGCHANGE => {
            if lp != 0 {
                let p = lp as *const u16;
                let mut len = 0;
                while len < 64 && unsafe { *p.add(len) } != 0 {
                    len += 1;
                }
                let s = unsafe { std::slice::from_raw_parts(p, len) };
                if from_wide(s) == "ImmersiveColorSet" {
                    a.reload_theme();
                }
            }
            0
        }
        WM_DWMCOLORIZATIONCOLORCHANGED => {
            a.reload_theme();
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        m if m == a.taskbar_created && m != 0 => {
            a.add_tray();
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
