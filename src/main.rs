#![windows_subsystem = "windows"]

mod app;
mod config;
mod docs;
mod icon_art;
mod matching;
mod settings;
mod sys;
mod tabs;
mod winlist;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    if let Some(i) = args.iter().position(|a| a == "--render-demo") {
        app::render_demo(args.get(i + 1).map(String::as_str).unwrap_or("screenshots"));
    } else if has("--settings") {
        let page = args.iter().find_map(|a| a.strip_prefix("--page=")).map(str::to_string);
        settings::run(page, has("--welcome"));
    } else {
        app::run(has("--autostart"), has("--perflog"));
    }
}
