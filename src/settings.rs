//! Settings window (separate process: `switcherust.exe --settings`), built with egui.
//! Changes save automatically and are pushed to the running switcher instantly.

use crate::config::{self, Config, SortMode, ThemeChoice};
use crate::docs;
use crate::matching::{self, Algorithm, CaseMode, MatchSettings, Matcher, SearchTarget};
use crate::sys;
use crate::winlist::{self, ProcCache};
use eframe::egui::{self, Color32, RichText, text::LayoutJob, TextFormat};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Start,
    Activation,
    Matching,
    Tabs,
    Appearance,
    Excluded,
    Shortcuts,
    About,
}

impl Page {
    const ALL: [Page; 8] = [Page::Start, Page::Activation, Page::Matching, Page::Tabs, Page::Appearance, Page::Excluded, Page::Shortcuts, Page::About];
    fn label(self) -> &'static str {
        match self {
            Page::Start => "🏠  Overview",
            Page::Activation => "⌨  Shortcut & startup",
            Page::Matching => "🔍  Search & matching",
            Page::Tabs => "🗂  Browser tabs",
            Page::Appearance => "🎨  Appearance",
            Page::Excluded => "🚫  Hidden apps",
            Page::Shortcuts => "❔  Keyboard shortcuts",
            Page::About => "ℹ  About",
        }
    }
    fn from_arg(s: &str) -> Page {
        match s {
            "activation" | "hotkey" => Page::Activation,
            "matching" => Page::Matching,
            "tabs" => Page::Tabs,
            "appearance" => Page::Appearance,
            "excluded" => Page::Excluded,
            "shortcuts" | "help" => Page::Shortcuts,
            "about" => Page::About,
            _ => Page::Start,
        }
    }
}

type TabScan = Vec<(String, String, Vec<String>, u128)>;

struct SettingsApp {
    cfg: Config,
    saved: Config,
    dirty_since: Option<Instant>,
    file_mtime: Option<SystemTime>,
    page: Page,
    welcome: bool,
    doc_algo: Algorithm,
    reload_bits: Option<isize>,
    main_running: bool,
    last_poll: Instant,
    run_on_startup: bool,
    try_query: String,
    windows: Vec<(String, String)>,
    compare_idx: Option<usize>,
    excluded_text: String,
    tab_proc_text: String,
    tab_scan: Arc<Mutex<Option<(TabScan, u128)>>>,
    tab_scanning: bool,
    applied_theme: Option<ThemeChoice>,
}

fn mtime() -> Option<SystemTime> {
    std::fs::metadata(config::path()).and_then(|m| m.modified()).ok()
}

fn list_windows(cfg: &Config) -> Vec<(String, String)> {
    let mut cache = ProcCache::default();
    winlist::enumerate(&mut cache, std::ptr::null_mut(), &cfg.excluded)
        .into_iter()
        .filter(|w| w.title != sys::SETTINGS_TITLE)
        .map(|w| (w.title, w.process.trim_end_matches(".exe").to_string()))
        .collect()
}

