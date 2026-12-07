// GUI subsystem: no console window when launched by double-click.
// Tracing output still honors stderr redirection (files) from a shell.
#![windows_subsystem = "windows"]

mod app;
mod config;
mod fonts;
mod gpu;
mod group;
mod keyboard;
mod links;
mod pane;
mod pane_tree;
mod proc_cwd;
mod shell;
mod sidebar_icon;
mod single_instance;
mod ssh;
mod tab;
mod terminal;
mod terminal_keyboard;
mod terminal_render;
mod terminal_view;
mod theme;
mod vault;

// `rustix` is declared only to unify its `std` feature with rustix-openpty on
// Unix (see Cargo.toml); referencing it keeps Cargo's unused-dependency lint
// quiet without pulling the crate into the Windows build.
#[cfg(unix)]
use rustix as _;

#[cfg(target_os = "windows")]
pub mod win_util {
    use std::ffi::c_void;

    extern "system" {
        fn GetActiveWindow() -> *mut c_void;
        fn ReleaseCapture() -> i32;
        fn SendMessageA(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn ShowWindow(hwnd: *mut c_void, cmd_show: i32) -> i32;
        fn IsZoomed(hwnd: *mut c_void) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut std::ffi::c_void) -> i32;
        fn SetCapture(hwnd: *mut c_void) -> *mut c_void;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(hwnd: *mut c_void, attr: u32, val: *const u32, len: u32) -> i32;
    }

