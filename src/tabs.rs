//! Browser-tab search via UI Automation, on a background thread.
//!
//! The switcher never waits for this: it shows windows immediately, asks this service
//! to refresh, and merges tabs in when `WM_APP_TABS_READY` arrives. The last snapshot is
//! kept so tabs are searchable instantly on the next open (then refreshed).
//!
//! Technique: for each browser window, find the first `Tab` control (the tab strip;
//! it precedes page content in tree order, so the search stops early), then collect
//! its `TabItem` descendants with their names cached in one round trip.
//! Switching selects the tab with SelectionItemPattern (fallback: LegacyIAccessible
//! default action).

use crate::sys::WM_APP_TABS_READY;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND as WHWND;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

#[derive(Clone, Debug)]
pub struct TabInfo {
    pub id: u32,
    pub hwnd: HWND,
    pub title: String,
    /// The selected tab, i.e. the one the window's own row already represents.
    pub active: bool,
}

unsafe impl Send for TabInfo {}

enum Req {
    Refresh(Vec<(isize, String, String)>),
    Select(u32),
    Config(bool, Vec<String>),
}

#[derive(Default)]
struct Shared {
    tabs: Vec<TabInfo>,
    busy: bool,
}

pub struct TabService {
    tx: Option<Sender<Req>>,
    shared: Arc<Mutex<Shared>>,
    notify: isize,
    enabled: bool,
}

impl TabService {
    pub fn start(notify: HWND) -> Self {
        TabService { tx: None, shared: Arc::new(Mutex::new(Shared::default())), notify: notify as isize, enabled: false }
    }

    /// Lazily starts the worker the first time tab search is enabled.
    pub fn set_enabled(&mut self, on: bool, processes: Vec<String>) {
        self.enabled = on;
        if on && self.tx.is_none() {
            let (tx, rx) = channel();
            let shared = self.shared.clone();
            let notify = self.notify;
            std::thread::Builder::new().name("tabs".into()).spawn(move || worker(rx, shared, notify)).ok();
            self.tx = Some(tx);
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(Req::Config(on, processes));
        }
        if !on {
            self.shared.lock().unwrap().tabs.clear();
        }
    }

    pub fn refresh(&self, windows: Vec<(HWND, String, String)>) {
        if !self.enabled {
            return;
        }
        if let Some(tx) = &self.tx {
            self.shared.lock().unwrap().busy = true;
            let _ = tx.send(Req::Refresh(windows.into_iter().map(|(h, p, t)| (h as isize, p, t)).collect()));
        }
    }

    pub fn select(&self, id: u32) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Req::Select(id));
        }
    }

    pub fn snapshot(&self) -> Vec<TabInfo> {
        self.shared.lock().unwrap().tabs.clone()
    }

    pub fn busy(&self) -> bool {
        self.shared.lock().unwrap().busy
    }
}

struct WindowCache {
    title: String,
    tabs: Vec<(u32, String, bool)>,
    at: Instant,
}

fn worker(rx: Receiver<Req>, shared: Arc<Mutex<Shared>>, notify: isize) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let uia: IUIAutomation = match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
        Ok(u) => u,
        Err(_) => return,
    };
    let mut processes: Vec<String> = vec![];
    let mut elements: HashMap<u32, IUIAutomationElement> = HashMap::new();
    let mut per_window: HashMap<isize, WindowCache> = HashMap::new();
    let mut next_id: u32 = 1;

    while let Ok(req) = rx.recv() {
        // Coalesce: only the latest refresh matters.
        let mut req = req;
        while let Ok(r) = rx.try_recv() {
            match (&req, &r) {
                (Req::Refresh(_), Req::Refresh(_)) => req = r,
                _ => {
                    handle(&uia, req, &mut processes, &mut elements, &mut per_window, &mut next_id, &shared, notify);
                    req = r;
                }
            }
        }
        handle(&uia, req, &mut processes, &mut elements, &mut per_window, &mut next_id, &shared, notify);
    }
}