pub fn run(page: Option<String>, welcome: bool) {
    let existing = sys::find_settings_window();
    if !existing.is_null() {
        sys::focus_window(existing);
        return;
    }
    let (cfg, _) = config::load();
    let icon = egui::IconData { rgba: crate::icon_art::render_icon_rgba(64), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(sys::SETTINGS_TITLE)
            .with_inner_size([1040.0, 760.0])
            .with_min_inner_size([780.0, 520.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    let windows = list_windows(&cfg);
    let app = SettingsApp {
        saved: cfg.clone(),
        excluded_text: cfg.excluded.join("\n"),
        tab_proc_text: cfg.tab_processes.join("\n"),
        doc_algo: cfg.matching.algorithm,
        cfg,
        dirty_since: None,
        file_mtime: mtime(),
        page: page.as_deref().map(Page::from_arg).unwrap_or(Page::Start),
        welcome,
        reload_bits: sys::notify_reload(),
        main_running: !sys::find_main_window().is_null(),
        last_poll: Instant::now(),
        run_on_startup: sys::run_on_startup_enabled(),
        try_query: String::new(),
        windows,
        compare_idx: None,
        tab_scan: Arc::new(Mutex::new(None)),
        tab_scanning: false,
        applied_theme: None,
    };
    let _ = eframe::run_native(
        sys::SETTINGS_TITLE,
        options,
        Box::new(|cc| {
            setup_style(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    );
}

fn c32((r, g, b): (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn setup_style(ctx: &egui::Context) {
    // Native Windows typeface.
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        ctx.add_font(egui::epaint::text::FontInsert::new(
            "segoe",
            egui::FontData::from_owned(bytes),
            vec![egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Highest }],
        ));
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
        ctx.add_font(egui::epaint::text::FontInsert::new(
            "segoe_sym",
            egui::FontData::from_owned(bytes),
            vec![egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest }],
        ));
    }
    let (_, light, dark) = sys::accent_colors();
    ctx.all_styles_mut(|s| {
        use egui::{FontId, TextStyle};
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(22.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0));
        s.spacing.item_spacing = egui::vec2(8.0, 7.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 26.0;
    });
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.visuals.selection.bg_fill = c32(light).gamma_multiply(0.55);
        s.visuals.selection.stroke.color = Color32::WHITE;
        s.visuals.hyperlink_color = c32(light);
        s.visuals.panel_fill = Color32::from_rgb(32, 32, 32);
    });
    ctx.style_mut_of(egui::Theme::Light, |s| {
        s.visuals.selection.bg_fill = c32(dark).gamma_multiply(0.35);
        s.visuals.selection.stroke.color = Color32::BLACK;
        s.visuals.hyperlink_color = c32(dark);
        s.visuals.panel_fill = Color32::from_rgb(243, 243, 243);
    });
}

fn accent(ui: &egui::Ui) -> Color32 {
    let (_, light, dark) = sys::accent_colors();
    if ui.visuals().dark_mode { c32(light) } else { c32(dark) }
}

fn highlighted(text: &str, positions: &[usize], ui: &egui::Ui) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let normal = TextFormat { font_id: font.clone(), color: ui.visuals().text_color(), ..Default::default() };
    let hl = TextFormat { font_id: font, color: accent(ui), underline: egui::Stroke::new(1.0, accent(ui)), ..Default::default() };
    let mut buf = String::new();
    let mut cur_hl = false;
    for (i, ch) in text.chars().enumerate() {
        let h = positions.binary_search(&i).is_ok();
        if h != cur_hl && !buf.is_empty() {
            job.append(&buf, 0.0, if cur_hl { hl.clone() } else { normal.clone() });
            buf.clear();
        }
        cur_hl = h;
        buf.push(ch);
    }
    if !buf.is_empty() {
        job.append(&buf, 0.0, if cur_hl { hl } else { normal });
    }
    job
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fill = if ui.visuals().dark_mode { Color32::from_rgb(43, 43, 43) } else { Color32::from_rgb(251, 251, 251) };
    let stroke = if ui.visuals().dark_mode { Color32::from_rgb(29, 29, 29) } else { Color32::from_rgb(229, 229, 229) };
    egui::Frame::NONE
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, stroke))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).weak());
}

fn score_bar(ui: &mut egui::Ui, score: Option<f32>, min: f32) {
    let s = score.unwrap_or(0.0);
    let pass = score.is_some() && s >= min;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(110.0, 16.0), egui::Sense::hover());
    let p = ui.painter();
    let bg = ui.visuals().extreme_bg_color;
    p.rect_filled(rect, 3.0, bg);
    let mut fillr = rect;
    fillr.set_width(rect.width() * (s / 100.0).clamp(0.0, 1.0));
    let col = if pass { accent(ui) } else { ui.visuals().weak_text_color().gamma_multiply(0.6) };
    p.rect_filled(fillr, 3.0, col);
    // threshold marker
    let x = rect.left() + rect.width() * (min / 100.0).clamp(0.0, 1.0);
    p.line_segment([egui::pos2(x, rect.top() - 2.0), egui::pos2(x, rect.bottom() + 2.0)], egui::Stroke::new(1.5, ui.visuals().text_color()));
    let label = match score {
        Some(v) => format!("{v:.0}"),
        None => "—".into(),
    };
    ui.label(RichText::new(label).monospace().color(if pass { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() }));
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.housekeeping(&ctx);

        egui::Panel::left("nav").resizable(false).exact_size(220.0).show(ui, |ui| {
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.heading(RichText::new("switcherust").strong());
                    ui.label(RichText::new("the Rust Switcher").weak());
                });
            });
            ui.add_space(12.0);
            for p in Page::ALL {
                let selected = self.page == p;
                let resp = ui.add_sized([ui.available_width(), 34.0], egui::Button::selectable(selected, (RichText::new(p.label()).size(14.5), egui::Atom::grow())));
                if resp.clicked() {
                    self.page = p;
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.add_space(10.0);
                let status = if self.main_running {
                    RichText::new("● switcherust is running").color(Color32::from_rgb(16, 160, 80))
                } else {
                    RichText::new("● switcherust is not running").color(Color32::from_rgb(200, 80, 60))
                };
                ui.label(status);
                hint(ui, "Changes save automatically.");
            });
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(6.0);
                match self.page {
                    Page::Start => self.page_start(ui),
                    Page::Activation => self.page_activation(ui),
                    Page::Matching => self.page_matching(ui),
                    Page::Tabs => self.page_tabs(ui),
                    Page::Appearance => self.page_appearance(ui),
                    Page::Excluded => self.page_excluded(ui),
                    Page::Shortcuts => self.page_shortcuts(ui),
                    Page::About => self.page_about(ui),
                }
                ui.add_space(24.0);
            });
        });
    }
}