    /// Windows 11: request rounded window corners from DWM.
    pub fn set_rounded_corners() {
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWCP_ROUND: u32 = 2;
        unsafe {
            let hwnd = GetActiveWindow();
            if !hwnd.is_null() {
                let pref = DWMWCP_ROUND;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &pref,
                    std::mem::size_of::<u32>() as u32,
                );
            }
        }
    }

    const WM_NCLBUTTONDOWN: u32 = 0x00A1;
    const HTCAPTION: usize = 2;
    const SW_MINIMIZE: i32 = 6;
    const SW_MAXIMIZE: i32 = 3;
    const SW_RESTORE: i32 = 9;

    pub fn drag_active_window() {
        unsafe {
            let hwnd = GetActiveWindow();
            if !hwnd.is_null() {
                ReleaseCapture();
                SendMessageA(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
            }
        }
    }

    /// Capture the mouse onto the app window, so drags (scrollbar, text
    /// selection) keep receiving moves after the cursor leaves the window.
    pub fn capture_mouse() {
        unsafe {
            let hwnd = app_hwnd();
            if !hwnd.is_null() {
                SetCapture(hwnd);
            }
        }
    }

    /// Give the mouse back to the system.
    pub fn release_mouse() {
        unsafe {
            ReleaseCapture();
        }
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> *mut c_void;
    }

    /// Open a URL with the desktop's default handler.
    ///
    /// ShellExecuteW is used instead of `cmd /c start` on purpose: a URL is
    /// untrusted terminal output, and cmd.exe would parse `&` or quotes in it
    /// as additional commands.
    pub fn open_url(url: &str) {
        const SW_SHOWNORMAL: i32 = 1;
        let operation: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    /// The app's window handle: the active window of this thread, falling back
    /// to a title lookup (as `bring_to_front` does).
    fn app_hwnd() -> *mut c_void {
        unsafe {
            let hwnd = GetActiveWindow();
            if !hwnd.is_null() {
                return hwnd;
            }
            let title: Vec<u16> = "amux - Terminal Multiplexer"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            FindWindowW(std::ptr::null(), title.as_ptr())
        }
    }

    pub fn minimize_active_window() {
        unsafe {
            let hwnd = GetActiveWindow();
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
    }

    pub fn maximize_active_window() {
        unsafe {
            let hwnd = GetActiveWindow();
            if !hwnd.is_null() {
                if IsZoomed(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                } else {
                    ShowWindow(hwnd, SW_MAXIMIZE);
                }
            }
        }
    }

    pub fn close_active_window() {
        std::process::exit(0);
    }

    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
    }

    /// Restore and focus the main window (used by single-instance activation).
    pub fn bring_to_front() {
        const SW_RESTORE: i32 = 9;
        let title: Vec<u16> = "amux - Terminal Multiplexer"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if hwnd.is_null() {
                return;
            }
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }

    #[repr(C)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    pub fn get_window_position() -> Option<crate::config::WindowPosition> {
        unsafe {
            let hwnd = GetActiveWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if GetWindowRect(hwnd, &mut rect as *mut _ as *mut std::ffi::c_void) != 0 {
                Some(crate::config::WindowPosition {
                    x: rect.left as f64,
                    y: rect.top as f64,
                })
            } else {
                None
            }
        }
    }

    pub fn is_window_maximized() -> bool {
        unsafe {
            let hwnd = GetActiveWindow();
            if hwnd.is_null() {
                return false;
            }
            IsZoomed(hwnd) != 0
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub mod win_util {
    pub fn drag_active_window() {}
    pub fn capture_mouse() {}
    pub fn release_mouse() {}
    pub fn minimize_active_window() {}
    pub fn maximize_active_window() {}
    pub fn close_active_window() {
        std::process::exit(0);
    }
    pub fn get_window_position() -> Option<crate::config::WindowPosition> {
        None
    }
    pub fn is_window_maximized() -> bool {
        false
    }
    pub fn bring_to_front() {}

    /// Open a URL with the desktop's default handler.
    pub fn open_url(url: &str) {
        #[cfg(target_os = "macos")]
        let program = "open";
        #[cfg(not(target_os = "macos"))]
        let program = "xdg-open";
        let _ = std::process::Command::new(program).arg(url).spawn();
    }
}

use app::App;
use xilem::core::fork;
use xilem::view::{flex_col, label, flex_row, sized_box, zstack, task_raw, FlexExt, CrossAxisAlignment};
use xilem::style::Style;
use xilem::masonry::layout::Length;
use xilem::masonry::properties::Gap;
use xilem::{EventLoop, WidgetView, WindowOptions, Xilem};
use xilem::dpi::LogicalSize;
use xilem::masonry::peniko::Color;
use std::time::Duration;

/// Interval of one edge auto-scroll step while dragging a selection outside a
/// pane; also the resolution at which the drag's overshoot can be re-applied.
const AUTO_SCROLL_TICK: Duration = Duration::from_millis(30);

// ─── Interface chrome ───
//
// The widget tree paints with the active colour scheme's derived surfaces, the
// same struct the canvas draws its panels and selections from, so a theme
// switch cannot leave the activity bar behind. Because the view tree is rebuilt
// whenever the state changes, switching schemes repaints these too.
fn chrome() -> crate::theme::Chrome {
    crate::theme::chrome()
}

/// A hidden side bar paints its labels with nothing.
const TRANSPARENT: Color = Color::from_rgba8(0, 0, 0, 0);

/// One activity-bar icon.
///
/// `is_plus` marks the "new workspace" slot: it activates but has no workspace
/// behind it, so it gets no tooltip and no close action.
fn sidebar_item(idx: usize, text: String, is_active: bool, is_plus: bool) -> impl WidgetView<App> + use<> {
    use crate::sidebar_icon::{sidebar_icon, SidebarIconEvent};
    use xilem::core::MessageResult;

    let ch = chrome();
    // The active workspace's icon gets a filled chip surface with the primary
    // text colour, one step brighter than a tab's title background so the
    // current workspace still reads at a glance without the old accent tile.
    let bg = if is_active {
        ch.surface2
    } else {
        TRANSPARENT
    };
    let text_color = if is_active { ch.text } else { ch.surface1 };
    let l = label(text)
        .weight(if is_active {
            xilem::masonry::parley::style::FontWeight::BOLD
        } else {
            xilem::masonry::parley::style::FontWeight::NORMAL
        })
        .text_size(14.0)
        .color(text_color);

    sized_box(
        sidebar_icon(l, move |data: &mut App, event: SidebarIconEvent| match event {
            // Primary click: switch to this workspace (or add one).
            SidebarIconEvent::Activate => {
                // While the close confirmation is open it owns the click: the
                // click dismisses it instead of navigating behind the dialog.
                if data.pending_group_close.is_some() {
                    data.cancel_close_group();
                    return MessageResult::Action(());
                }
                if is_plus {
                    data.add_group();
                } else {
                    data.switch_group(idx);
                }
                MessageResult::Action(())
            }
            // Secondary click: ask before closing the workspace.
            SidebarIconEvent::Secondary => {
                if !is_plus {
                    data.request_close_group(idx);
                }
                MessageResult::Action(())
            }
            // Hover: show the workspace's title and the shell's live directory.
            SidebarIconEvent::Hover => {
                if !is_plus {
                    data.set_hover_group(Some(idx));
                }
                MessageResult::Action(())
            }
            SidebarIconEvent::Unhover => {
                if !is_plus {
                    data.clear_hover_group(idx);
                }
                MessageResult::Action(())
            }
        })
    )
    .fixed_width(Length::px(crate::terminal_render::SIDEBAR_ICON))
    .fixed_height(Length::px(crate::terminal_render::SIDEBAR_ICON))
    .background(bg)
    .padding(2.0)
}

/// Settings gear button — the first slot of the left activity bar.
/// Uses the colour emoji gear so it matches the other activity-bar icons.
fn settings_gear_item(state: &App) -> impl WidgetView<App> + use<> {
    let ch = chrome();
    let is_open = state.show_settings;
    let bg = if is_open {
        ch.surface2
    } else {
        TRANSPARENT
    };
    let fg = if is_open { ch.text } else { ch.surface1 };
    let l = label("⚙️")
        .weight(if is_open {
            xilem::masonry::parley::style::FontWeight::BOLD
        } else {
            xilem::masonry::parley::style::FontWeight::NORMAL
        })
        .text_size(14.0)
        .color(fg);

    sized_box(
        crate::terminal_keyboard::focusless_button(l, |data: &mut App| {
            data.toggle_settings();
        })
    )
    .fixed_width(Length::px(32.0))
    .fixed_height(Length::px(32.0))
    .background(bg)
    .padding(2.0)
}

/// Left sidebar - vertical group toolbar (VSCode-style activity bar)
fn sidebar(state: &App) -> impl WidgetView<App> + use<> {
    let ch = chrome();
    let mut items: Vec<_> = if state.show_sidebar {
        state.groups.iter().enumerate().map(|(idx, group)| {
            let is_active = idx == state.active_group_index;
            sidebar_item(idx, group.icon.clone(), is_active, false)
        }).collect()
    } else {
        Vec::new()
    };

    if state.show_sidebar {
        // Group Add button
        items.push(sidebar_item(999, "➕".to_string(), false, true));
    }

    let width = if state.show_sidebar {
        crate::terminal_render::SIDEBAR_WIDTH
    } else {
        0.0
    };

    sized_box(
        flex_col((
            settings_gear_item(state),
            flex_col(items)
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .flex(1.0),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
    )
    .fixed_width(Length::px(width))
    .background(if state.show_sidebar { ch.crust } else { TRANSPARENT })
    .padding(if state.show_sidebar {
        crate::terminal_render::SIDEBAR_PADDING
    } else {
        0.0
    })
}

/// Right sidebar - system monitor panel (toggled via Alt+Ctrl+B)
fn right_sidebar(state: &App) -> impl WidgetView<App> + use<> {
    let ch = chrome();
    let width = if state.show_right_sidebar { 120.0 } else { 0.0 };
    let text_color = if state.show_right_sidebar { ch.text } else { TRANSPARENT };
    let blue_color = if state.show_right_sidebar { ch.accent } else { TRANSPARENT };
    let surface1_color = if state.show_right_sidebar { ch.surface1 } else { TRANSPARENT };
    let spacer_height = if state.show_right_sidebar { 10.0 } else { 0.0 };

    let content = flex_col((
        label("Right Sidebar").weight(xilem::masonry::parley::style::FontWeight::BOLD).text_size(12.0).color(blue_color),
        sized_box(label("")).fixed_height(Length::px(spacer_height)),
        label("System Monitor").text_size(10.0).color(surface1_color),
        label("CPU: 12%").text_size(11.0).color(text_color),
        label("MEM: 42%").text_size(11.0).color(text_color),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start);

    sized_box(content)
        .fixed_width(Length::px(width))
        .background(if state.show_right_sidebar { ch.crust } else { TRANSPARENT })
        .padding(if state.show_right_sidebar { 10.0 } else { 0.0 })
}

fn tab_item(idx: usize, text: String, is_active: bool) -> impl WidgetView<App> + use<> {
    let ch = chrome();
    let bg_color = if is_active {
        ch.surface0
    } else {
        TRANSPARENT
    };
    let fg = if is_active {
        ch.text
    } else {
        ch.subtext
    };

    // Rounded index-card tab: pill-shaped card, active one filled.
    flex_row((
        crate::terminal_keyboard::focusless_button(label(text).text_size(12.0).color(fg), move |data: &mut App| {
            data.switch_tab(idx);
        })
        .padding(0.0),
        crate::terminal_keyboard::focusless_button(label("×").text_size(13.0).color(fg), move |data: &mut App| {
            data.remove_tab_at(idx);
        })
        .padding(0.0),
    ))
    .background(bg_color)
    .corner_radius(8.0)
    .padding(xilem::masonry::properties::Padding { left: 10.0, right: 6.0, top: 4.0, bottom: 4.0 })
}

/// Tab bar with active group's tabs
fn tab_bar(state: &App) -> impl WidgetView<App> + use<> {
    let ch = chrome();
    let mut items = Vec::new();
    if let Some(group) = state.groups.get(state.active_group_index) {
        for (idx, tab) in group.tabs.iter().enumerate() {
            let active_pane_id = tab.active_pane_id;
            let pane_title = if let Some((pane, _)) = tab.pane_tree.find(active_pane_id) {
                pane.terminal.title().unwrap_or_else(|| "Terminal".to_string())
            } else {
                "Terminal".to_string()
            };

            let displayed_title = if pane_title.chars().count() > 20 {
                let truncated: String = pane_title.chars().take(17).collect();
                format!("{}...", truncated)
            } else {
                pane_title
            };

            let pane_count = tab.pane_tree.pane_count();
            let label_text = if pane_count > 1 {
                format!(" {} [{}] ", displayed_title, pane_count)
            } else {
                format!(" {} ", displayed_title)
            };
            let is_active = idx == group.active_tab_index;
            items.push(tab_item(idx, label_text, is_active));
        }
    }

    let add_tab_btn = crate::terminal_keyboard::focusless_button(label("➕"), |data: &mut App| {
        data.add_tab();
    });

    let prefix_indicator = if state.prefix_mode {
        label(" [PREFIX] ").weight(xilem::masonry::parley::style::FontWeight::BOLD)
    } else {
        label("")
    };

    sized_box(
        flex_row((
            flex_row(items),
            add_tab_btn,
            prefix_indicator,
        ))
        .cross_axis_alignment(CrossAxisAlignment::Center),
    )
    // Fixed so the activity-bar tooltip (painted by the canvas) can be placed
    // at the hovered icon's height: the canvas starts this far below the
    // window top.
    .fixed_height(Length::px(crate::terminal_render::TAB_BAR_HEIGHT))
    .background(ch.mantle)
    .padding(1.0)
}



/// Main application layout
fn app_logic(data: &mut App) -> impl WidgetView<App> + use<> {
    // UI tick: while a selection drag holds the pointer outside a pane the view
    // keeps scrolling, and while the activity-bar tooltip is up it needs to be
    // checked for its auto-hide deadline. The loop only wakes the UI when one
    // of those is active.
    let auto_scroll_flag = data.auto_scroll_active.clone();
    let tooltip_flag = data.tooltip_active.clone();

    // Redraw trigger task to handle event-driven redraws
    let _redraw_trigger = task_raw(
        move |proxy, state: &mut App| {
            state.register_redraw_proxy(proxy.clone());
            #[cfg(target_os = "windows")]
            win_util::set_rounded_corners();
            // The build closure is `Fn`, so hand a fresh clone to each future.
            let auto_scroll_flag = auto_scroll_flag.clone();
            let tooltip_flag = tooltip_flag.clone();
            async move {
                loop {
                    tokio::time::sleep(AUTO_SCROLL_TICK).await;
                    if !auto_scroll_flag.load(std::sync::atomic::Ordering::Relaxed)
                        && !tooltip_flag.load(std::sync::atomic::Ordering::Relaxed)
                    {
                        continue;
                    }
                    let _ = proxy.message(());
                }
            }
        },
        |state: &mut App, ()| {
            // println!("DEBUG: task_raw event callback received message!");
            state.apply_auto_scroll();
            state.expire_hover_tooltip();
            if state.check_and_clear_redraw() {
                state.redraw_counter += 1;
                // println!("DEBUG: task_raw check_and_clear_redraw was TRUE! redraw_counter updated");
            }
            state.poll_single_instance();
            state.reap_exited_panes();
            state.apply_pending_resizes();
            // Keep the activity-bar tooltip's path current while it is shown.
            state.refresh_hover_tooltip();
            if !state.running {
                // masonry_winit only checks its exit flag after window events,
                // but this callback runs on the user-event path, so the flag
                // would never be acted on. Save config and exit directly.
                state.window_maximized = win_util::is_window_maximized();
                let pos = win_util::get_window_position();
                state.save_config(pos);
                state.shutdown_single();
                std::process::exit(0);
            }
        },
    );

    let terminal_area = terminal_view::terminal_canvas_view(data.redraw_counter);
    let keyboard_capture = crate::terminal_keyboard::terminal_keyboard_view(|state: &mut App, action: crate::terminal_keyboard::TerminalAction| {
        match action {
            crate::terminal_keyboard::TerminalAction::Key(key_action) => {
                // println!("DEBUG: Key received: key='{}', ctrl={}, alt={}, shift={}", key_action.key, key_action.ctrl, key_action.alt, key_action.shift);
                if !key_action.key.is_empty() {
                    state.handle_raw_key_event(&key_action.key, key_action.ctrl, key_action.alt, key_action.shift);
                    true
                } else {
                    false
                }
            }
            crate::terminal_keyboard::TerminalAction::Scroll { delta_lines, x, y, shift, alt, ctrl } => {
                state.handle_scroll(delta_lines, x, y, shift, alt, ctrl);
                true
            }
            crate::terminal_keyboard::TerminalAction::MouseDown { x, y, button, shift, alt, ctrl } => {
                state.handle_mouse_down(x, y, button, shift, alt, ctrl);
                true
            }
            crate::terminal_keyboard::TerminalAction::MouseMove { x, y, is_dragging, shift, alt, ctrl } => {
                // Reports whether anything visible changed: a move that only
                // shifts the pointer over blank terminal space must not ask for
                // a repaint, or the whole grid is re-rendered per move event.
                state.handle_mouse_move(x, y, is_dragging, shift, alt, ctrl)
            }
            crate::terminal_keyboard::TerminalAction::MouseUp { x, y, button, shift, alt, ctrl } => {
                state.handle_mouse_up(x, y, button, shift, alt, ctrl);
                true
            }
            crate::terminal_keyboard::TerminalAction::Cancel => {
                state.cancel_drag();
                true
            }
            crate::terminal_keyboard::TerminalAction::RequestFocus => {
                // Handled by the terminal's parent widget; if it ever reaches
                // the app there is nothing to do.
                false
            }
            crate::terminal_keyboard::TerminalAction::TextCommit(text) => {
                // While the SSH host form is modal, a Chinese (or otherwise
                // composed) IME commit edits the focused field instead of the
                // terminal. `text` is empty for a cancelled composition.
                if state.show_ssh
                    && state.ssh_mode
                        == crate::terminal_render::SshMode::HostForm
                    && !text.is_empty()
                {
                    state.ssh_form_insert(&text);
                } else if let Some(pane) = state.active_pane_mut() {
                    let _ = pane.terminal.write_input(text.as_bytes());
                }
                true
            }
            crate::terminal_keyboard::TerminalAction::Paste(text) => {
                // Masonry turns Ctrl+V into ClipboardPaste instead of a key
                // event, so this is the only place a paste can be handled.
                if state.show_ssh {
                    match state.ssh_mode {
                        crate::terminal_render::SshMode::HostForm => {
                            state.ssh_form_insert(&text);
                        }
                        crate::terminal_render::SshMode::Browse
                        | crate::terminal_render::SshMode::Password
                        | crate::terminal_render::SshMode::Unlock => {
                            state.ssh_input_push_text(&text);
                        }
                        crate::terminal_render::SshMode::KeyPicker => {}
                    }
                } else if state.show_settings
                    || state.show_command
                    || state.show_command_help
                    || state.show_command_version
                    || state.pending_group_close.is_some()
                {
                    // Another modal overlay owns the keyboard: a paste must not
                    // leak into the shell behind it.
                } else if let Some(pane) = state.active_pane_mut() {
                    let _ = pane.terminal.paste_text(&text);
                    state.status_message = "Pasted text".to_string();
                    state.redraw_counter += 1;
                }
                true
            }
        }
    });

    // Main content area (right side)
    let content = flex_col((
        tab_bar(data),
        zstack((
            terminal_area,
            keyboard_capture,
        )).flex(1.0),
    )).cross_axis_alignment(CrossAxisAlignment::Stretch).prop(Gap::ZERO);

    // Root layout: sidebar | content | right_sidebar
    let main_view = flex_row((
        sidebar(data),
        content.flex(1.0),
        right_sidebar(data),
    )).cross_axis_alignment(CrossAxisAlignment::Stretch).prop(Gap::ZERO);

    fork(main_view, Some(_redraw_trigger))
}

fn main() {
    // Silence verbose framework debug logs by defaulting to "info" level
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,icu_provider=error")),
        )
        .try_init();

    if app::__debug_enabled() {
        log::info!("AMUX_DEBUG_LOG: appending to {:?}", app::__debug_log_path());
        let _ = std::fs::remove_file(app::__debug_log_path());
    }

    let cfg = config::Config::load();
    log::info!("Loaded config from {:?}", config::Config::path());
    log::info!("  font_size: {}, window: {}x{}", cfg.font_size, cfg.window.width, cfg.window.height);

    // CLI: `amux <path>` starts shells in the given directory.
    let mut working_dir: Option<std::path::PathBuf> = None;
    let mut raw_path: Option<std::ffi::OsString> = None;
    {
        use std::ffi::OsString;
        let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
        if let Some(first) = raw.first() {
            let shown = first.to_string_lossy().into_owned();
            if shown == "-h" || shown == "--help" {
                eprintln!(
                    "Usage: amux [path]\n  \
                     path   directory to open the terminal in\n  \
                     With single_instance=true in config.toml, a second `amux`\n  \
                     forwards its path to the running window as a new tab and exits."
                );
                return;
            }
            let path = std::path::PathBuf::from(first);
            let abs = if path.is_absolute() {
                path.clone()
            } else {
                std::env::current_dir().map(|c| c.join(&path)).unwrap_or(path.clone())
            };
            if !abs.is_dir() {
                eprintln!("amux: not a directory: {shown}");
                std::process::exit(1);
            }
            working_dir = Some(abs);
            raw_path = Some(first.clone());
        }
    }

    // Single-instance mode: first instance serves IPC; later ones forward and exit.
    let mut single_server = None;
    if cfg.single_instance {
        if let Some(srv) = single_instance::start_first_instance() {
            single_server = Some(srv);
        } else if single_instance::forward_to_running(raw_path.as_deref()) {
            return;
        }
        // Forwarding failed (stale discovery): fall through and open our own window.
    }

    // A display driver that only supports some of wgpu's backends can abort
    // the process while Xilem initialises its renderer, so pick a working
    // backend first (must happen before `Xilem::new_simple`). The config's
    // `wgpu_backend` pins one; `auto` probes the driver.
    gpu::select_backend(&cfg.wgpu_backend);

    let mut app_state = App::new(cfg.clone(), working_dir);
    if let Some(srv) = single_server {
        app_state.set_single_server(srv);
    }

    let mut win_opts = WindowOptions::new("amux - Terminal Multiplexer")
        .with_initial_inner_size(LogicalSize::new(cfg.window.width, cfg.window.height))
        .with_decorations(true)
        .on_close(|state: &mut App| {
            state.window_maximized = win_util::is_window_maximized();
            let pos = win_util::get_window_position();
            state.save_config(pos);
        });

    if let Some(pos) = &cfg.window.position {
        use xilem::dpi::LogicalPosition;
        win_opts = win_opts.with_initial_position(LogicalPosition::new(pos.x, pos.y));
    }

    const ICON_RGBA32: &[u8] = include_bytes!("../assets/icon_rgba32.bin");
    if let Ok(icon) = xilem::winit::window::Icon::from_rgba(ICON_RGBA32.to_vec(), 32, 32) {
        win_opts = win_opts.with_initial_window_icon(Some(icon));
    }

    let app = Xilem::new_simple(app_state, app_logic, win_opts);

    app.run_in(EventLoop::with_user_event()).unwrap();
}
