# switcherust, the Rust Switcher

A fast, keyboard-driven window switcher for Windows, written in Rust.
Press a shortcut, type a few letters of any window's title (or app name, or even a browser tab), and press Enter.

switcherust is a ground-up rewrite inspired by [Switcheroo](https://github.com/kvakulo/Switcheroo) and its forks. It keeps the familiar workflow and adds speed, a discoverable settings window, theme support, a choice of documented matching algorithms, and browser-tab search.

![The switcher in dark mode](docs/screenshots/switcher-dark.png)

> Screenshots use made-up window titles. The switcher images are rendered off-screen by the app itself (`switcherust.exe --render-demo <dir>`).

---

## Features

### Fast by design
- **Native Win32 + GDI popup**: no UI framework, no runtime. The popup window, fonts and back-buffer are created once at startup and reused, so showing the switcher costs one `EnumWindows` pass and one paint.
- **Small resident footprint**: the tray process uses about 15 MB of RAM. The settings window is a **separate process** (`switcherust.exe --settings`), so its UI toolkit is never loaded while you're just switching.
- **Never blocked by a hung app**: process names and icons are cached. Uncached icons are fetched *after* the first paint with a 25 ms-bounded `SendMessageTimeout`.
- **Browser tabs on a background thread**: the popup never waits for them (see below).
- Release builds use fat LTO, `codegen-units = 1` and `panic = "abort"`.

### Search that fits how you type
![Fuzzy search: "vsc" finds Visual Studio Code](docs/screenshots/search-fuzzy-dark.png)

- **13 matching algorithms** to choose from, each documented *inside the app* with a description, how it scores, strengths and weaknesses, and live examples (see [Matching algorithms](#matching-algorithms)).
- **Multi-word search**: space-separated words match independently, in any order, against either the window title or the app name. `ed outl` finds an Outlook tab in Edge.
- **Highlighting** of the exact characters that matched, in your Windows accent color.
- Tweaks: smart case, accent folding (`cafe` → `Café`), search target (title / app / both), app-name weight, minimum score per algorithm, keep recency order, and per-algorithm parameters (fuzzy bonuses and gap penalty, Jaro-Winkler prefix scale, prefix-of-any-word).
- **A real Windows text box** for the query: caret movement, Shift/Ctrl selection, Ctrl+A, undo, clipboard, right-click menu, IME. Ctrl+Backspace deletes a word.

### Browser tab search (opt-in)
![Multi-word search across a window and a browser tab](docs/screenshots/search-words-tabs-light.png)

- Finds open **tabs** in Chrome, Edge, Brave, Vivaldi, Opera and Firefox (the list is editable), and switches straight to the tab.
- Uses Windows **UI Automation** to read each browser's tab strip on a background thread. The popup appears immediately with windows, and tabs are merged in when the scan finishes. The last scan is cached, so tabs are searchable instantly next time.
- The window's active tab is deduplicated: it is the window's own row.
- Settings has a **"Scan my browser windows now"** button that lists what was found and how long each window took.

### Settings you can actually find
![Settings: overview](docs/screenshots/settings-start.png)

The original Switcheroo's options were only reachable from the tray icon's right-click menu. switcherust makes them hard to miss:

- **First run** opens the settings window with a welcome page.
- **Launching the app again** while it's running opens settings.
- In the switcher: the **⚙ gear** button, **Ctrl+,** or **Alt+O**. **F1** opens the keyboard shortcut reference.
- **Tray icon**: left-click opens the switcher, right-click has *Settings…* (the default item), *Keyboard shortcuts…*, *Run when Windows starts* and *Exit*.
- A **startup notification** tells you the shortcut and how to reach settings (off automatically when started with Windows; can be turned off).
- If your shortcut is **already taken** by another app, you're told so, both in a notification and live in settings while you pick a new one.
- Changes **save automatically** and apply to the running switcher instantly.

![Settings: shortcut and startup](docs/screenshots/settings-activation.png)

### Follows your Windows theme
- Light and dark mode follow Windows automatically and switch live when you change the Windows theme. You can also force Light or Dark.
- Highlights use your **Windows accent color**.
- Dark-mode tray and context menus, a dark title bar, and Windows 11 rounded corners.

![The switcher in light mode](docs/screenshots/switcher-light.png)

### Everything else
- **Activation**: a configurable global shortcut (default **Alt+Space**) and/or an optional **Alt+Tab replacement** (hold Alt, Tab to cycle, release to switch; Ctrl+Alt+Tab keeps it open for typing).
- **Monitor choice**: open on the primary monitor (default), the monitor with the focused window, or the monitor under the mouse.
- **Alt+1 … Alt+0** quick-switch to the first ten results, with on-screen numbers.
- **Sorting**: most recently used (default), by app, or by title. **Alt+S** cycles it.
- **Row actions** (right-click): switch, close, minimize, copy title, open file location, start a new instance, hide this app from the list. Middle-click closes a window.
- **Hidden apps** list, editable in settings or from the right-click menu.
- Like the original, the window you're in is listed **last**, so Enter immediately returns to your previous window.
- Per-monitor DPI aware and sharp at any scaling.
- **Run when Windows starts** option.

---

## Matching algorithms

![Settings: search and matching](docs/screenshots/settings-matching.png)

Click any algorithm in **Settings → Search & matching** to read how it works and see example scores, calculated live with your current tweaks. **Try it on your open windows** ranks your real windows with any algorithm, and clicking a row compares all 13 algorithms on it.

| Algorithm | In one line |
|---|---|
| **Fuzzy subsequence (fzf-style)** *(default)* | Letters in order, word starts and consecutive runs score highest; the algorithm behind fzf and VS Code's Ctrl+P. |
| **Switcheroo classic** | The original's tiers: starts-with > contains > initials > any letters in order. |
| **Word prefixes / initials** | ReSharper-style: `vistco` → **Vi**sual **St**udio **Co**de, `hc` → **H**ip**C**hat. |
| **Substring (contains)** | The title must contain exactly what you typed. |
| **Prefix (starts with)** | The title (or any word in it) starts with what you typed. |
| **Levenshtein ratio** | Edit distance: insertions, deletions, substitutions. |
| **Damerau-Levenshtein ratio** | Levenshtein where swapping adjacent letters costs one edit. |
| **Jaro-Winkler** | Similarity for short strings, with a bonus for a shared prefix. |
| **Ratio (Indel / LCS)** | RapidFuzz / FuzzyWuzzy `ratio`. |
| **Partial ratio** | Best `ratio` against any same-length slice of the title. |
| **Token sort ratio** | Ignores word order. |
| **Token set ratio** | Ignores word order and extra words. |
| **Weighted ratio (WRatio)** | FuzzyWuzzy's blend of the above, scaled by length difference. |

All algorithms are implemented from scratch in [`src/matching.rs`](src/matching.rs), with unit tests (including RapidFuzz reference values).

---

## Keyboard shortcuts

| Keys | Action |
|---|---|
| **Alt+Space** *(configurable)* | Open the switcher (press again to move down) |
| **Alt+Tab** / **Shift+Alt+Tab** | Open / cycle; release Alt to switch *(if enabled)* |
| **Ctrl+Alt+Tab** | Open and keep open for searching *(if Alt+Tab is enabled)* |
| Type | Filter windows (and tabs) |
| **Enter** / click | Switch to the selected window |
| **↑ ↓**, **Tab / Shift+Tab** | Move the selection |
| **Ctrl+N / Ctrl+P**, **Alt+J / Alt+K** | Move the selection (Emacs / Vim style) |
| **Page Up / Page Down**, **Ctrl+Home / Ctrl+End** | Jump through the list |
| **Alt+1 … Alt+9, Alt+0** | Switch to item 1–10 |
| **Ctrl+W**, **Alt+X**, middle-click | Close the selected window |
| Right-click | More actions |
| **Alt+S** | Cycle the order: recent → app → title |
| **Ctrl+Backspace** / **Ctrl+U** | Delete a word / clear the search |
| **Ctrl+,**, **Alt+O**, ⚙ | Open settings |
| **F1** | Keyboard shortcut reference |
| **Esc** | Close the switcher |

---

## Install and build

Windows 10/11, x64 only.

1. Install Rust with the MSVC toolchain: `winget install Rustlang.Rustup`. This needs the Visual Studio C++ build tools and Windows SDK (Visual Studio Community or Build Tools with the *Desktop development with C++* workload).
2. Build:
   ```
   cargo build --release
   ```
3. Run `target\release\switcherust.exe`. It goes to the notification area, and on first run opens settings.

### Command-line options

| Option | Purpose |
|---|---|
| `--settings [--page=<name>]` | Open the settings window (pages: `start`, `activation`, `matching`, `tabs`, `appearance`, `excluded`, `shortcuts`, `about`). |
| `--autostart` | Used by the "Run when Windows starts" entry (suppresses the startup notification). |
| `--perflog` | Write show timings and activation events to `%LOCALAPPDATA%\Switcherust\perf.log`. |
| `--render-demo <dir>` | Render the README switcher screenshots off-screen with made-up windows. |

Settings are stored in `%APPDATA%\Switcherust\config.json`. Set the environment variable `SWITCHERUST_CONFIG_DIR` to use a different folder (handy for testing).

---

## Project layout

| File | What it does |
|---|---|
| `src/main.rs` | Entry point: switcher, settings or demo mode. |
| `src/app.rs` | Resident switcher: tray, hotkey, Alt+Tab hook, GDI-painted popup, native search box. |
| `src/winlist.rs` | Alt+Tab-eligible window enumeration (cloaked/tool/owned windows filtered, UWP apps resolved), icons, activation. |
| `src/matching.rs` | All 13 matching algorithms, word splitting, ranking, tests. |
| `src/docs.rs` | The in-app algorithm documentation. |
| `src/tabs.rs` | Browser-tab discovery and selection via UI Automation, on a worker thread. |
| `src/settings.rs` | Settings window (egui / eframe). |
| `src/config.rs` | Settings model and JSON persistence. |
| `src/sys.rs` | Theme and accent detection, registry, dark menus, inter-process messages. |
| `src/icon_art.rs`, `build.rs` | The app icon, drawn procedurally and embedded with the manifest at build time. |

---

## Acknowledgements

switcherust stands on the shoulders of these projects:

- **[Switcheroo](https://github.com/kvakulo/Switcheroo)** (kvakulo/Switcheroo): the original "type to switch" window switcher for Windows, and the source of the workflow, the Alt+Tab-eligibility rules, the "current window goes last" behavior and the classic matcher tiers.
- **[elig0n/Switcheroo](https://github.com/elig0n/Switcheroo)**: Alt+number quick-switching with on-screen numbers, sorting, Home/End/PgUp/PgDn and Vim-style navigation.
- **[coezbek/Switcheroo](https://github.com/coezbek/Switcheroo)**: the row context menu (open file location, new instance, copy title), middle-click close, dark mode, multi-monitor placement and performance work.
- **boisenme's Switcheroo fork** (credited in coezbek's FORKS.md) for the idea of switching to Chrome tabs.
- **[fzf](https://github.com/junegunn/fzf)** for the scoring model behind the fuzzy subsequence matcher.
- **[RapidFuzz](https://github.com/rapidfuzz/RapidFuzz)** and **[FuzzyWuzzy](https://github.com/seatgeek/fuzzywuzzy)** for the ratio / partial / token / WRatio definitions.
- **[egui / eframe](https://github.com/emilk/egui)** for the settings UI, and **[windows-rs](https://github.com/microsoft/windows-rs)** (`windows`, `windows-sys`) for the Win32 and UI Automation bindings. Also **serde**, **serde_json** and **embed-resource**.
