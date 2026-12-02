//! Enumerate Alt+Tab-eligible top-level windows, fast.

use crate::sys::{from_wide, wide};
use std::collections::HashMap;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug)]
pub struct WinInfo {
    pub hwnd: HWND,
    pub title: String,
    pub pid: u32,
    /// File name, e.g. "chrome.exe".
    pub process: String,
    pub exe_path: String,
}

#[derive(Default)]
pub struct ProcCache {
    map: HashMap<u32, (String, String)>,
}

impl ProcCache {
    fn get(&mut self, pid: u32) -> (String, String) {
        if let Some(v) = self.map.get(&pid) {
            return v.clone();
        }
        let path = process_path(pid).unwrap_or_default();
        let name = path.rsplit('\\').next().unwrap_or("").to_string();
        let v = (name, path);
        if !v.1.is_empty() {
            self.map.insert(pid, v.clone());
        }
        v
    }
    fn retain(&mut self, alive: &[u32]) {
        self.map.retain(|pid, _| alive.contains(pid));
    }
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn window_title(h: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(h);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn is_cloaked(h: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut c_void, 4) };
    hr >= 0 && cloaked != 0
}

/// Same rules the original Switcheroo and the Windows shell use for Alt+Tab.
fn is_alt_tab_window(h: HWND) -> bool {
    unsafe {
        if IsWindowVisible(h) == 0 {
            return false;
        }
        if GetWindowTextLengthW(h) == 0 {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let app_window = ex & WS_EX_APPWINDOW != 0;
        if !app_window {
            if ex & WS_EX_TOOLWINDOW != 0 || ex & WS_EX_NOACTIVATE != 0 {
                return false;
            }
            let owner = GetWindow(h, GW_OWNER);
            if !owner.is_null() && IsWindowVisible(owner) != 0 {
                return false;
            }
        }
        let prop = wide("ITaskList_Deleted");
        if !GetPropW(h, prop.as_ptr()).is_null() {
            return false;
        }
        if is_cloaked(h) {
            return false;
        }
        let cls = class_name(h);
        if cls == "Windows.UI.Core.CoreWindow" {
            return false;
        }
        true
    }
}

/// For UWP apps the frame window belongs to ApplicationFrameHost; find the real app's pid.
fn uwp_real_pid(frame: HWND, frame_pid: u32) -> u32 {
    struct Ctx {
        frame_pid: u32,
        found: u32,
    }
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
        let ctx = unsafe { &mut *(lp as *mut Ctx) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid != ctx.frame_pid {
            ctx.found = pid;
            return 0;
        }
        1
    }
    let mut ctx = Ctx { frame_pid, found: frame_pid };
    unsafe { EnumChildWindows(frame, Some(cb), &mut ctx as *mut Ctx as LPARAM) };
    ctx.found
}

pub fn enumerate(cache: &mut ProcCache, skip: HWND, excluded: &[String]) -> Vec<WinInfo> {
    let mut hwnds: Vec<HWND> = Vec::with_capacity(64);
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
        let v = unsafe { &mut *(lp as *mut Vec<HWND>) };
        v.push(h);
        1
    }
    unsafe { EnumWindows(Some(cb), &mut hwnds as *mut Vec<HWND> as LPARAM) };

    let mut out = Vec::with_capacity(32);
    let mut pids = Vec::with_capacity(32);
    for h in hwnds {
        if h == skip || !is_alt_tab_window(h) {
            continue;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if class_name(h) == "ApplicationFrameWindow" {
            pid = uwp_real_pid(h, pid);
        }
        let (process, exe_path) = cache.get(pid);
        if excluded.iter().any(|e| e.eq_ignore_ascii_case(&process)) {
            continue;
        }
        pids.push(pid);
        out.push(WinInfo { hwnd: h, title: window_title(h), pid, process, exe_path });
    }
    cache.retain(&pids);
    out
}

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

/// Cheap icon lookup (no cross-process messaging).
pub fn class_icon(h: HWND, big: bool) -> HICON {
    unsafe {
        let i = GetClassLongPtrW(h, if big { GCLP_HICON } else { GCLP_HICONSM }) as HICON;
        if !i.is_null() {
            return i;
        }
        GetClassLongPtrW(h, if big { GCLP_HICONSM } else { GCLP_HICON }) as HICON
    }
}

/// Asks the window for its icon; bounded by a short timeout so hung apps can't stall us.
pub fn message_icon(h: HWND, big: bool) -> HICON {
    let kinds: [usize; 2] = if big { [ICON_BIG as usize, ICON_SMALL2 as usize] } else { [ICON_SMALL2 as usize, ICON_BIG as usize] };
    for k in kinds {
        let mut r: usize = 0;
        let ok = unsafe { SendMessageTimeoutW(h, WM_GETICON, k, 0, SMTO_ABORTIFHUNG | SMTO_BLOCK, 25, &mut r) };
        if ok != 0 && r != 0 {
            return r as HICON;
        }
    }
    std::ptr::null_mut()
}

/// Icon of an executable file (cached by caller; must not be destroyed while in use).
pub fn exe_icon(path: &str, big: bool) -> HICON {
    if path.is_empty() {
        return std::ptr::null_mut();
    }
    let w = wide(path);
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let flags = SHGFI_ICON | if big { SHGFI_LARGEICON } else { SHGFI_SMALLICON };
    let r = unsafe { SHGetFileInfoW(w.as_ptr(), 0, &mut info, std::mem::size_of::<SHFILEINFOW>() as u32, flags) };
    if r != 0 { info.hIcon } else { std::ptr::null_mut() }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

pub fn activate(h: HWND) {
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindowAsync(h, SW_RESTORE);
        }
        if SetForegroundWindow(h) == 0 {
            // Fallback when foreground lock prevents us (rare: we normally own the foreground).
            SwitchToThisWindow(h, 1);
        }
    }
}

pub fn close(h: HWND) {
    unsafe {
        PostMessageW(h, WM_SYSCOMMAND, SC_CLOSE as usize, 0);
    }
}

pub fn is_window(h: HWND) -> bool {
    unsafe { IsWindow(h) != 0 }
}

#[allow(dead_code)]
pub fn title_of(h: HWND) -> String {
    let mut buf = [0u16; 512];
    unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(&buf)
}