#[allow(clippy::too_many_arguments)]
fn handle(
    uia: &IUIAutomation,
    req: Req,
    processes: &mut Vec<String>,
    elements: &mut HashMap<u32, IUIAutomationElement>,
    per_window: &mut HashMap<isize, WindowCache>,
    next_id: &mut u32,
    shared: &Arc<Mutex<Shared>>,
    notify: isize,
) {
    match req {
        Req::Config(on, procs) => {
            *processes = procs;
            if !on {
                elements.clear();
                per_window.clear();
            }
        }
        Req::Select(id) => {
            if let Some(el) = elements.get(&id) {
                unsafe {
                    let ok = el
                        .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                        .and_then(|p| p.Select())
                        .is_ok();
                    if !ok {
                        if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId) {
                            let _ = p.DoDefaultAction();
                        }
                    }
                }
            }
        }
        Req::Refresh(windows) => {
            let alive: Vec<isize> = windows.iter().map(|w| w.0).collect();
            per_window.retain(|h, _| alive.contains(h));
            let mut out: Vec<TabInfo> = vec![];
            let mut new_elements: HashMap<u32, IUIAutomationElement> = HashMap::new();
            for (h, process, title) in windows {
                if !processes.iter().any(|p| p.eq_ignore_ascii_case(&process)) {
                    continue;
                }
                // A window whose title hasn't changed in the last few seconds keeps its tabs
                // (only the active tab's title shows in the window title, so this is a heuristic;
                // we still refresh at least every 10 s).
                if let Some(c) = per_window.get(&h) {
                    if c.title == title && c.at.elapsed() < Duration::from_secs(10) && c.tabs.iter().all(|(id, _, _)| elements.contains_key(id)) {
                        for (id, t, active) in &c.tabs {
                            out.push(TabInfo { id: *id, hwnd: h as HWND, title: t.clone(), active: *active });
                            if let Some(e) = elements.get(id) {
                                new_elements.insert(*id, e.clone());
                            }
                        }
                        continue;
                    }
                }
                let tabs = unsafe { enumerate_tabs(uia, h) };
                let mut cached = vec![];
                for (name, el, active) in tabs {
                    let id = *next_id;
                    *next_id = next_id.wrapping_add(1).max(1);
                    new_elements.insert(id, el);
                    cached.push((id, name.clone(), active));
                    out.push(TabInfo { id, hwnd: h as HWND, title: name, active });
                }
                per_window.insert(h, WindowCache { title, tabs: cached, at: Instant::now() });
            }
            *elements = new_elements;
            {
                let mut s = shared.lock().unwrap();
                s.tabs = out;
                s.busy = false;
            }
            unsafe { PostMessageW(notify as HWND, WM_APP_TABS_READY, 0, 0) };
        }
    }
}

/// Synchronous scan used by the Settings "Test now" button. Call from a worker thread.
/// Returns (window title, process, tab titles, milliseconds).
pub fn scan_blocking(windows: &[(isize, String, String)], processes: &[String]) -> Vec<(String, String, Vec<String>, u128)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(uia) = (unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }) else {
        return vec![];
    };
    let mut out = vec![];
    for (h, process, title) in windows {
        if !processes.iter().any(|p| p.eq_ignore_ascii_case(process)) {
            continue;
        }
        let t0 = Instant::now();
        let tabs = unsafe { enumerate_tabs(&uia, *h) };
        let names = tabs.into_iter().map(|(name, _, active)| if active { format!("{name}   ← active tab (shown as the window's own row)") } else { name }).collect();
        out.push((title.clone(), process.clone(), names, t0.elapsed().as_millis()));
    }
    out
}

/// Returns (tab name, element, is the selected/active tab).
unsafe fn enumerate_tabs(uia: &IUIAutomation, h: isize) -> Vec<(String, IUIAutomationElement, bool)> {
    let mut out = vec![];
    unsafe {
        let Ok(root) = uia.ElementFromHandle(WHWND(h as *mut _)) else { return out };
        let Ok(strip_cond) = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabControlTypeId.0)) else { return out };
        let Ok(item_cond) = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabItemControlTypeId.0)) else { return out };
        let Ok(cache) = uia.CreateCacheRequest() else { return out };
        let _ = cache.AddProperty(UIA_NamePropertyId);
        let _ = cache.AddProperty(UIA_SelectionItemIsSelectedPropertyId);
        let scope_root = root.FindFirst(TreeScope_Descendants, &strip_cond).unwrap_or(root);
        let Ok(arr) = scope_root.FindAllBuildCache(TreeScope_Descendants, &item_cond, &cache) else { return out };
        let n = arr.Length().unwrap_or(0);
        for i in 0..n {
            if let Ok(el) = arr.GetElement(i) {
                let name = el.CachedName().map(|b| b.display().to_string()).unwrap_or_default();
                let name = name.trim().to_string();
                if !name.is_empty() {
                    let active = el
                        .GetCachedPropertyValue(UIA_SelectionItemIsSelectedPropertyId)
                        .ok()
                        .and_then(|v| bool::try_from(&v).ok())
                        .unwrap_or(false);
                    out.push((name, el, active));
                }
            }
        }
    }
    out
}