impl SettingsApp {
    fn housekeeping(&mut self, ctx: &egui::Context) {
        if self.applied_theme != Some(self.cfg.theme) {
            ctx.set_theme(match self.cfg.theme {
                ThemeChoice::System => egui::ThemePreference::System,
                ThemeChoice::Light => egui::ThemePreference::Light,
                ThemeChoice::Dark => egui::ThemePreference::Dark,
            });
            self.applied_theme = Some(self.cfg.theme);
        }
        // Debounced autosave + live push to the running switcher.
        if self.cfg != self.saved {
            let since = *self.dirty_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_millis(250) {
                if config::save(&self.cfg).is_ok() {
                    self.saved = self.cfg.clone();
                    self.file_mtime = mtime();
                    self.reload_bits = sys::notify_reload();
                }
                self.dirty_since = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(260));
            }
        }
        // Poll: is the switcher running? Did someone else (e.g. the switcher's "hide app" menu) change the file?
        if self.last_poll.elapsed() >= Duration::from_secs(1) {
            self.last_poll = Instant::now();
            let running = !sys::find_main_window().is_null();
            if running && !self.main_running {
                self.reload_bits = sys::notify_reload();
            }
            self.main_running = running;
            let m = mtime();
            if m != self.file_mtime && self.cfg == self.saved {
                let (cfg, _) = config::load();
                self.excluded_text = cfg.excluded.join("\n");
                self.tab_proc_text = cfg.tab_processes.join("\n");
                self.cfg = cfg.clone();
                self.saved = cfg;
                self.file_mtime = m;
            }
            self.run_on_startup = sys::run_on_startup_enabled();
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn hotkey_status(&self, ui: &mut egui::Ui) {
        let h = self.cfg.hotkey;
        if !self.cfg.hotkey_enabled {
            ui.label(RichText::new("Keyboard shortcut is turned off.").weak());
            return;
        }
        if !(h.ctrl || h.alt || h.shift || h.win) && !(0x70..=0x87).contains(&h.vk) {
            ui.colored_label(Color32::from_rgb(220, 140, 0), "⚠ Add at least one modifier (Ctrl, Alt, Shift or Win), or the key will stop working everywhere else.");
            return;
        }
        if self.cfg != self.saved {
            ui.label(RichText::new("Saving…").weak());
            return;
        }
        match self.reload_bits {
            None => {
                ui.colored_label(Color32::from_rgb(220, 140, 0), "switcherust isn't running, so the shortcut isn't active.");
            }
            Some(b) if b & sys::RELOAD_HOTKEY_OK != 0 => {
                ui.colored_label(Color32::from_rgb(16, 160, 80), format!("✔ {} is active.", h.label()));
            }
            Some(_) => {
                ui.colored_label(
                    Color32::from_rgb(220, 80, 60),
                    format!("✖ {} is already taken by another app (or Windows). Pick a different combination.", h.label()),
                );
            }
        }
    }

    // ------------------------------------------------------------------ pages

    fn page_start(&mut self, ui: &mut egui::Ui) {
        if self.welcome {
            ui.heading(RichText::new("Welcome to switcherust, the Rust Switcher 👋").size(26.0));
            ui.label("switcherust runs quietly in the notification area (system tray) and lets you jump to any open window by typing a few letters of its name.");
            ui.add_space(8.0);
        } else {
            ui.heading("Overview");
        }
        card(ui, |ui| {
            ui.label(RichText::new("Open the switcher").strong().size(16.0));
            ui.horizontal_wrapped(|ui| {
                ui.label("Press");
                let label = if self.cfg.hotkey_enabled { self.cfg.hotkey.label() } else { "(no shortcut)".into() };
                ui.label(RichText::new(label).strong().size(18.0).color(accent(ui)));
                if self.cfg.alt_tab {
                    ui.label("or");
                    ui.label(RichText::new("Alt+Tab").strong().size(18.0).color(accent(ui)));
                }
                ui.label(", type a few letters, then press Enter.");
            });
            self.hotkey_status(ui);
            ui.horizontal(|ui| {
                if ui.button("Change shortcut…").clicked() {
                    self.page = Page::Activation;
                }
                if !self.main_running && ui.button("▶ Start switcherust").clicked() {
                    if let Ok(exe) = std::env::current_exe() {
                        let _ = std::process::Command::new(exe).spawn();
                    }
                }
            });
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(RichText::new("Getting back to these settings").strong().size(16.0));
            for (a, b) in [
                ("Tray icon", "Right-click the switcherust icon in the taskbar's notification area and choose Settings. If you can't see it, click the ^ arrow, or pin it in Windows Settings → Personalization → Taskbar → Other system tray icons."),
                ("In the switcher", "Click the ⚙ gear, or press Ctrl+, (Ctrl + comma) or Alt+O."),
                ("Start menu / Explorer", "Launch switcherust again while it's running and this window opens."),
                ("Help", "Press F1 in the switcher to see every keyboard shortcut."),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{a}:")).strong());
                    ui.label(b);
                });
            }
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(RichText::new("Search").strong().size(16.0));
            ui.horizontal_wrapped(|ui| {
                ui.label("Matching algorithm:");
                ui.label(RichText::new(self.cfg.matching.algorithm.name()).strong());
                ui.label("—");
                ui.label(docs::doc(self.cfg.matching.algorithm).tagline);
            });
            if ui.button("Compare algorithms…").clicked() {
                self.page = Page::Matching;
            }
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(RichText::new("Start with Windows").strong().size(16.0));
            if ui.checkbox(&mut self.run_on_startup, "Run switcherust when I sign in").changed() {
                sys::set_run_on_startup(self.run_on_startup);
            }
        });
    }

    fn page_activation(&mut self, ui: &mut egui::Ui) {
        ui.heading("Shortcut & startup");
        card(ui, |ui| {
            ui.checkbox(&mut self.cfg.hotkey_enabled, RichText::new("Open the switcher with a keyboard shortcut").strong());
            ui.add_enabled_ui(self.cfg.hotkey_enabled, |ui| {
                ui.horizontal(|ui| {
                    let h = &mut self.cfg.hotkey;
                    ui.toggle_value(&mut h.ctrl, "Ctrl");
                    ui.toggle_value(&mut h.alt, "Alt");
                    ui.toggle_value(&mut h.shift, "Shift");
                    ui.toggle_value(&mut h.win, "Win");
                    ui.label("+");
                    egui::ComboBox::from_id_salt("key").width(150.0).selected_text(config::key_name(h.vk)).show_ui(ui, |ui| {
                        for (vk, name) in config::bindable_keys() {
                            ui.selectable_value(&mut h.vk, vk, name);
                        }
                    });
                    ui.add_space(12.0);
                    ui.label(RichText::new(h.label()).strong().size(17.0).color(accent(ui)));
                });
                self.hotkey_status(ui);
                hint(ui, "Tip: Alt+Space normally opens a window's system menu, and PowerToys Run also uses it by default. If it's taken, try Ctrl+Alt+Space, Win+` or Alt+`.");
                if ui.button("Reset to Alt+Space").clicked() {
                    self.cfg.hotkey = config::Hotkey::default();
                }
            });
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.checkbox(&mut self.cfg.alt_tab, RichText::new("Replace Windows Alt+Tab").strong());
            hint(ui, "Hold Alt and press Tab to move through windows, then release Alt to switch. Shift+Alt+Tab goes backwards. Press Ctrl+Alt+Tab to keep the switcher open so you can type a search.");
            hint(ui, "Windows blocks this while an app running as administrator is in front. For those, Windows' own Alt+Tab appears.");
            if self.cfg.alt_tab && self.cfg == self.saved {
                if let Some(b) = self.reload_bits {
                    if b & sys::RELOAD_HOOK_OK == 0 {
                        ui.colored_label(Color32::from_rgb(220, 80, 60), "✖ Couldn't install the keyboard hook.");
                    }
                }
            }
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            if ui.checkbox(&mut self.run_on_startup, RichText::new("Run when Windows starts").strong()).changed() {
                sys::set_run_on_startup(self.run_on_startup);
            }
            ui.checkbox(&mut self.cfg.startup_notification, "Show a notification when switcherust starts (not shown when it starts with Windows)");
        });
    }

    fn page_matching(&mut self, ui: &mut egui::Ui) {
        ui.heading("Search & matching");
        hint(ui, "Choose how your typing is matched against window titles. Click an algorithm to read how it works. Example scores are calculated live with your current tweaks.");
        ui.add_space(6.0);

        ui.horizontal_top(|ui| {
            // ---- algorithm list ----
            ui.vertical(|ui| {
                ui.set_width(250.0);
                for a in Algorithm::ALL {
                    let in_use = self.cfg.matching.algorithm == a;
                    let text = if in_use { RichText::new(format!("✔ {}", a.name())).strong() } else { RichText::new(format!("   {}", a.name())) };
                    let r = ui.add_sized([250.0, 30.0], egui::Button::selectable(self.doc_algo == a, (text, egui::Atom::grow())));
                    if r.clicked() {
                        self.doc_algo = a;
                    }
                    if r.double_clicked() {
                        self.cfg.matching.algorithm = a;
                    }
                }
                hint(ui, "Click to read. Double-click to use.");
            });
            ui.separator();
            // ---- documentation ----
            ui.vertical(|ui| {
                let a = self.doc_algo;
                let d = docs::doc(a);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(a.name()).size(20.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.cfg.matching.algorithm == a {
                            ui.label(RichText::new("✔ In use").color(accent(ui)).strong());
                        } else if ui.button(RichText::new("Use this algorithm").strong()).clicked() {
                            self.cfg.matching.algorithm = a;
                        }
                    });
                });
                ui.label(RichText::new(d.tagline).italics());
                ui.add_space(4.0);
                ui.label(d.description);
                ui.add_space(4.0);
                ui.label(RichText::new("How it scores").strong());
                ui.label(d.how);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("👍 Good for:").strong());
                    ui.label(d.good_for);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("👎 Weak at:").strong());
                    ui.label(d.weak_at);
                });
                ui.add_space(6.0);

                // Tweaks for this algorithm
                ui.label(RichText::new("Tweaks for this algorithm").strong());
                let m = &mut self.cfg.matching;
                let mut min = m.min_score(a);
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut min, 0.0..=100.0).step_by(1.0).text("minimum score"));
                    if ui.small_button("default").clicked() {
                        min = a.default_min_score();
                    }
                })
                .response
                .on_hover_text("Windows scoring below this are hidden. The vertical line in the score bars marks it.");
                m.set_min_score(a, min);
                match a {
                    Algorithm::Fuzzy => {
                        ui.add(egui::Slider::new(&mut m.fuzzy_word_start_bonus, 0.0..=16.0).step_by(0.5).text("word-start bonus"))
                            .on_hover_text("Extra points when a letter matches at the start of a word or a camelCase hump. Higher values favour initials like \"vsc\".");
                        ui.add(egui::Slider::new(&mut m.fuzzy_consecutive_bonus, 0.0..=16.0).step_by(0.5).text("consecutive bonus"))
                            .on_hover_text("Extra points when a letter directly follows the previous match. Higher values favour unbroken substrings.");
                        ui.add(egui::Slider::new(&mut m.fuzzy_gap_penalty, 0.0..=4.0).step_by(0.25).text("gap penalty"))
                            .on_hover_text("Points lost for each skipped letter between matches (the first skipped letter costs 3×).");
                        if ui.small_button("Reset fuzzy tweaks").clicked() {
                            let d = MatchSettings::default();
                            m.fuzzy_word_start_bonus = d.fuzzy_word_start_bonus;
                            m.fuzzy_consecutive_bonus = d.fuzzy_consecutive_bonus;
                            m.fuzzy_gap_penalty = d.fuzzy_gap_penalty;
                        }
                    }
                    Algorithm::Prefix => {
                        ui.checkbox(&mut m.prefix_any_word, "Also accept a match at the start of any word");
                    }
                    Algorithm::JaroWinkler => {
                        ui.add(egui::Slider::new(&mut m.jw_prefix_scale, 0.0..=0.25).step_by(0.01).text("prefix scale (p)"))
                            .on_hover_text("How much a shared beginning (up to 4 letters) raises the score. 0 gives plain Jaro, 0.1 is standard and 0.25 is the maximum.");
                    }
                    _ => {}
                }

                ui.add_space(6.0);
                ui.label(RichText::new("Examples").strong());
                let s = self.cfg.matching.clone();
                let matcher_for = |q: &str| Matcher::with_algorithm(q, &s, a);
                egui::Grid::new("examples").num_columns(3).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                    ui.label(RichText::new("You type").weak());
                    ui.label(RichText::new("Window title").weak());
                    ui.label(RichText::new("Score").weak());
                    ui.end_row();
                    for (q, c) in d.examples {
                        let mt = matcher_for(q);
                        let r = mt.score_str(c);
                        ui.label(RichText::new(format!("\"{q}\"")).monospace().strong());
                        let pos = r.as_ref().map(|r| r.positions.clone()).unwrap_or_default();
                        ui.label(highlighted(c, &pos, ui));
                        ui.horizontal(|ui| score_bar(ui, r.map(|r| r.score), s.min_score(a)));
                        ui.end_row();
                    }
                });
            });
        });

        ui.add_space(12.0);
        card(ui, |ui| {
            ui.label(RichText::new("General tweaks (all algorithms)").strong().size(16.0));
            let m = &mut self.cfg.matching;
            ui.horizontal(|ui| {
                ui.label("Letter case:");
                ui.radio_value(&mut m.case_mode, CaseMode::Smart, "Smart").on_hover_text("Ignore case unless you type a capital letter.");
                ui.radio_value(&mut m.case_mode, CaseMode::Ignore, "Ignore");
                ui.radio_value(&mut m.case_mode, CaseMode::Sensitive, "Match exactly");
            });
            ui.checkbox(&mut m.fold_accents, "Ignore accents (typing \"cafe\" finds \"Café\")");
            ui.checkbox(&mut m.split_words, "Match each word separately, in any order, in the title or the app name")
                .on_hover_text("\"br outl\" finds an Outlook tab in Brave: \"br\" matches the app, \"outl\" the title. Each word must match somewhere; the row's score is the average of its words. Token sort/set and weighted ratio already work word-by-word, so this doesn't change them.");
            ui.horizontal(|ui| {
                ui.label("Search in:");
                egui::ComboBox::from_id_salt("target")
                    .selected_text(match m.target {
                        SearchTarget::Best => "Title or app name (best of both)",
                        SearchTarget::Title => "Window title only",
                        SearchTarget::Process => "App (process) name only",
                        SearchTarget::Combined => "Title + app name as one text",
                    })
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut m.target, SearchTarget::Best, "Title or app name (best of both)");
                        ui.selectable_value(&mut m.target, SearchTarget::Title, "Window title only");
                        ui.selectable_value(&mut m.target, SearchTarget::Process, "App (process) name only");
                        ui.selectable_value(&mut m.target, SearchTarget::Combined, "Title + app name as one text");
                    });
            });
            if m.target == SearchTarget::Best {
                ui.add(egui::Slider::new(&mut m.process_weight, 0.0..=1.0).step_by(0.05).text("app-name weight"))
                    .on_hover_text("App-name matches are multiplied by this. Below 1, a match in the title beats an equally good match in the app name.");
            }
            ui.checkbox(&mut m.keep_recency_order, "Keep most-recently-used order (only filter, don't sort by score)");
        });

        ui.add_space(8.0);
        self.try_it(ui);
    }

    fn try_it(&mut self, ui: &mut egui::Ui) {
        let a = self.doc_algo;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Try it on your open windows").strong().size(16.0));
                if ui.small_button("⟳ Refresh windows").clicked() {
                    self.windows = list_windows(&self.cfg);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Type a search:");
                ui.add(egui::TextEdit::singleline(&mut self.try_query).desired_width(260.0).hint_text("e.g. vsc"));
                ui.label(RichText::new(format!("using {}", a.name())).weak());
            });
            if self.try_query.trim().is_empty() {
                hint(ui, "Results show here, ranked the way the switcher would rank them. Rows below the minimum score are greyed out (hidden in the switcher). Click a row to compare every algorithm on it.");
                return;
            }
            let s = self.cfg.matching.clone();
            let matcher = Matcher::with_algorithm(&self.try_query, &s, a);
            let min = s.min_score(a);
            let mut rows: Vec<(usize, Option<matching::Ranked>)> =
                self.windows.iter().enumerate().map(|(i, (t, p))| (i, matching::score_item(&matcher, t, p))).collect();
            rows.sort_by(|x, y| {
                let sx = x.1.as_ref().map(|r| r.score).unwrap_or(-1.0);
                let sy = y.1.as_ref().map(|r| r.score).unwrap_or(-1.0);
                sy.partial_cmp(&sx).unwrap_or(std::cmp::Ordering::Equal)
            });
            egui::Grid::new("try").num_columns(3).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
                for (i, r) in rows.iter().take(25) {
                    let (title, process) = &self.windows[*i];
                    let score = r.as_ref().map(|r| r.score);
                    let pass = score.map(|v| v >= min).unwrap_or(false);
                    ui.horizontal(|ui| score_bar(ui, score, min));
                    let tp = r.as_ref().map(|r| r.title_pos.clone()).unwrap_or_default();
                    let mut job = highlighted(title, &tp, ui);
                    if !pass {
                        for sec in &mut job.sections {
                            sec.format.color = sec.format.color.gamma_multiply(0.45);
                        }
                    }
                    let resp = ui.add(egui::Label::new(job).truncate().sense(egui::Sense::click()));
                    if resp.clicked() {
                        self.compare_idx = Some(*i);
                    }
                    let pp = r.as_ref().map(|r| r.process_pos.clone()).unwrap_or_default();
                    ui.label(highlighted(process, &pp, ui));
                    ui.end_row();
                }
            });

            if let Some(ci) = self.compare_idx {
                if let Some((title, process)) = self.windows.get(ci).cloned() {
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("Every algorithm: \"{}\" vs \"{}\"", self.try_query, title)).strong());
                    egui::Grid::new("compare").num_columns(2).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
                        for alg in Algorithm::ALL {
                            let m = Matcher::with_algorithm(&self.try_query, &s, alg);
                            let r = matching::score_item(&m, &title, &process);
                            let name = if alg == s.algorithm { RichText::new(format!("✔ {}", alg.name())).strong() } else { RichText::new(alg.name()) };
                            if ui.add(egui::Label::new(name).sense(egui::Sense::click())).on_hover_text("Click to read about this algorithm").clicked() {
                                self.doc_algo = alg;
                            }
                            ui.horizontal(|ui| score_bar(ui, r.map(|r| r.score), s.min_score(alg)));
                            ui.end_row();
                        }
                    });
                }
            }
        });
    }

    fn page_tabs(&mut self, ui: &mut egui::Ui) {
        ui.heading("Browser tabs");
        card(ui, |ui| {
            ui.checkbox(&mut self.cfg.search_tabs, RichText::new("Search inside browsers for open tabs").strong());
            ui.label("When you type a search, tabs from your browser windows also appear as results (shown as \"chrome tab\", \"msedge tab\", …). Choosing one brings that window forward and selects the tab.");
            ui.add_space(4.0);
            ui.label(RichText::new("How it works").strong());
            hint(ui, "switcherust reads each browser's tab strip through Windows UI Automation (the accessibility interface screen readers use), on a background thread. The switcher opens instantly with windows, and tabs are merged in when the scan finishes (usually tens of milliseconds per browser window). The last scan is reused so tabs are searchable right away.");
            hint(ui, "Side effect: reading the tab strip makes Chromium browsers turn on their accessibility support, which can use a little extra memory and CPU. Turn this off if you notice any slowdown.");
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(RichText::new("Apps to scan for tabs").strong());
            hint(ui, "One process name per line. Chrome, Edge, Brave, Vivaldi, Opera and Firefox are included by default.");
            if ui.add(egui::TextEdit::multiline(&mut self.tab_proc_text).desired_rows(6).desired_width(300.0)).changed() {
                self.cfg.tab_processes = self.tab_proc_text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
            }
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Test").strong());
                let btn = ui.add_enabled(!self.tab_scanning, egui::Button::new("Scan my browser windows now"));
                if btn.clicked() {
                    self.tab_scanning = true;
                    let slot = self.tab_scan.clone();
                    let procs = self.cfg.tab_processes.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let mut cache = ProcCache::default();
                        let wins: Vec<(isize, String, String)> = winlist::enumerate(&mut cache, std::ptr::null_mut(), &[])
                            .into_iter()
                            .map(|w| (w.hwnd as isize, w.process, w.title))
                            .collect();
                        let t0 = Instant::now();
                        let r = crate::tabs::scan_blocking(&wins, &procs);
                        *slot.lock().unwrap() = Some((r, t0.elapsed().as_millis()));
                        ctx.request_repaint();
                    });
                }
                if self.tab_scanning {
                    ui.spinner();
                }
            });
            let done = self.tab_scan.lock().unwrap().clone();
            if let Some((res, total)) = done {
                self.tab_scanning = false;
                if res.is_empty() {
                    hint(ui, "No browser windows from the list above are open.");
                }
                ui.label(format!("Total: {total} ms"));
                for (title, process, tabs, ms) in res {
                    egui::CollapsingHeader::new(format!("{process} — {title}  ({} tabs, {ms} ms)", tabs.len())).show(ui, |ui| {
                        for t in tabs {
                            ui.label(format!("• {t}"));
                        }
                    });
                }
            }
        });
    }

    fn page_appearance(&mut self, ui: &mut egui::Ui) {
        ui.heading("Appearance");
        card(ui, |ui| {
            ui.label(RichText::new("Theme").strong());
            let sys_mode = if sys::system_dark() { "currently dark" } else { "currently light" };
            ui.radio_value(&mut self.cfg.theme, ThemeChoice::System, format!("Follow Windows ({sys_mode})"));
            ui.radio_value(&mut self.cfg.theme, ThemeChoice::Light, "Light");
            ui.radio_value(&mut self.cfg.theme, ThemeChoice::Dark, "Dark");
            hint(ui, "Highlights use your Windows accent color. The switcher updates as soon as you change the Windows theme.");
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(RichText::new("Switcher window").strong());
            ui.label("Open on:");
            ui.radio_value(&mut self.cfg.monitor, config::MonitorChoice::Primary, "My primary monitor (the main display in Windows display settings)");
            ui.radio_value(&mut self.cfg.monitor, config::MonitorChoice::ActiveWindow, "The monitor with the window I'm working in (the one that has keyboard focus)");
            ui.radio_value(&mut self.cfg.monitor, config::MonitorChoice::MouseCursor, "The monitor under the mouse pointer");
            ui.add_space(6.0);
            ui.add(egui::Slider::new(&mut self.cfg.width, 480..=1600).step_by(10.0).text("width (px at 100% scaling)"));
            ui.add(egui::Slider::new(&mut self.cfg.max_rows, 5..=30).text("maximum visible rows"));
            ui.checkbox(&mut self.cfg.show_icons, "Show app icons");
            ui.checkbox(&mut self.cfg.show_process, "Show app (process) names");
            ui.checkbox(&mut self.cfg.show_numbers, "Show 1–0 numbers for Alt+1 … Alt+0 quick switching");
            ui.horizontal(|ui| {
                ui.label("Initial order:");
                ui.radio_value(&mut self.cfg.default_sort, SortMode::Recent, "Most recently used");
                ui.radio_value(&mut self.cfg.default_sort, SortMode::Process, "By app");
                ui.radio_value(&mut self.cfg.default_sort, SortMode::Title, "By title");
            });
            hint(ui, "Press Alt+S in the switcher to cycle the order.");
        });
    }

    fn page_excluded(&mut self, ui: &mut egui::Ui) {
        ui.heading("Hidden apps");
        card(ui, |ui| {
            ui.label("Windows belonging to these apps never appear in the switcher. Enter one process name per line, e.g. Teams.exe.");
            hint(ui, "You can also right-click any row in the switcher and choose \"Hide … windows from this list\".");
            if ui.add(egui::TextEdit::multiline(&mut self.excluded_text).desired_rows(8).desired_width(320.0)).changed() {
                self.cfg.excluded = self.excluded_text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
            }
            let mut procs: Vec<String> = self.windows.iter().map(|(_, p)| format!("{p}.exe")).collect();
            procs.sort_by_key(|p| p.to_lowercase());
            procs.dedup_by_key(|p| p.to_lowercase());
            procs.retain(|p| !self.cfg.excluded.iter().any(|e| e.eq_ignore_ascii_case(p)));
            ui.horizontal(|ui| {
                ui.label("Add an app that's open now:");
                egui::ComboBox::from_id_salt("addproc").selected_text("choose…").show_ui(ui, |ui| {
                    for p in procs {
                        if ui.selectable_label(false, &p).clicked() {
                            self.cfg.excluded.push(p);
                            self.excluded_text = self.cfg.excluded.join("\n");
                        }
                    }
                });
            });
        });
    }

    fn page_shortcuts(&mut self, ui: &mut egui::Ui) {
        ui.heading("Keyboard shortcuts");
        let open = if self.cfg.hotkey_enabled { self.cfg.hotkey.label() } else { "(off)".into() };
        let rows: Vec<(String, &str)> = vec![
            (open, "Open the switcher (press again to move down)"),
            ("Alt+Tab".into(), "Open / cycle, release Alt to switch (if enabled)"),
            ("Ctrl+Alt+Tab".into(), "Open and keep open for searching (if Alt+Tab is enabled)"),
            ("Type".into(), "Filter windows"),
            ("Enter / click".into(), "Switch to the selected window"),
            ("↑ ↓, Tab / Shift+Tab".into(), "Move selection"),
            ("Ctrl+N / Ctrl+P, Alt+J / Alt+K".into(), "Move selection (Emacs / Vim style)"),
            ("Page Up / Page Down, Ctrl+Home / Ctrl+End".into(), "Jump through the list"),
            ("←/→, Home/End, Shift+arrows, Ctrl+A, Ctrl+Z…".into(), "Normal Windows text editing in the search box"),
            ("Alt+1 … Alt+9, Alt+0".into(), "Switch to item 1–10"),
            ("Ctrl+W, Alt+X, middle-click".into(), "Close the selected window"),
            ("Right-click".into(), "More actions: minimize, open file location, new instance, hide app"),
            ("Alt+S".into(), "Change the order: recent → app → title"),
            ("Ctrl+Backspace / Ctrl+U".into(), "Delete a word / clear the search"),
            ("Ctrl+V / Ctrl+C / Ctrl+X, right-click".into(), "Clipboard and the text box's context menu"),
            ("Ctrl+,  or  Alt+O  or  ⚙".into(), "Open these settings"),
            ("F1".into(), "Show this page"),
            ("Esc".into(), "Close the switcher"),
        ];
        card(ui, |ui| {
            egui::Grid::new("keys").num_columns(2).striped(true).spacing([24.0, 8.0]).show(ui, |ui| {
                for (k, v) in rows {
                    ui.label(RichText::new(k).monospace().strong());
                    ui.label(v);
                    ui.end_row();
                }
            });
        });
    }

    fn page_about(&mut self, ui: &mut egui::Ui) {
        ui.heading("About");
        card(ui, |ui| {
            ui.label(RichText::new(format!("switcherust, the Rust Switcher — version {}", env!("CARGO_PKG_VERSION"))).strong().size(16.0));
            ui.label("A fast, native Windows window switcher written in Rust, inspired by Switcheroo.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Settings file:");
                ui.label(RichText::new(config::path().display().to_string()).monospace());
            });
            ui.horizontal(|ui| {
                if ui.button("Open settings folder").clicked() {
                    let _ = std::fs::create_dir_all(config::dir());
                    sys::open_in_explorer(&config::dir(), false);
                }
                if ui.button("Reset all settings to defaults").clicked() {
                    self.cfg = Config::default();
                    self.excluded_text.clear();
                    self.tab_proc_text = self.cfg.tab_processes.join("\n");
                }
            });
            ui.add_space(6.0);
            ui.label("Inspired by:");
            ui.hyperlink_to("kvakulo/Switcheroo (original)", "https://github.com/kvakulo/Switcheroo");
            ui.hyperlink_to("elig0n/Switcheroo (Alt+number, sorting, Vim keys)", "https://github.com/elig0n/Switcheroo");
            ui.hyperlink_to("coezbek/Switcheroo (context menu, dark mode)", "https://github.com/coezbek/Switcheroo");
        });
    }
}
