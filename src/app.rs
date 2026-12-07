use crate::config::Config;
use crate::group::TerminalGroup;
use crate::pane::Pane;
use crate::pane_tree::{PaneId, SplitDirection};
use crate::terminal::TerminalConfig;
use xilem::AppState;
use copypasta::{ClipboardContext, ClipboardProvider};

/// Global application state
pub struct App {
    /// Terminal groups (shown in left sidebar)
    pub groups: Vec<TerminalGroup>,
    /// Active group index
    pub active_group_index: usize,
    /// Global ID counter for panes
    pub next_pane_id: PaneId,
    /// Global ID counter for groups
    pub next_group_id: usize,
    /// Terminal configuration
    pub terminal_config: TerminalConfig,
    /// Whether we're in prefix mode (waiting for a command after Ctrl+B)
    pub prefix_mode: bool,
    /// Status message
    pub status_message: String,
    /// Keep running flag
    pub running: bool,
    /// Redraw counter - incremented to force view rebuilds
    pub redraw_counter: u64,
    /// Pending resizes (pane_id, cols, rows)
    pub pending_resizes: Vec<(PaneId, u16, u16)>,
    /// Last captured key info for debugging
    pub last_key_info: String,
    /// Redraw proxy to wake up the event loop directly
    pub redraw_proxy: Option<xilem::core::MessageProxy<()>>,
    /// Last layout of panes (cached for mouse hit testing)
    pub last_pane_layouts: Vec<(PaneId, crate::pane_tree::Rect)>,
    /// Sidebar visibility
    pub show_sidebar: bool,
    /// Right sidebar visibility
    pub show_right_sidebar: bool,
    /// Current mouse hover coordinates relative to the terminal view
    pub hover_pos: Option<(f64, f64)>,
    /// Link under the pointer while Ctrl is held. Painted underlined until the
    /// pointer leaves it or Ctrl is released; Ctrl+Click opens it.
    pub hover_link: Option<HoverLink>,
    /// Pane/row/cell last queried for a link, so moving inside one cell does
    /// not re-read the terminal.
    hover_link_cell: Option<(PaneId, i32, usize)>,
    /// Monospace font cell width measured during rendering
    pub cell_w: f64,
    /// Monospace font cell height measured during rendering
    pub cell_h: f64,
    /// Font size in points
    pub font_size: f64,
    /// Config reference (for saving on exit)
    pub user_config: Config,
    /// Current window inner size (updated on each render)
    pub window_size: (f64, f64),
    /// Whether the window is currently maximized
    pub window_maximized: bool,
    /// System clipboard interface
    pub clipboard: Option<ClipboardContext>,
    /// Timestamp of last mouse click (for multi-click detection)
    last_click_time: std::time::Instant,
    /// Pane ID of last click (resets click count on different pane)
    last_click_pane_id: usize,
    /// Current click count (1=click, 2=double-click, 3=triple-click)
    click_count: usize,
    /// Button held during a mouse-reporting drag (adapter btn_id), for motion reports
    mouse_down_btn: Option<u8>,
    /// Single-instance IPC server (first instance only)
    pub single_server: Option<std::sync::Arc<crate::single_instance::ServerState>>,
    /// Whether the system settings overlay is open
    pub show_settings: bool,
    /// Which page of the settings overlay is open
    pub settings_page: crate::terminal_render::SettingsPage,
    /// Scroll offset (in rows) of the picker on the current settings page
    pub picker_scroll: usize,
    /// Row the keyboard selection rests on, once a picker has been painted and
    /// therefore knows which entry is in use
    pub picker_cursor: Option<usize>,
    /// Pickable monospace families, discovered the first time the font page opens
    pub font_choices: Vec<crate::fonts::FontChoice>,
    /// Terminal font in use, mirrored from [`crate::fonts`]
    pub font_name: String,
    /// Colour scheme in use, mirrored from [`crate::theme`]
    pub theme_name: String,
    /// Shell id in use for fresh panes, mirrored from [`crate::shell::Shell`]
    pub shell_id: String,
    /// Hit rects of the settings overlay controls (rebuilt on every frame)
    pub settings_items: Vec<(crate::terminal_render::SettingsAction, crate::pane_tree::Rect)>,
    /// Bounds of the settings overlay panel (None while closed)
    pub settings_panel: Option<crate::pane_tree::Rect>,
    /// Scrollbars of every pane for the current frame (hit testing)
    pub scrollbars: Vec<crate::terminal_render::ScrollbarGeometry>,
    /// Active scrollbar thumb drag: pane plus pointer-to-thumb-centre offset
    scrollbar_drag: Option<ScrollbarDrag>,
    /// Splitter drag in progress: which split is being resized and the ratio it
    /// had when the drag started.
    split_drag: Option<SplitDrag>,
    /// Splitter handles of the active tab, rebuilt every frame by the renderer
    /// and hit-tested by the mouse handlers.
    pub splitters: Vec<crate::pane_tree::SplitterGeometry>,
    /// Edge auto-scroll while a selection drag holds the pointer outside a pane
    auto_scroll: Option<AutoScroll>,
    /// Cell a selection drag currently ends in. A move that lands on the same
    /// cell cannot change the picture, so it needs no repaint.
    drag_selection_focus: Option<(i32, usize)>,
    /// Mirrors `auto_scroll.is_some()` so the UI timer only wakes the loop
    /// when scrolling is actually needed.
    pub auto_scroll_active: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Group whose close confirmation dialog is open (right click on its
    /// activity-bar icon). Modal: it swallows clicks and keys while set.
    pub pending_group_close: Option<usize>,
    /// Hit rects of the close-confirmation buttons (rebuilt every frame).
    pub confirm_items: Vec<(crate::terminal_render::ConfirmAction, crate::pane_tree::Rect)>,
    /// Activity-bar tooltip contents (None when no icon is hovered).
    pub hover_tooltip: Option<GroupTooltip>,
    /// When the tooltip was first shown; drives [`TOOLTIP_TIMEOUT`].
    tooltip_shown_at: Option<std::time::Instant>,
    /// Mirrors `hover_tooltip.is_some()` so the UI timer wakes the loop to
    /// expire the tooltip without waking it the rest of the time.
    pub tooltip_active: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Whether the `/` command palette overlay is open.
    pub show_command: bool,
    /// What has been typed after the leading `/` in the command palette.
    pub command_input: String,
    /// Command row the keyboard cursor rests on.
    pub command_cursor: usize,
    /// Set when Esc dismissed the palette on this prompt line, so the next `/`
    /// is typed into the shell instead of reopening it (a path like
    /// `/usr/bin/env` must stay typeable).
    pub command_dismissed: bool,
    /// Hit rects of the command-palette rows (rebuilt every frame).
    pub command_items: Vec<(crate::terminal_render::CommandAction, crate::pane_tree::Rect)>,
    /// Help text panel for the `/help` command, when open.
    pub show_command_help: bool,
    /// Version panel for the `/version` command, when open.
    pub show_command_version: bool,
    /// SSH host tree, loaded from `ssh.toml` at startup.
    pub ssh_store: crate::ssh::SshStore,
    /// Session key for the credential vault (None while locked).
    pub ssh_key: Option<crate::vault::VaultKey>,
    /// Whether the SSH manager overlay is open.
    pub show_ssh: bool,
    /// Which sub-screen the SSH manager shows.
    pub ssh_mode: crate::terminal_render::SshMode,
    /// Filter text (Browse) or a secret form's input.
    pub ssh_input: String,
    /// The host form (new or edit).
    pub ssh_form: crate::ssh::HostForm,
    /// Private key candidates listed by the key picker.
    pub ssh_keys: Vec<String>,
    /// Row of the key picker (0 = "no explicit key").
    pub ssh_key_cursor: usize,
    /// Field rows of the host form painted last frame, for click hit-testing.
    pub ssh_form_items: Vec<(usize, crate::pane_tree::Rect)>,
    /// Rows of the key picker painted last frame, for click hit-testing.
    pub ssh_key_items: Vec<(usize, crate::pane_tree::Rect)>,
    /// Row the keyboard cursor rests on, an index into the visible hosts.
    pub ssh_cursor: usize,
    /// First visible row when the tree is longer than the panel.
    pub ssh_scroll: usize,
    /// Host rows painted last frame, for mouse hit-testing.
    pub ssh_items: Vec<(String, crate::pane_tree::Rect)>,
    /// Host scheduled for deletion (a second Ctrl+D confirms).
    pub ssh_delete_pending: Option<String>,
    /// Work to resume once the vault unlocks.
    pub ssh_pending: Option<PendingSsh>,
    /// Host a Password form is editing.
    pub ssh_target: Option<String>,
    /// Last error, shown inside the overlay.
    pub ssh_error: Option<String>,
}

/// Work queued behind the vault unlock screen.
#[derive(Clone, Debug)]
pub enum PendingSsh {
    /// Connect to this host as soon as the vault is open.
    Connect(String),
    /// Ask for this host's password as soon as the vault is open.
    SavePassword(String),
}

/// What the activity-bar tooltip shows for one workspace.
#[derive(Clone, Debug)]
pub struct GroupTooltip {
    /// Index of the hovering icon in `App::groups`.
    pub group_index: usize,
    /// Workspace (group) name.
    pub name: String,
    /// Terminal title of the workspace's active pane, when it sets one.
    pub title: Option<String>,
    /// Live working directory of that pane's shell.
    pub cwd: Option<String>,
}

/// How long the activity-bar tooltip stays up before hiding itself.
///
/// Hover already reports the pointer leaving, but that event can be missed (a
/// captured pointer, the window losing focus); the timeout is the safety net
/// that keeps a stale tooltip from sitting on top of the terminal forever.
const TOOLTIP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// A link the pointer hovers with Ctrl held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverLink {
    /// Pane the link lives in.
    pub pane_id: PaneId,
    /// Viewport row of the link.
    pub row: i32,
    /// First terminal column of the link.
    pub start_col: usize,
    /// Last terminal column of the link (inclusive).
    pub end_col: usize,
    /// Target Ctrl+Click opens.
    pub url: String,
}

/// In-flight scrollbar drag.
///
/// The geometry is snapshotted at grab time: the engine's `scrollbar()` call is
/// expensive for pinned viewports, so re-reading it on every mouse move would
/// make the drag stutter.
#[derive(Clone, Copy)]
struct ScrollbarDrag {
    pane_id: PaneId,
    /// Pointer y (client space) when the drag started.
    start_y: f64,
    /// Thumb travel available, in pixels.
    movable: f64,
    /// Scrollable rows above the viewport.
    max_scroll: f64,
    /// Engine offset when the drag started (0 = oldest row).
    base_offset: f64,
    /// Last target handed to the engine; keeps sub-row steps from being lost.
    applied: f64,
}

/// In-flight splitter drag: the split being resized and its starting ratio.
#[derive(Clone, Copy)]
struct SplitDrag {
    split: crate::pane_tree::SplitId,
    /// Tab (in the active workspace) whose pane tree holds the split. The
    /// splitter belongs to the tab the drag started in, so a mid-drag tab
    /// switch keeps resizing it.
    tab_index: usize,
    /// Axis the divider travels along.
    direction: SplitDirection,
    /// Length available to the split along that axis, in pixels.
    total: f64,
    /// Pointer position (client space) when the drag started, and the ratio the
    /// split had then: the divider follows the pointer's travel, so grabbing the
    /// handle off its centre does not jump it.
    start_x: f64,
    start_y: f64,
    start_ratio: f64,
}

/// Edge auto-scroll driven by a selection drag past a pane's row bounds.
#[derive(Clone, Copy)]
struct AutoScroll {
    pane_id: PaneId,
    /// Rows per tick; positive scrolls into history, like `scroll_viewport`.
    step: i32,
}

impl AppState for App {
    fn keep_running(&self) -> bool {
        self.running
    }
}

/// Where `AMUX_DEBUG_LOG` output goes. Windows release builds run without a
/// console, so both platforms append to a file instead of stdout.
pub(crate) fn __debug_log_path() -> std::path::PathBuf {
    #[cfg(target_os = "windows")]
    {
        // G:\temp is the cargo target sibling of the project on the build
        // machine and may not exist yet; the write is not fatal either way.
        std::path::PathBuf::from("G:\\temp\\amux_debug.txt")
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::temp_dir().join("amux_debug.txt")
    }
}

/// Whether `AMUX_DEBUG_LOG` was set at startup.
pub(crate) fn __debug_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("AMUX_DEBUG_LOG").is_some())
}

/// Append a line to the debug log. Off unless `AMUX_DEBUG_LOG` is set.
pub(crate) fn __debug_log(msg: &str) {
    if !__debug_enabled() {
        return;
    }
    let path = __debug_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(f, "{}", msg);
    }
}

impl App {
    pub fn new(cfg: Config, working_dir: Option<std::path::PathBuf>) -> Self {
        let mut config = TerminalConfig::default();
        config.working_dir = working_dir;
        config.shell = crate::shell::Shell::normalized(&cfg.shell);
        let shell_id = config.shell.id().to_string();

        // The renderer and the widget tree read the style globals, so the config
        // has to land there before the first frame — and the panes created
        // afterwards inherit them.
        crate::fonts::set_active(&cfg.font);
        let theme = crate::theme::set_active(&cfg.theme);

        // Create first group with one tab and one pane
        let group = TerminalGroup::new(1, 1, &config);

        Self {
            groups: vec![group],
            active_group_index: 0,
            next_pane_id: 2,   // pane 1 already used
            next_group_id: 2,  // group 1 already used
            terminal_config: config,
            prefix_mode: false,
            status_message: "Ready - Shortcuts active".to_string(),
            running: true,
            redraw_counter: 0,
            pending_resizes: Vec::new(),
            last_key_info: "None".to_string(),
            redraw_proxy: None,
            last_pane_layouts: Vec::new(),
            show_sidebar: true,
            show_right_sidebar: false,
            hover_pos: None,
            hover_link: None,
            hover_link_cell: None,
            font_size: cfg.font_size,
            user_config: cfg,
            window_size: (0.0, 0.0),
            window_maximized: false,
            cell_w: 10.0,
            cell_h: 20.0,
            clipboard: ClipboardContext::new().ok(),
            last_click_time: std::time::Instant::now(),
            last_click_pane_id: 0,
            click_count: 0,
            mouse_down_btn: None,
            single_server: None,
            show_settings: false,
            settings_page: crate::terminal_render::SettingsPage::Main,
            picker_scroll: 0,
            picker_cursor: None,
            font_choices: Vec::new(),
            font_name: crate::fonts::active(),
            theme_name: theme.name.to_string(),
            shell_id,
            settings_items: Vec::new(),
            settings_panel: None,
            scrollbars: Vec::new(),
            scrollbar_drag: None,
            split_drag: None,
            splitters: Vec::new(),
            auto_scroll: None,
            drag_selection_focus: None,
            auto_scroll_active: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_group_close: None,
            confirm_items: Vec::new(),
            hover_tooltip: None,
            tooltip_shown_at: None,
            tooltip_active: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            show_command: false,
            command_input: String::new(),
            command_cursor: 0,
            command_dismissed: false,
            command_items: Vec::new(),
            show_command_help: false,
            show_command_version: false,
            ssh_store: crate::ssh::SshStore::load(),
            ssh_key: None,
            show_ssh: false,
            ssh_mode: crate::terminal_render::SshMode::Browse,
            ssh_input: String::new(),
            ssh_form: crate::ssh::HostForm::new_host(),
            ssh_keys: Vec::new(),
            ssh_key_cursor: 0,
            ssh_form_items: Vec::new(),
            ssh_key_items: Vec::new(),
            ssh_cursor: 0,
            ssh_scroll: 0,
            ssh_items: Vec::new(),
            ssh_delete_pending: None,
            ssh_pending: None,
            ssh_target: None,
            ssh_error: None,
        }
    }

    pub fn set_single_server(&mut self, server: std::sync::Arc<crate::single_instance::ServerState>) {
        if let Some(proxy) = &self.redraw_proxy {
            server.set_proxy(proxy.clone());
        }
        self.single_server = Some(server);
    }

    /// Wake the event loop so a redraw (or an exit request) is handled promptly.
    pub fn wake(&self) {
        if let Some(proxy) = &self.redraw_proxy {
            let _ = proxy.message(());
        }
    }

    // ─── System settings overlay ───

    /// Open or close the settings overlay (the gear button, Ctrl+, Esc).
    pub fn toggle_settings(&mut self) {
        self.show_settings = !self.show_settings;
        if self.show_settings {
            // Overlays are exclusive: the palette would swallow the panel's keys.
            self.show_command = false;
            self.show_command_help = false;
            self.show_command_version = false;
            self.show_ssh = false;
        }
        self.status_message = if self.show_settings {
            "Settings".to_string()
        } else {
            "Settings closed".to_string()
        };
        self.redraw_counter += 1;
        self.wake();
    }

    /// Close the command palette if it is open.
    pub fn close_command(&mut self) {
        if self.show_command {
            self.show_command = false;
            self.command_input.clear();
            self.command_cursor = 0;
            // The user wants the prompt, not the palette: keep `/` literal
            // until this line is typed into.
            self.command_dismissed = true;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Open the command palette with an empty query.
    pub fn open_command(&mut self) {
        // The modal overlays are exclusive: the settings panel would otherwise
        // swallow the palette's keys.
        self.show_settings = false;
        self.set_tooltip(None);
        self.show_command = true;
        self.command_input.clear();
        self.command_cursor = 0;
        self.command_dismissed = false;
        self.show_ssh = false;
        self.status_message = "命令面板 · Esc 关闭".to_string();
        self.redraw_counter += 1;
        self.wake();
    }

    /// Append a character to the palette query.
    pub fn command_push(&mut self, ch: char) {
        if self.command_input.chars().count() >= 120 {
            return;
        }
        self.command_input.push(ch);
        // A new query picks a fresh row to run.
        self.command_cursor = 0;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Remove the last character of the palette query.
    pub fn command_backspace(&mut self) {
        if self.command_input.pop().is_some() {
            self.command_cursor = 0;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Move the palette selection by `delta` rows.
    pub fn move_command_cursor(&mut self, delta: i32) {
        let len = crate::terminal_render::command_matches(&self.command_input).len();
        if len == 0 {
            return;
        }
        let next = (self.command_cursor as i32 + delta).clamp(0, len as i32 - 1) as usize;
        if self.command_cursor != next {
            self.command_cursor = next;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Run the palette row the cursor rests on.
    pub fn run_selected_command(&mut self) {
        let matches = crate::terminal_render::command_matches(&self.command_input);
        let Some(entry) = matches.get(self.command_cursor) else {
            let unknown = self.command_input.trim().to_string();
            self.status_message = format!("未知命令: /{unknown}");
            self.redraw_counter += 1;
            self.wake();
            return;
        };
        let action = entry.action;
        let args = crate::terminal_render::command_args(&self.command_input).to_string();
        self.run_command(action, &args);
    }

    /// Execute one built-in slash command.
    pub fn run_command(&mut self, action: crate::terminal_render::CommandAction, args: &str) {
        use crate::terminal_render::CommandAction;
        // The palette closes before the command runs; `/help` and `/version`
        // then raise their own panel.
        self.show_command = false;
        self.command_input.clear();
        self.command_cursor = 0;
        match action {
            CommandAction::Help => {
                self.show_command_help = true;
                self.status_message = "/help".to_string();
            }
            CommandAction::Version => {
                self.show_command_version = true;
                self.status_message = format!("/version {}", env!("CARGO_PKG_VERSION"));
            }
            CommandAction::Ssh => {
                let target = args.trim();
                if target.is_empty() {
                    // Bare `/ssh` opens the saved-host manager.
                    self.open_ssh();
                } else if self.ssh_store.host(target).is_some() {
                    // A saved host path connects with its stored settings.
                    self.connect_ssh(target);
                } else {
                    // An ad-hoc `user@host[:port]` goes straight to ssh.
                    let (user, host, port) = crate::ssh::parse_target(target);
                    let mut argv = vec!["ssh".to_string()];
                    if port != 0 {
                        argv.push("-p".to_string());
                        argv.push(port.to_string());
                    }
                    if !user.is_empty() {
                        argv.push("-l".to_string());
                        argv.push(user);
                    }
                    argv.push(host);
                    let mut config = self.new_shell_config();
                    config.command = Some(argv);
                    self.add_tab_with_config(config);
                    self.status_message = format!("/ssh {target}");
                }
            }
            CommandAction::New => {
                self.add_tab();
                self.status_message = "/new".to_string();
            }
        }
        self.redraw_counter += 1;
        self.wake();
    }

    /// Close the `/help` / `/version` panel if one is open; report whether it was.
    pub fn close_command_info(&mut self) -> bool {
        if self.show_command_help || self.show_command_version {
            self.show_command_help = false;
            self.show_command_version = false;
            self.redraw_counter += 1;
            self.wake();
            return true;
        }
        false
    }

    // ─── SSH manager ───

    /// Open the SSH manager on the host tree.
    pub fn open_ssh(&mut self) {
        // The overlays are exclusive: neither the settings panel nor the
        // command palette may swallow the manager's keys.
        self.show_settings = false;
        self.show_command = false;
        self.show_command_help = false;
        self.show_command_version = false;
        self.set_tooltip(None);
        self.show_ssh = true;
        self.ssh_mode = crate::terminal_render::SshMode::Browse;
        self.ssh_input.clear();
        self.ssh_form = crate::ssh::HostForm::new_host();
        self.ssh_keys.clear();
        self.ssh_key_cursor = 0;
        self.ssh_cursor = 0;
        self.ssh_scroll = 0;
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.status_message = "SSH 主机".to_string();
        self.redraw_counter += 1;
        self.wake();
    }

    /// Close the SSH manager and forget any half-finished form.
    pub fn close_ssh(&mut self) {
        if self.show_ssh {
            self.show_ssh = false;
            self.ssh_mode = crate::terminal_render::SshMode::Browse;
            self.ssh_input.clear();
            self.ssh_form = crate::ssh::HostForm::new_host();
            self.ssh_keys.clear();
            self.ssh_key_cursor = 0;
            self.ssh_target = None;
            self.ssh_pending = None;
            self.ssh_error = None;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Hosts the manager currently lists (after filtering).
    pub fn ssh_visible_hosts(&self) -> Vec<String> {
        self.ssh_store.visible_hosts(&self.ssh_input)
    }

    /// Move the manager cursor by `delta` hosts.
    pub fn move_ssh_cursor(&mut self, delta: i32) {
        let hosts = self.ssh_visible_hosts();
        if hosts.is_empty() {
            return;
        }
        let next = (self.ssh_cursor as i32 + delta).clamp(0, hosts.len() as i32 - 1) as usize;
        if next != self.ssh_cursor {
            self.ssh_cursor = next;
            self.ssh_delete_pending = None;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Append a typed character to the manager's filter or form.
    pub fn ssh_input_push(&mut self, ch: char) {
        if self.ssh_input.chars().count() >= 200 {
            return;
        }
        self.ssh_input.push(ch);
        if self.ssh_mode == crate::terminal_render::SshMode::Browse {
            self.ssh_cursor = 0;
            self.ssh_scroll = 0;
        }
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    pub fn ssh_input_backspace(&mut self) {
        if self.ssh_input.pop().is_some() {
            if self.ssh_mode == crate::terminal_render::SshMode::Browse {
                self.ssh_cursor = 0;
                self.ssh_scroll = 0;
            }
            self.ssh_delete_pending = None;
            self.ssh_error = None;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Run the current screen's primary action (Enter).
    pub fn ssh_confirm(&mut self) {
        use crate::terminal_render::SshMode;
        match self.ssh_mode {
            SshMode::Browse => {
                let hosts = self.ssh_visible_hosts();
                match hosts.get(self.ssh_cursor).cloned() {
                    Some(path) => self.connect_ssh(&path),
                    None => {
                        self.ssh_error = Some("没有可连接的主机".to_string());
                        self.redraw_counter += 1;
                        self.wake();
                    }
                }
            }
            SshMode::HostForm => {
                match self.ssh_form.values() {
                    Ok(values) => {
                        let added = self.ssh_store.save_host(
                            &values.path,
                            &values.host,
                            values.port,
                            &values.user,
                            &values.key_path,
                        );
                        // Seal the password if one was typed and the vault is open.
                        if let Some(pw) = &values.password {
                            match self.ssh_key.as_ref() {
                                Some(key) => {
                                    if let Err(e) = self.ssh_store.set_secret(&values.path, pw, key) {
                                        self.ssh_error = Some(e);
                                        self.redraw_counter += 1;
                                        self.wake();
                                        return;
                                    }
                                }
                                None => {
                                    self.ssh_error = Some(
                                        "保险库未解锁，密码未保存（可稍后用 Ctrl+P 单独设置）".to_string()
                                    );
                                }
                            }
                        }
                        match self.ssh_store.save() {
                            Ok(()) => {
                                let path = values.path;
                                self.status_message = if added {
                                    format!("已添加 {path}")
                                } else {
                                    format!("已更新 {path}")
                                };
                                self.ssh_mode = SshMode::Browse;
                                self.ssh_form = crate::ssh::HostForm::new_host();
                                self.ssh_keys.clear();
                                self.ssh_input.clear();
                                self.ssh_cursor = self
                                    .ssh_visible_hosts()
                                    .iter()
                                    .position(|candidate| candidate == &path)
                                    .unwrap_or(0);
                                self.ssh_error = None;
                            }
                            Err(e) => self.ssh_error = Some(format!("保存失败: {e}")),
                        }
                    }
                    Err(e) => self.ssh_error = Some(e),
                }
                self.redraw_counter += 1;
                self.wake();
            }
            SshMode::KeyPicker => self.ssh_pick_key(),
            SshMode::Password => {
                let Some(target) = self.ssh_target.clone() else {
                    self.ssh_mode = SshMode::Browse;
                    return;
                };
                let password = std::mem::take(&mut self.ssh_input);
                if password.is_empty() {
                    self.ssh_error = Some("密码不能为空".to_string());
                    self.redraw_counter += 1;
                    self.wake();
                    return;
                }
                let Some(key) = self.ssh_key.as_ref() else {
                    // Should not happen (the form unlocks first), but never
                    // write a secret without a key.
                    self.ssh_error = Some("保险库未解锁".to_string());
                    self.redraw_counter += 1;
                    self.wake();
                    return;
                };
                match self.ssh_store.set_secret(&target, &password, key) {
                    Ok(()) => match self.ssh_store.save() {
                        Ok(()) => {
                            self.status_message = format!("已保存 {target} 的密码/口令");
                            self.ssh_mode = SshMode::Browse;
                            self.ssh_input.clear();
                            self.ssh_target = None;
                            self.ssh_error = None;
                        }
                        Err(e) => self.ssh_error = Some(format!("保存失败: {e}")),
                    },
                    Err(e) => self.ssh_error = Some(e),
                }
                self.redraw_counter += 1;
                self.wake();
            }
            SshMode::Unlock => {
                let password = std::mem::take(&mut self.ssh_input);
                if password.is_empty() {
                    self.ssh_error = Some("请输入主密码".to_string());
                    self.redraw_counter += 1;
                    self.wake();
                    return;
                }
                match self.ssh_store.unlock(&password) {
                    Ok(key) => {
                        self.ssh_key = Some(key);
                        let _ = self.ssh_store.save();
                        self.ssh_mode = SshMode::Browse;
                        self.ssh_error = None;
                        let pending = self.ssh_pending.take();
                        if let Some(pending) = pending {
                            self.run_pending_ssh(pending);
                        } else {
                            self.status_message = "SSH 保险库已解锁".to_string();
                        }
                    }
                    Err(e) => self.ssh_error = Some(e),
                }
                self.redraw_counter += 1;
                self.wake();
            }
        }
    }

    /// Delete the selected host; the second Ctrl+D confirms.
    pub fn ssh_delete(&mut self) {
        let hosts = self.ssh_visible_hosts();
        let Some(path) = hosts.get(self.ssh_cursor).cloned() else {
            return;
        };
        if self.ssh_delete_pending.as_deref() != Some(path.as_str()) {
            self.ssh_delete_pending = Some(path.clone());
            self.status_message = format!("再按 Ctrl+D 删除 {path}");
            self.redraw_counter += 1;
            self.wake();
            return;
        }
        self.ssh_store.remove_path(&path);
        let _ = self.ssh_store.save();
        self.ssh_delete_pending = None;
        self.ssh_cursor = 0;
        self.status_message = format!("已删除 {path}");
        self.redraw_counter += 1;
        self.wake();
    }

    /// Leave a form (or cancel an unlock) and return to the host tree.
    pub fn ssh_cancel_form(&mut self) {
        self.ssh_mode = crate::terminal_render::SshMode::Browse;
        self.ssh_input.clear();
        self.ssh_form = crate::ssh::HostForm::new_host();
        self.ssh_keys.clear();
        self.ssh_key_cursor = 0;
        self.ssh_target = None;
        self.ssh_pending = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Forget the stored password of the selected host.
    pub fn ssh_clear_password(&mut self) {
        let hosts = self.ssh_visible_hosts();
        let Some(path) = hosts.get(self.ssh_cursor).cloned() else {
            return;
        };
        if !self.ssh_store.has_secret(&path) {
            self.status_message = format!("{path} 没有保存密码/口令");
            self.redraw_counter += 1;
            self.wake();
            return;
        }
        self.ssh_store.clear_secret(&path);
        let _ = self.ssh_store.save();
        self.status_message = format!("已清除 {path} 的密码/口令");
        self.redraw_counter += 1;
        self.wake();
    }

    /// Start the new-host form.
    pub fn ssh_new_host_form(&mut self) {
        self.ssh_mode = crate::terminal_render::SshMode::HostForm;
        self.ssh_form = crate::ssh::HostForm::new_host();
        self.ssh_input.clear();
        self.ssh_target = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Start the host form on the selected host (the name stays fixed).
    pub fn ssh_edit_host_form(&mut self) {
        let hosts = self.ssh_visible_hosts();
        let Some(path) = hosts.get(self.ssh_cursor).cloned() else {
            self.ssh_error = Some("先选择一台主机".to_string());
            self.redraw_counter += 1;
            self.wake();
            return;
        };
        let Some(host) = self.ssh_store.host(&path).cloned() else {
            self.ssh_error = Some(format!("没有该主机: {path}"));
            self.redraw_counter += 1;
            self.wake();
            return;
        };
        self.ssh_mode = crate::terminal_render::SshMode::HostForm;
        self.ssh_form = crate::ssh::HostForm::from_host(&host);
        self.ssh_input.clear();
        self.ssh_target = None;
        self.ssh_error = None;
        self.status_message = format!("编辑 {path}");
        self.redraw_counter += 1;
        self.wake();
    }

    /// Insert text at the caret of the focused host-form field. Used by IME
    /// commits (`TextCommit`) and by the app's own editing methods.
    ///
    /// Returns `true` when anything was actually injected into the field (an
    /// IME commit or a pasted value empty outside the field's accepted
    /// characters is discarded silently).
    pub fn ssh_form_insert(&mut self, text: &str) -> bool {
        let ok = self.ssh_form.insert(text);
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
        ok
    }

    /// Remove the character before the caret of the focused field.
    pub fn ssh_form_backspace(&mut self) {
        self.ssh_form.backspace();
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Remove the character at the caret of the focused field.
    pub fn ssh_form_delete(&mut self) {
        self.ssh_form.delete_forward();
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Move the focused field's caret by `delta` chars.
    pub fn ssh_form_cursor(&mut self, delta: i32) {
        self.ssh_form.move_cursor(delta);
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Move the focused field's caret by `delta` words.
    pub fn ssh_form_cursor_word(&mut self, delta: i32) {
        self.ssh_form.move_cursor_word(delta);
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Jump the focused field's caret to its start.
    pub fn ssh_form_home(&mut self) {
        self.ssh_form.home();
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Jump the focused field's caret to its end.
    pub fn ssh_form_end(&mut self) {
        self.ssh_form.end();
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Select the whole focused host-form field (Ctrl+A).
    pub fn ssh_form_select_all(&mut self) {
        self.ssh_form.select_all();
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Move the caret while extending the selection (Shift+←/→).
    pub fn ssh_form_cursor_extend(&mut self, delta: i32) {
        self.ssh_form.move_cursor_extend(delta);
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Move the caret one word while extending the selection (Ctrl+Shift+←/→).
    pub fn ssh_form_cursor_word_extend(&mut self, delta: i32) {
        self.ssh_form.move_cursor_word_extend(delta);
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Extend the selection to the field's start (Shift+Home).
    pub fn ssh_form_home_extend(&mut self) {
        self.ssh_form.home_extend();
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Extend the selection to the field's end (Shift+End).
    pub fn ssh_form_end_extend(&mut self) {
        self.ssh_form.end_extend();
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Delete the word before (Ctrl+Backspace) or after (Ctrl+Delete) the caret.
    pub fn ssh_form_delete_word(&mut self, forward: bool) {
        self.ssh_form.delete_word(forward);
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Copy the host form's selection to the clipboard (Ctrl+C).
    pub fn ssh_form_copy(&mut self) {
        let Some(text) = self.ssh_form.selected_text() else {
            self.status_message = "没有选中文本".to_string();
            return;
        };
        if self.clipboard_set(&text) {
            self.status_message = "已复制".to_string();
        } else {
            self.status_message = "复制失败".to_string();
        }
        self.redraw_counter += 1;
        self.wake();
    }

    /// Copy the host form's selection and remove it (Ctrl+X).
    pub fn ssh_form_cut(&mut self) {
        let Some(text) = self.ssh_form.selected_text() else {
            self.status_message = "没有选中文本".to_string();
            return;
        };
        self.clipboard_set(&text);
        self.ssh_form.cut();
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.status_message = "已剪切".to_string();
        self.redraw_counter += 1;
        self.wake();
    }

    /// Undo the last host-form edit (Ctrl+Z).
    pub fn ssh_form_undo(&mut self) {
        if self.ssh_form.undo() {
            self.ssh_delete_pending = None;
            self.ssh_error = None;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Redo the last undone host-form edit (Ctrl+Y / Ctrl+Shift+Z).
    pub fn ssh_form_redo(&mut self) {
        if self.ssh_form.redo() {
            self.ssh_delete_pending = None;
            self.ssh_error = None;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Read the system clipboard text.
    ///
    /// `None` when the clipboard is empty or the read failed. The read is
    /// wrapped in `catch_unwind`: opening a Windows clipboard held by a
    /// stubborn provider (password managers, another app mid-operation) can
    /// abort the process, which no error handling on the Rust side can stop.
    pub fn clipboard_text(&mut self) -> Option<String> {
        if self.clipboard.is_none() {
            __debug_log("clip: none");
            return None;
        }
        let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.clipboard.as_mut().unwrap().get_contents()));
        match &text {
            Err(_) => __debug_log("clip: panic"),
            Ok(Err(_)) => __debug_log("clip: err"),
            Ok(Ok(_)) => __debug_log("clip: ok"),
        }
        text
            .ok()?
            .ok()
            .filter(|text| !text.is_empty())
    }

    /// Write text to the system clipboard.
    ///
    /// The write is wrapped in `catch_unwind` for the same reason as
    /// [`Self::clipboard_text`]: a provider that keeps the clipboard open can
    /// panic inside the platform call.
    pub fn clipboard_set(&mut self, text: &str) -> bool {
        let Some(clip) = self.clipboard.as_mut() else {
            return false;
        };
        let text = text.to_string();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| clip.set_contents(text)))
            .is_ok_and(|result| result.is_ok())
    }

    /// Paste the clipboard into the focused host-form field.
    pub fn ssh_form_paste(&mut self) {
        let Some(text) = self.clipboard_text() else {
            self.status_message = "剪贴板为空".to_string();
            return;
        };
        __debug_log(&format!("ssh_form_paste: {:?}", text));
        if !self.ssh_form.insert(&text) {
            // The focused field rejected the clipboard content.
            self.status_message = "当前字段不接受粘贴".to_string();
            return;
        }
        self.ssh_delete_pending = None;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Paste the clipboard into the password / master-password input.
    pub fn ssh_secret_paste(&mut self) {
        __debug_log(&format!("ssh_secret_paste: mode={:?}", self.ssh_mode));
        let Some(text) = self.clipboard_text() else {
            self.status_message = "剪贴板为空".to_string();
            return;
        };
        __debug_log(&format!("ssh_secret_paste: {:?}", text));
        self.ssh_input_push_text(&text);
    }

    /// Push pasted text into the SSH tree filter or password input, dropping
    /// control characters (a newline would submit or split a secret).
    pub fn ssh_input_push_text(&mut self, text: &str) {
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            self.ssh_input_push(ch);
        }
    }


    /// Move the host-form focus by `delta` fields.
    pub fn ssh_form_focus(&mut self, delta: i32) {
        self.ssh_form.focus_next(delta);
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Focus a host-form field by index (a click on its chip).
    pub fn ssh_form_focus_field(&mut self, index: usize) {
        self.ssh_form.focus_field(index);
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Open the private-key picker for the host form.
    pub fn ssh_open_key_picker(&mut self) {
        if self.ssh_mode != crate::terminal_render::SshMode::HostForm {
            return;
        }
        self.ssh_keys = crate::ssh::discover_private_keys();
        self.ssh_key_cursor = if self.ssh_form.key_path.trim().is_empty() {
            0
        } else {
            self.ssh_keys
                .iter()
                .position(|key| key == &self.ssh_form.key_path)
                .map(|index| index + 1)
                .unwrap_or(0)
        };
        self.ssh_mode = crate::terminal_render::SshMode::KeyPicker;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Move the key picker cursor by `delta` rows.
    pub fn move_ssh_key_cursor(&mut self, delta: i32) {
        if self.ssh_keys.is_empty() {
            return;
        }
        let last = self.ssh_keys.len(); // row 0 is "no explicit key"
        let next = (self.ssh_key_cursor as i32 + delta).clamp(0, last as i32) as usize;
        if next != self.ssh_key_cursor {
            self.ssh_key_cursor = next;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Apply the highlighted key and return to the host form.
    pub fn ssh_pick_key(&mut self) {
        let pick = if self.ssh_key_cursor == 0 {
            String::new()
        } else {
            self.ssh_keys
                .get(self.ssh_key_cursor - 1)
                .cloned()
                .unwrap_or_default()
        };
        self.ssh_form.key_path = pick;
        self.ssh_form.sync_cursors();
        self.ssh_form.focus_field(crate::ssh::HostField::Key.index());
        self.ssh_mode = crate::terminal_render::SshMode::HostForm;
        self.ssh_key_cursor = 0;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Back out of the key picker without changing the form.
    pub fn ssh_key_picker_cancel(&mut self) {
        self.ssh_mode = crate::terminal_render::SshMode::HostForm;
        self.ssh_key_cursor = 0;
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
    }

    /// Start the password form for the selected host (unlocking first).
    pub fn ssh_password_form(&mut self) {
        let hosts = self.ssh_visible_hosts();
        let Some(path) = hosts.get(self.ssh_cursor).cloned() else {
            self.ssh_error = Some("先选择一台主机".to_string());
            self.redraw_counter += 1;
            self.wake();
            return;
        };
        self.ssh_target = Some(path.clone());
        if self.ensure_ssh_unlocked(PendingSsh::SavePassword(path)) {
            self.ssh_mode = crate::terminal_render::SshMode::Password;
            self.ssh_input.clear();
            self.ssh_error = None;
        }
        self.redraw_counter += 1;
        self.wake();
    }

    /// Import `~/.ssh/config` under the `imported/` group.
    pub fn ssh_import_openssh(&mut self) {
        let path = crate::ssh::expand_home("~/.ssh/config");
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let added = self.ssh_store.import_openssh(&text, "imported");
                match self.ssh_store.save() {
                    Ok(()) => {
                        self.status_message = format!("已导入 {added} 台主机到 imported/");
                        self.ssh_error = None;
                    }
                    Err(e) => self.ssh_error = Some(format!("保存失败: {e}")),
                }
            }
            Err(e) => self.ssh_error = Some(format!("读取 {path} 失败: {e}")),
        }
        self.redraw_counter += 1;
        self.wake();
    }

    /// Unlock the vault if needed, queueing `pending` for afterwards.
    ///
    /// Returns true when the vault is already open.
    fn ensure_ssh_unlocked(&mut self, pending: PendingSsh) -> bool {
        if self.ssh_key.is_some() {
            return true;
        }
        self.ssh_pending = Some(pending);
        self.ssh_mode = crate::terminal_render::SshMode::Unlock;
        self.ssh_input.clear();
        self.ssh_error = None;
        self.redraw_counter += 1;
        self.wake();
        false
    }

    fn run_pending_ssh(&mut self, pending: PendingSsh) {
        match pending {
            PendingSsh::Connect(path) => self.connect_ssh(&path),
            PendingSsh::SavePassword(path) => {
                self.ssh_target = Some(path.clone());
                self.ssh_mode = crate::terminal_render::SshMode::Password;
                self.ssh_input.clear();
                self.status_message = format!("设置 {path} 的密码");
            }
        }
    }

    /// Open a tab running `ssh` for the saved host at `path`.
    pub fn connect_ssh(&mut self, path: &str) {
        let Some(argv) = self.ssh_store.connect_command(path) else {
            self.ssh_error = Some(format!("{path} 缺少主机地址"));
            self.redraw_counter += 1;
            self.wake();
            return;
        };
        let mut password = None;
        if self.ssh_store.has_secret(path) {
            if !self.ensure_ssh_unlocked(PendingSsh::Connect(path.to_string())) {
                return;
            }
            let key = self.ssh_key.as_ref().expect("unlocked above");
            match self.ssh_store.secret(path, key) {
                Ok(secret) => password = secret,
                Err(e) => {
                    self.ssh_error = Some(e);
                    self.redraw_counter += 1;
                    self.wake();
                    return;
                }
            }
        }
        // argv is ["ssh", -p <port>?, -l <user>?, -i <key>?, host].
        let arg_after = |flag: &str| {
            argv.iter().position(|a| a == flag).map(|i| {
                argv.get(i + 1).cloned().unwrap_or_default()
            }).unwrap_or_default()
        };
        let user = arg_after("-l");
        let port = arg_after("-p");
        let key = arg_after("-i");
        let host = argv.last().cloned().unwrap_or_default();
        let mut summary = format!("ssh {host}");
        if !user.is_empty() {
            summary = format!("{user}@{host}");
        }
        if !port.is_empty() {
            summary = format!("{summary} -p {port}");
        }
        if !key.is_empty() {
            summary = format!("{summary} -i {key}");
        }

        let mut config = self.new_shell_config();
        config.command = Some(argv);
        config.password = password;
        self.add_tab_with_config(config);
        // Echo connection details to the new terminal before it starts interacting.
        if let Some(pane) = self.active_pane_mut() {
            let _ = pane.terminal.print_notice(&format!(
                "[amux] 连接 {summary}"));
        }
        self.show_ssh = false;
        self.ssh_input.clear();
        self.ssh_mode = crate::terminal_render::SshMode::Browse;
        self.status_message = format!("SSH: {path}");
        self.redraw_counter += 1;
        self.wake();
    }


    /// Close the settings overlay if it is open.
    pub fn close_settings(&mut self) {
        if self.show_settings {
            self.show_settings = false;
            self.settings_page = crate::terminal_render::SettingsPage::Main;
            self.picker_scroll = 0;
            self.picker_cursor = None;
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Apply a control of the settings overlay.
    pub fn apply_settings_action(&mut self, action: crate::terminal_render::SettingsAction) {
        use crate::terminal_render::SettingsAction;
        match action {
            SettingsAction::FontMinus => {
                self.font_size = (self.font_size - 1.0).max(6.0);
                self.status_message = format!("字体大小: {}", self.font_size.round() as i64);
                self.persist_config();
            }
            SettingsAction::FontPlus => {
                self.font_size = (self.font_size + 1.0).min(72.0);
                self.status_message = format!("字体大小: {}", self.font_size.round() as i64);
                self.persist_config();
            }
            SettingsAction::OpenFontPage => {
                self.settings_page = crate::terminal_render::SettingsPage::Font;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::OpenThemePage => {
                self.settings_page = crate::terminal_render::SettingsPage::Theme;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::OpenGpuPage => {
                self.settings_page = crate::terminal_render::SettingsPage::Gpu;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::OpenShellPage => {
                self.settings_page = crate::terminal_render::SettingsPage::Shell;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::Back => {
                self.settings_page = crate::terminal_render::SettingsPage::Main;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::PickFont(index) => {
                if let Some(choice) = self.font_choices.get(index) {
                    let name = choice.name.clone();
                    self.set_font(&name);
                }
                self.settings_page = crate::terminal_render::SettingsPage::Main;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::PickTheme(index) => {
                if let Some(theme) = crate::theme::THEMES.get(index) {
                    self.set_theme(theme.name);
                }
                self.settings_page = crate::terminal_render::SettingsPage::Main;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::PickGpu(index) => {
                if let Some(backend) = crate::gpu::BACKENDS.get(index) {
                    self.set_gpu_backend(backend.id);
                }
                self.settings_page = crate::terminal_render::SettingsPage::Main;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::PickShell(index) => {
                if let Some(shell) = crate::shell::Shell::choices().get(index) {
                    self.set_shell(shell.id());
                }
                self.settings_page = crate::terminal_render::SettingsPage::Main;
                self.picker_scroll = 0;
                self.picker_cursor = None;
            }
            SettingsAction::ToggleSidebar => {
                self.show_sidebar = !self.show_sidebar;
                self.status_message = format!("Sidebar visibility: {}", self.show_sidebar);
            }
            SettingsAction::ToggleRightSidebar => {
                self.show_right_sidebar = !self.show_right_sidebar;
                self.status_message = format!("Right sidebar visibility: {}", self.show_right_sidebar);
            }
            SettingsAction::ToggleSingleInstance => {
                self.user_config.single_instance = !self.user_config.single_instance;
                self.status_message = format!("Single instance: {}", self.user_config.single_instance);
                self.persist_config();
            }
            SettingsAction::OpenConfigDir => {
                crate::config::open_config_dir();
                self.status_message = "Opened config directory".to_string();
            }
            SettingsAction::Close => {
                self.close_settings();
                return;
            }
            SettingsAction::Quit => {
                self.running = false;
                self.status_message = "Quitting".to_string();
                self.redraw_counter += 1;
                self.wake();
                return;
            }
        }
        self.redraw_counter += 1;
        self.wake();
    }

    /// Pick the terminal font family.
    ///
    /// Only the caches depend on it: cell metrics come from the new face on the
    /// next frame, which re-derives every pane's grid and resizes the PTYs, so
    /// there is nothing per-pane to update here.
    pub fn set_font(&mut self, name: &str) {
        if !crate::fonts::set_active(name) {
            return;
        }
        crate::terminal_render::invalidate_font_caches();
        let name = crate::fonts::active();
        self.font_name = name.clone();
        self.user_config.font = name;
        self.status_message = format!("终端字体: {}", self.font_name);
        self.persist_config();
        self.redraw_counter += 1;
        self.wake();
    }

    /// Pick the colour scheme and hand it to every live pane.
    pub fn set_theme(&mut self, name: &str) {
        let theme = crate::theme::set_active(name);
        self.theme_name = theme.name.to_string();
        self.user_config.theme = theme.name.to_string();
        for group in &mut self.groups {
            for tab in &mut group.tabs {
                tab.pane_tree
                    .for_each_mut(&mut |pane, _| pane.terminal.set_theme(theme));
            }
        }
        self.status_message = format!("配色主题: {}", theme.label);
        self.persist_config();
        self.redraw_counter += 1;
        self.wake();
    }

    /// Pin a wgpu backend for the next launch (`auto`, `dx12`, `gl`, `vulkan`).
    ///
    /// The renderer is already running on the backend chosen at startup, so
    /// this only records the choice; the status line says so.
    pub fn set_gpu_backend(&mut self, id: &str) {
        let id = crate::gpu::normalized(id);
        self.user_config.wgpu_backend = id.to_string();
        self.status_message = format!("GPU 后端: {}（下次启动生效）", crate::gpu::label(id));
        self.persist_config();
        self.redraw_counter += 1;
        self.wake();
    }

    /// Pick the shell fresh panes and tabs spawn with.
    ///
    /// The choice takes effect on the next shell spawned; existing panes are
    /// left running the shell they started with.
    pub fn set_shell(&mut self, id: &str) {
        let shell = crate::shell::Shell::normalized(id);
        self.shell_id = shell.id().to_string();
        self.terminal_config.shell = shell;
        self.user_config.shell = shell.id().to_string();
        self.status_message = format!("Shell: {}", shell.label());
        self.persist_config();
        self.redraw_counter += 1;
        self.wake();
    }

    /// Rows of the picker on the open settings page.
    fn picker_entries(&self) -> usize {
        use crate::terminal_render::SettingsPage;
        match self.settings_page {
            SettingsPage::Main => 0,
            SettingsPage::Font => self.font_choices.len(),
            SettingsPage::Theme => crate::theme::THEMES.len(),
            SettingsPage::Gpu => crate::gpu::BACKENDS.len(),
            SettingsPage::Shell => crate::shell::Shell::choices().len(),
        }
    }

    /// Scroll the picker of the open settings page, `delta` in rows towards
    /// later entries.
    pub fn scroll_picker(&mut self, delta: i32) {
        let entries = self.picker_entries();
        let visible = crate::terminal_render::PICKER_VISIBLE;
        let max = entries.saturating_sub(visible);
        let next = (self.picker_scroll as i32 + delta).clamp(0, max as i32) as usize;
        if next != self.picker_scroll {
            self.picker_scroll = next;
            // The selection belongs to the rows on screen, so a scrolled-away
            // cursor lands back on the nearest visible one.
            if let Some(cursor) = self.picker_cursor {
                let clamped = cursor.clamp(next, (next + visible - 1).min(entries.saturating_sub(1)));
                self.picker_cursor = Some(clamped);
            }
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Move the keyboard selection of the open picker `delta` rows, scrolling
    /// the window only when the cursor would leave it.
    pub fn move_picker_cursor(&mut self, delta: i32) {
        let entries = self.picker_entries();
        if entries == 0 {
            return;
        }
        let visible = crate::terminal_render::PICKER_VISIBLE;
        let max = entries.saturating_sub(visible);
        let next = (self.picker_cursor.unwrap_or(0) as i32 + delta).clamp(0, entries as i32 - 1) as usize;
        let moved = self.picker_cursor != Some(next);
        self.picker_cursor = Some(next);
        let start = self.picker_scroll.min(max);
        let start = if next < start {
            next.min(max)
        } else if next >= start + visible {
            (next + 1 - visible).min(max)
        } else {
            start
        };
        let scrolled = start != self.picker_scroll;
        if scrolled {
            self.picker_scroll = start;
        }
        if moved || scrolled {
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Apply whichever row the keyboard selection rests on.
    pub fn confirm_picker(&mut self) {
        use crate::terminal_render::{SettingsAction, SettingsPage};
        let Some(index) = self.picker_cursor else {
            return;
        };
        let action = match self.settings_page {
            SettingsPage::Main => return,
            SettingsPage::Font => SettingsAction::PickFont(index),
            SettingsPage::Theme => SettingsAction::PickTheme(index),
            SettingsPage::Gpu => SettingsAction::PickGpu(index),
            SettingsPage::Shell => SettingsAction::PickShell(index),
        };
        self.apply_settings_action(action);
    }

    /// Handle queued single-instance requests: open tabs and raise the window.
    pub fn poll_single_instance(&mut self) {
        let Some(server) = self.single_server.clone() else {
            return;
        };
        let (paths, activate) = server.take_requests();
        let any_paths = !paths.is_empty();
        for path in paths {
            let pb = std::path::PathBuf::from(&path);
            if !pb.is_dir() {
                self.status_message = format!("Not a directory: {}", path);
                continue;
            }
            self.add_tab_with_cwd(Some(pb));
            self.status_message = format!("Opened tab at {}", path);
        }
        if activate || any_paths {
            crate::win_util::bring_to_front();
        }
    }

    pub fn shutdown_single(&self) {
        if let Some(server) = &self.single_server {
            server.shutdown();
        }
    }

    /// Register the Xilem message proxy to wake up the event loop when terminal stdout changes
    pub fn register_redraw_proxy(&mut self, proxy: xilem::core::MessageProxy<()>) {
        // println!("DEBUG: Registering redraw_proxy on App!");
        self.redraw_proxy = Some(proxy.clone());
        if let Some(server) = &self.single_server {
            server.set_proxy(proxy.clone());
        }
        
        // Propagate to all existing terminals in all groups & tabs
        for group in &mut self.groups {
            for tab in &mut group.tabs {
                tab.pane_tree.for_each_mut(&mut |pane, _| {
                    pane.terminal.set_redraw_notifier(proxy.clone());
                });
            }
        }
    }

    // ─── Group accessors ───

    /// Get the active group
    pub fn active_group(&self) -> Option<&TerminalGroup> {
        self.groups.get(self.active_group_index)
    }

    /// Get the active group mutably
    pub fn active_group_mut(&mut self) -> Option<&mut TerminalGroup> {
        self.groups.get_mut(self.active_group_index)
    }

    // ─── Backward-compatible pane accessors ───

    /// Get a reference to the active pane (delegates through group → tab → pane_tree)
    pub fn active_pane(&self) -> Option<&Pane> {
        self.active_group()?.active_tab()?.active_pane()
    }

    /// Get a mutable reference to the active pane
    pub fn active_pane_mut(&mut self) -> Option<&mut Pane> {
        self.active_group_mut()?.active_tab_mut()?.active_pane_mut()
    }

    /// Where the caret of the active pane sits, in terminal-canvas coordinates.
    ///
    /// Masonry reports the focused widget's IME area to the platform, and the
    /// platform puts the IME window (the Chinese/Japanese candidate box) next to
    /// it. Left unset, that area is the widget's whole box, so the candidate box
    /// lands in the terminal's top-left corner instead of at the text being
    /// typed; this is the rect that keeps it on the caret.
    pub fn ime_caret_rect(&self) -> Option<xilem::masonry::kurbo::Rect> {
        let (cell_w, cell_h) = (self.cell_w, self.cell_h);
        if cell_w <= 0.0 || cell_h <= 0.0 {
            // The canvas has not measured the font yet.
            return None;
        }
        let tab = self.active_group()?.active_tab()?;
        let pane_id = tab.active_pane_id;
        // Pane rects are published by the canvas on every frame.
        let (_, rect) = self
            .last_pane_layouts
            .iter()
            .find(|(id, _)| *id == pane_id)?;
        let (pane, _) = tab.pane_tree.find(pane_id)?;
        let (col, row) = pane.terminal.cursor_cell()?;
        let x = rect.x + col as f64 * cell_w;
        let y = rect.y + row as f64 * cell_h;
        Some(xilem::masonry::kurbo::Rect::new(
            x,
            y,
            x + cell_w,
            y + cell_h,
        ))
    }

    /// Apply all pending terminal resizes
    pub fn apply_pending_resizes(&mut self) {
        let cell_w = self.cell_w.max(1.0).ceil() as u16;
        let cell_h = self.cell_h.max(1.0).ceil() as u16;
        let resizes = std::mem::take(&mut self.pending_resizes);
        for (pane_id, cols, rows) in resizes {
            for group in &mut self.groups {
                for tab in &mut group.tabs {
                    if let Some((pane, _)) = tab.pane_tree.find_mut(pane_id) {
                        pane.resize_px(cols, rows, cell_w, cell_h);
                    }
                }
            }
        }
    }

    // ─── Group management ───

    /// Add a new group
    pub fn add_group(&mut self) {
        let group_id = self.next_group_id;
        self.next_group_id += 1;
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let mut group = TerminalGroup::new(group_id, pane_id, &self.terminal_config);
        if let Some(proxy) = &self.redraw_proxy {
            for tab in &mut group.tabs {
                tab.pane_tree.for_each_mut(&mut |pane, _| {
                    pane.terminal.set_redraw_notifier(proxy.clone());
                });
            }
        }
        self.groups.push(group);
        self.active_group_index = self.groups.len() - 1;
        self.status_message = format!("Created group {} ({} groups total)", group_id, self.groups.len());
    }

    /// Remove the active group (unless it's the last one)
    pub fn remove_group(&mut self) {
        if self.groups.len() <= 1 {
            self.status_message = "Cannot remove the last group".to_string();
            return;
        }
        self.groups.remove(self.active_group_index);
        if self.active_group_index >= self.groups.len() {
            self.active_group_index = self.groups.len() - 1;
        }
        self.status_message = format!("{} groups remaining", self.groups.len());
    }

    /// Switch to a specific group by index
    pub fn switch_group(&mut self, index: usize) {
        if index < self.groups.len() {
            self.active_group_index = index;
            if let Some(g) = self.active_group() {
                self.status_message = format!("Switched to {}", g.name);
            }
        }
    }

    /// Ask for confirmation before closing the workspace at `index` (right
    /// click on its activity-bar icon).
    pub fn request_close_group(&mut self, index: usize) {
        if index >= self.groups.len() {
            return;
        }
        if self.groups.len() <= 1 {
            self.status_message = "Cannot close the last workspace".to_string();
            self.redraw_counter += 1;
            self.wake();
            return;
        }
        // The overlays are exclusive: the settings panel would swallow the
        // confirmation's clicks.
        self.show_settings = false;
        self.show_command = false;
        self.show_command_help = false;
        self.show_command_version = false;
        self.show_ssh = false;
        self.set_tooltip(None);
        let name = self.groups[index].name.clone();
        self.pending_group_close = Some(index);
        self.status_message = format!("Close {}?", name);
        self.redraw_counter += 1;
        self.wake();
    }

    /// Dismiss the close confirmation (Cancel button, Esc, click outside).
    pub fn cancel_close_group(&mut self) {
        if self.pending_group_close.take().is_some() {
            self.status_message = "Close cancelled".to_string();
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Apply the close confirmation.
    pub fn confirm_close_group(&mut self) {
        if let Some(index) = self.pending_group_close.take() {
            self.close_group_at(index);
        }
    }

    /// Close the workspace at `index`. The last workspace is never closed, so
    /// the window always keeps a terminal to type in.
    pub fn close_group_at(&mut self, index: usize) {
        if index >= self.groups.len() {
            return;
        }
        if self.groups.len() <= 1 {
            self.status_message = "Cannot close the last workspace".to_string();
        } else {
            let name = self.groups[index].name.clone();
            // Dropping the group drops its panes, whose `Drop` kills the shells.
            self.groups.remove(index);
            if index < self.active_group_index {
                // Keep the same workspace active when one before it goes away.
                self.active_group_index -= 1;
            } else if self.active_group_index >= self.groups.len() {
                self.active_group_index = self.groups.len() - 1;
            }
            self.status_message = format!("Closed {}", name);
        }
        self.set_tooltip(None);
        self.redraw_counter += 1;
        self.wake();
    }

    /// Set (or clear) the hovered activity-bar icon and refresh the tooltip.
    ///
    /// The tooltip contents are snapshotted here, on hover, so the live shell
    /// directory is read once per hover instead of once per repaint.
    pub fn set_hover_group(&mut self, index: Option<usize>) {
        if self.hover_tooltip.as_ref().map(|tip| tip.group_index) == index {
            return;
        }
        let tip = index.and_then(|idx| self.group_tooltip(idx));
        self.set_tooltip(tip);
        self.redraw_counter += 1;
        self.wake();
    }

    /// Clear the tooltip when the icon at `index` is the one it belongs to.
    pub fn clear_hover_group(&mut self, index: usize) {
        if self.hover_tooltip.as_ref().map(|tip| tip.group_index) == Some(index) {
            self.set_tooltip(None);
            self.redraw_counter += 1;
            self.wake();
        }
    }

    /// Hide the tooltip once it has been up for [`TOOLTIP_TIMEOUT`].
    ///
    /// Driven by the UI timer while `tooltip_active` is set.
    pub fn expire_hover_tooltip(&mut self) {
        let Some(shown_at) = self.tooltip_shown_at else {
            return;
        };
        if shown_at.elapsed() < TOOLTIP_TIMEOUT {
            return;
        }
        self.set_tooltip(None);
        self.redraw_counter += 1;
    }

    /// Store the tooltip, starting (or ending) its auto-hide timer.
    fn set_tooltip(&mut self, tip: Option<GroupTooltip>) {
        let showing = tip.is_some();
        if showing {
            // A content refresh keeps the original deadline: the tooltip must
            // still go away on time while output keeps streaming in.
            if self.hover_tooltip.is_none() {
                self.tooltip_shown_at = Some(std::time::Instant::now());
            }
        } else {
            self.tooltip_shown_at = None;
        }
        self.tooltip_active
            .store(showing, std::sync::atomic::Ordering::Relaxed);
        self.hover_tooltip = tip;
    }

    /// Re-read the tooltip's live values (terminal title and shell directory).
    ///
    /// Called on UI wake-ups: a `cd` typed while the pointer rests on the
    /// activity bar updates the tooltip without having to re-hover the icon.
    pub fn refresh_hover_tooltip(&mut self) {
        let Some(index) = self.hover_tooltip.as_ref().map(|tip| tip.group_index) else {
            return;
        };
        let refreshed = self.group_tooltip(index);
        let changed = match (&self.hover_tooltip, &refreshed) {
            (Some(old), Some(new)) => old.cwd != new.cwd || old.title != new.title,
            (_, None) => true,
            (None, _) => false,
        };
        self.set_tooltip(refreshed);
        if changed {
            self.redraw_counter += 1;
        }
    }

    /// Snapshot the tooltip contents for one workspace.
    fn group_tooltip(&self, index: usize) -> Option<GroupTooltip> {
        let group = self.groups.get(index)?;
        let pane = group.active_tab().and_then(|tab| tab.active_pane());
        Some(GroupTooltip {
            group_index: index,
            name: group.name.clone(),
            title: pane.and_then(|pane| pane.terminal.title()),
            cwd: pane.and_then(|pane| pane.terminal.current_dir()),
        })
    }

    /// Switch to next group
    pub fn next_group(&mut self) {
        if !self.groups.is_empty() {
            self.active_group_index = (self.active_group_index + 1) % self.groups.len();
            if let Some(g) = self.active_group() {
                self.status_message = format!("Switched to {}", g.name);
            }
        }
    }

    /// Switch to previous group
    pub fn prev_group(&mut self) {
        if !self.groups.is_empty() {
            self.active_group_index = if self.active_group_index == 0 {
                self.groups.len() - 1
            } else {
                self.active_group_index - 1
            };
            if let Some(g) = self.active_group() {
                self.status_message = format!("Switched to {}", g.name);
            }
        }
    }

    // ─── Tab management (delegates to active group) ───

    /// Terminal config for a shell added to the active workspace.
    ///
    /// A new tab or pane continues in the directory the workspace's most
    /// recent terminal is in, read live from that shell, so it follows `cd`
    /// and the tooltip and the new shell agree. The configured directory (from
    /// `amux <path>`) still covers workspaces that have no shell yet.
    fn new_shell_config(&self) -> TerminalConfig {
        let mut config = self.terminal_config.clone();
        let inherited = self
            .active_group()
            .and_then(|group| group.active_tab())
            .and_then(|tab| tab.active_pane())
            .and_then(|pane| pane.terminal.current_dir())
            // A shell may sit in a directory that has since been removed; a
            // spawn there would fail, so fall back to the configured default.
            .filter(|dir| std::path::Path::new(dir).is_dir());
        if let Some(dir) = inherited {
            config.working_dir = Some(std::path::PathBuf::from(dir));
        }
        config
    }

    /// Add a new tab to the active group
    pub fn add_tab(&mut self) {
        let config = self.new_shell_config();
        self.add_tab_with_config(config);
    }

    /// Add a new tab whose shells start in `cwd` (single-instance `amux <path>`).
    pub fn add_tab_with_cwd(&mut self, cwd: Option<std::path::PathBuf>) {
        let mut config = self.terminal_config.clone();
        config.working_dir = cwd;
        self.add_tab_with_config(config);
    }

    fn add_tab_with_config(&mut self, config: crate::terminal::TerminalConfig) {
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let proxy = self.redraw_proxy.clone(); // Clone first to avoid borrow conflicts
        if let Some(group) = self.active_group_mut() {
            group.add_tab(pane_id, &config);
            if let Some(p) = proxy {
                if let Some(tab) = group.tabs.last_mut() {
                    tab.pane_tree.for_each_mut(&mut |pane, _| {
                        pane.terminal.set_redraw_notifier(p.clone());
                    });
                }
            }
            let tab_count = self.groups[self.active_group_index].tab_count();
            self.status_message = format!("New tab ({} tabs)", tab_count);
        }
    }

    /// Remove a specific tab by index
    pub fn remove_tab_at(&mut self, index: usize) {
        // println!("DEBUG: App::remove_tab_at: index={}, total_tabs={}", index, self.active_group().map_or(0, |g| g.tabs.len()));
        let mut should_remove_group = false;
        if let Some(group) = self.active_group_mut() {
            if group.tabs.len() > 1 {
                group.tabs.remove(index);
                if group.active_tab_index >= group.tabs.len() {
                    group.active_tab_index = group.tabs.len().saturating_sub(1);
                }
                self.status_message = format!("Removed tab {}", index + 1);
            } else {
                should_remove_group = true;
            }
        }
        
        if should_remove_group {
            if self.groups.len() <= 1 {
                // println!("DEBUG: Cannot remove last tab/group");
                self.status_message = "Cannot remove the last tab of the app".to_string();
            } else {
                // println!("DEBUG: Removing group because last tab closed");
                self.remove_group();
                self.status_message = "Closed last tab and group".to_string();
            }
        }
    }

    /// Remove the active tab
    pub fn remove_tab(&mut self) {
        let idx = if let Some(group) = self.active_group() {
            group.active_tab_index
        } else {
            0
        };
        self.remove_tab_at(idx);
    }

    /// Switch to a specific tab by index (1-based for user, 0-based internally)
    pub fn switch_tab(&mut self, index: usize) {
        if let Some(group) = self.active_group_mut() {
            group.switch_tab(index);
        }
    }

    /// Switch to next tab
    pub fn next_tab(&mut self) {
        if let Some(group) = self.active_group_mut() {
            group.next_tab();
        }
    }

    /// Switch to previous tab
    pub fn prev_tab(&mut self) {
        if let Some(group) = self.active_group_mut() {
            group.prev_tab();
        }
    }

    // ─── Pane management (delegates through group → tab) ───

    /// Split the active pane
    pub fn split_pane(&mut self, direction: SplitDirection) {
        let new_pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let config = self.new_shell_config();
        let proxy = self.redraw_proxy.clone(); // Clone first to avoid borrow conflicts
        if let Some(group) = self.active_group_mut() {
            if let Some(id) = group.split_active_pane(direction, new_pane_id, &config) {
                if let Some(p) = proxy {
                    if let Some(tab) = group.active_tab_mut() {
                        if let Some((new_pane, _)) = tab.pane_tree.find_mut(id) {
                            new_pane.terminal.set_redraw_notifier(p.clone());
                        }
                    }
                }
                self.status_message = format!("Split pane, new pane {}", id);
            }
        }
    }

    /// Close the active pane
    pub fn close_pane(&mut self) {
        // A single-pane tab is a terminal with no splits: closing it closes the tab.
        let single_pane = self
            .active_group()
            .and_then(|g| g.tabs.get(g.active_tab_index))
            .map(|t| t.pane_tree.pane_count() <= 1)
            .unwrap_or(false);
        if single_pane {
            let idx = self
                .active_group()
                .map(|g| g.active_tab_index)
                .unwrap_or(0);
            self.remove_tab_at(idx);
            return;
        }
        if let Some(group) = self.active_group_mut() {
            if group.close_active_pane() {
                self.status_message = "Closed pane".to_string();
            } else {
                self.status_message = "Cannot close the last pane".to_string();
            }
        }
    }

    /// Switch to the next pane
    pub fn next_pane(&mut self) {
        if let Some(group) = self.active_group_mut() {
            group.next_pane();
            self.status_message = "Next pane".to_string();
        }
    }

    /// Switch to the previous pane
    pub fn prev_pane(&mut self) {
        if let Some(group) = self.active_group_mut() {
            group.prev_pane();
            self.status_message = "Previous pane".to_string();
        }
    }

    // ─── Key handling ───

    // ─── Key handling ───

    /// Handle key events, including prefix mode
    pub fn handle_key(&mut self, key: &str) {
        if let Some(pane) = self.active_pane_mut() {
            pane.terminal.clear_selection();
            self.redraw_counter += 1;
        }
        if self.prefix_mode {
            match key {
                "c" => self.split_pane(SplitDirection::Vertical),
                "d" | "\"" => self.split_pane(SplitDirection::Horizontal),
                "%" => self.split_pane(SplitDirection::Vertical),
                "n" => self.next_pane(),
                "p" => self.prev_pane(),
                "r" => {
                    if let Some(pane) = self.active_pane_mut() {
                        pane.terminal.scroll_to_bottom();
                        self.status_message = "Reloaded: back to live prompt".to_string();
                    }
                }
                "t" => self.add_tab(),
                "g" => self.next_group(),
                "b" => {
                    self.show_sidebar = !self.show_sidebar;
                    self.status_message = format!("Sidebar visibility: {}", self.show_sidebar);
                }
                "x" => self.close_pane(),
                _ => {
                    // Check for tab switching with number keys
                    if let Ok(num) = key.parse::<usize>() {
                        if num >= 1 && num <= 9 {
                            self.switch_tab(num - 1);
                        }
                    }
                }
            }
            self.prefix_mode = false;
        } else if key == "C-b" {
            self.prefix_mode = true;
            self.status_message = "PREFIX - waiting for command...".to_string();
        } else if let Some(pane) = self.active_pane_mut() {
            let _ = pane.terminal.write_input(key.as_bytes());
        }
    }

    /// Handle a raw keyboard event with modifier information
    pub fn handle_raw_key_event(&mut self, key: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
        if let Some(pane) = self.active_pane_mut() {
            pane.terminal.clear_selection();
            self.redraw_counter += 1;
        }
        let info = format!("Key: {} (Ctrl: {}, Alt: {}, Shift: {})", key, ctrl, alt, shift);
        // println!("DEBUG: App::handle_raw_key_event: {}", info);
        self.last_key_info = info;
        crate::keyboard::handle_key_input(self, key, ctrl, alt, shift)
    }

    /// Check if any terminal pane in the entire multiplexer needs a redraw
    pub fn check_and_clear_redraw(&self) -> bool {
        let mut needs_redraw = false;
        for group in &self.groups {
            for tab in &group.tabs {
                tab.pane_tree.for_each(&mut |pane, _| {
                    if pane.terminal.check_and_clear_redraw() {
                        needs_redraw = true;
                    }
                });
            }
        }
        needs_redraw
    }

    /// Close panes whose shell process has exited (e.g. after `exit`).
    /// Cascades to tab/group removal; quitting the app when the last one closes.
    pub fn reap_exited_panes(&mut self) {
        let mut exited: Vec<(usize, usize, PaneId)> = Vec::new();
        let mut aborted: Vec<(usize, usize, PaneId, u32)> = Vec::new();
        for (gi, group) in self.groups.iter().enumerate() {
            for (ti, tab) in group.tabs.iter().enumerate() {
                tab.pane_tree.for_each(&mut |pane, _| {
                    if pane.terminal.shell_exited() {
                        exited.push((gi, ti, pane.id));
                    } else if let Some(code) = pane.terminal.take_shell_abort() {
                        aborted.push((gi, ti, pane.id, code));
                    }
                });
            }
        }
        if aborted.is_empty() && exited.is_empty() {
            return;
        }
        // Abnormal shell exit (e.g. killed by a child TUI such as opencode's
        // parent-kill bug): keep the pane, print a notice instead of closing.
        for (gi, ti, pane_id, code) in aborted {
            if let Some((pane, _)) = self.groups[gi].tabs[ti].pane_tree.find(pane_id) {
                pane.terminal.print_notice(&format!(
                    "[amux] shell terminated abnormally (code {code}); pane stays open, close with Ctrl+B x"));
            }
            self.status_message = format!("Shell exited abnormally (code {code})");
            self.redraw_counter += 1;
        }
        if exited.is_empty() {
            return;
        }
        for (gi, ti, pane_id) in exited {
            if self.groups.get(gi).is_none() {
                continue;
            }
            self.active_group_index = gi;
            let close_tab = if let Some(tab) = self.groups[gi].tabs.get_mut(ti) {
                if tab.pane_tree.pane_count() > 1 {
                    let next_id = tab.pane_tree.next_pane_id(pane_id);
                    if tab.pane_tree.remove(pane_id) {
                        tab.active_pane_id = if tab.pane_tree.find(next_id).is_some() {
                            next_id
                        } else {
                            tab.pane_tree.first_pane_id()
                        };
                        if let Some((pane, _)) = tab.pane_tree.find_mut(tab.active_pane_id) {
                            pane.set_active(true);
                        }
                    }
                    false
                } else {
                    true
                }
            } else {
                false
            };
            if close_tab {
                if self.groups[gi].tabs.len() > 1 {
                    self.groups[gi].tabs.remove(ti);
                    if self.groups[gi].active_tab_index >= self.groups[gi].tabs.len() {
                        self.groups[gi].active_tab_index = self.groups[gi].tabs.len() - 1;
                    }
                } else if self.groups.len() > 1 {
                    self.groups.remove(gi);
                    if self.active_group_index >= self.groups.len() {
                        self.active_group_index = self.groups.len() - 1;
                    }
                } else {
                    self.running = false;
                    return;
                }
            }
        }
        self.status_message = "Closed exited pane".to_string();
        self.redraw_counter += 1;
    }

    /// Scroll the active terminal pane by delta_lines (positive = scroll up into history, negative = scroll down)
    pub fn scroll_terminal(&mut self, delta_lines: i32) {
        // The pointer is still where it was, but the content under it moved;
        // the underlined link would point at the wrong row.
        self.hover_link_cell = None;
        self.clear_link_hover();
        if let Some(pane) = self.active_pane_mut() {
            pane.terminal.scroll_viewport(delta_lines);
            // Force a redraw
            self.redraw_counter += 1;
        }
    }

    /// Rename the active group (workspace)
    pub fn rename_active_group(&mut self) {
        if let Some(group) = self.active_group_mut() {
            group.name = format!("{} 📝", group.name.trim_end_matches(" 📝"));
            self.status_message = format!("Renamed workspace to {}", group.name);
            self.redraw_counter += 1;
        }
    }

    /// Edit active group (workspace) description
    pub fn edit_active_group_description(&mut self) {
        if let Some(group) = self.active_group_mut() {
            self.status_message = format!("Workspace {}: A high-performance multiplexer workspace.", group.name);
            self.redraw_counter += 1;
        }
    }

    /// Focus a pane by its unique ID
    pub fn focus_pane_by_id(&mut self, pane_id: usize) {
        if let Some(group) = self.groups.get_mut(self.active_group_index) {
            if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                if tab.active_pane_id != pane_id {
                    // Deactivate old active pane
                    if let Some((old_pane, _)) = tab.pane_tree.find_mut(tab.active_pane_id) {
                        old_pane.set_active(false);
                    }
                    // Activate clicked pane
                    if let Some((new_pane, _)) = tab.pane_tree.find_mut(pane_id) {
                        new_pane.set_active(true);
                        tab.active_pane_id = pane_id;
                        self.status_message = format!("Focused pane {}", pane_id);
                        self.redraw_counter += 1;
                    }
                }
            }
        }
    }

    /// Identify which pane contains the given coordinates
    pub fn find_pane_at(&self, px: f64, py: f64) -> Option<(usize, crate::pane_tree::Rect)> {
        for (pane_id, rect) in &self.last_pane_layouts {
            if px >= rect.x && px <= rect.x + rect.width && py >= rect.y && py <= rect.y + rect.height {
                return Some((*pane_id, *rect));
            }
        }
        None
    }

    /// Detect multi-click based on timing and pane
    fn update_click_state(&mut self, pane_id: usize) -> usize {
        const DOUBLE_CLICK_THRESHOLD_MS: u128 = 500;
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(self.last_click_time).as_millis();
        if elapsed < DOUBLE_CLICK_THRESHOLD_MS && pane_id == self.last_click_pane_id {
            self.click_count = self.click_count.saturating_add(1).min(3);
        } else {
            self.click_count = 1;
        }
        self.last_click_time = now;
        self.last_click_pane_id = pane_id;
        self.click_count
    }

    /// Handle mouse button press down at coordinates (px, py)
    pub fn handle_mouse_down(&mut self, px: f64, py: f64, button: xilem::masonry::core::PointerButton, shift: bool, alt: bool, ctrl: bool) {
        // 0a. Close-workspace confirmation is modal: it swallows every click.
        if self.pending_group_close.is_some() {
            let hit = self
                .confirm_items
                .iter()
                .find(|(_, rect)| {
                    px >= rect.x && px <= rect.x + rect.width && py >= rect.y && py <= rect.y + rect.height
                })
                .map(|(action, _)| *action);
            match hit {
                Some(crate::terminal_render::ConfirmAction::Confirm) => self.confirm_close_group(),
                // Cancel, and any click outside the panel: closing a workspace
                // is not something to do by accident.
                Some(crate::terminal_render::ConfirmAction::Cancel) | None => self.cancel_close_group(),
            }
            return;
        }

        // 0. SSH manager is modal: a click connects a host, focuses a form
        // field or picks a key; anything else is swallowed.
        if self.show_ssh {
            use crate::terminal_render::SshMode;
            let within = |rect: &crate::pane_tree::Rect| {
                px >= rect.x && px <= rect.x + rect.width && py >= rect.y && py <= rect.y + rect.height
            };
            match self.ssh_mode {
                SshMode::Browse => {
                    let hit = self
                        .ssh_items
                        .iter()
                        .find(|(_, rect)| within(rect))
                        .map(|(path, _)| path.clone());
                    if let Some(path) = hit {
                        if let Some(index) = self.ssh_visible_hosts().iter().position(|p| p == &path) {
                            self.ssh_cursor = index;
                        }
                        self.connect_ssh(&path);
                    }
                }
                SshMode::HostForm => {
                    let hit = self
                        .ssh_form_items
                        .iter()
                        .find(|(_, rect)| within(rect))
                        .map(|(index, _)| *index);
                    if let Some(index) = hit {
                        self.ssh_form_focus_field(index);
                    }
                }
                SshMode::KeyPicker => {
                    let hit = self
                        .ssh_key_items
                        .iter()
                        .find(|(_, rect)| within(rect))
                        .map(|(index, _)| *index);
                    if let Some(index) = hit {
                        self.ssh_key_cursor = index;
                        self.ssh_pick_key();
                    }
                }
                SshMode::Password | SshMode::Unlock => {}
            }
            return;
        }

        // 0b. Command overlays are modal: they swallow every click.
        if self.close_command_info() {
            return;
        }
        if self.show_command {
            let hit = self
                .command_items
                .iter()
                .find(|(_, rect)| {
                    px >= rect.x && px <= rect.x + rect.width && py >= rect.y && py <= rect.y + rect.height
                })
                .map(|(action, _)| *action);
            match hit {
                Some(action) => self.run_command(action, ""),
                // A click outside the list keeps the palette open.
                None => {}
            }
            return;
        }

        // 0b. System settings overlay is modal: it swallows every click.
        if self.show_settings {
            let hit = self
                .settings_items
                .iter()
                .find(|(_, rect)| {
                    px >= rect.x && px <= rect.x + rect.width && py >= rect.y && py <= rect.y + rect.height
                })
                .map(|(action, _)| *action);
            match hit {
                Some(action) => self.apply_settings_action(action),
                // Any click outside a control dismisses the overlay.
                None => self.close_settings(),
            }
            return;
        }

        // 1. Scrollbar: pressing anywhere on the track takes the pointer and
        // starts a thumb drag, so it must win over selection, mouse reporting
        // and focus. Pressing outside the thumb additionally pages the view.
        if let Some(scrollbar) = self.scrollbars.iter().copied().find(|sb| sb.contains(px, py)) {
            self.focus_pane_by_id(scrollbar.pane_id);
            let base_offset = self.pane_scroll_offset(scrollbar.pane_id);
            self.scrollbar_drag = Some(ScrollbarDrag {
                pane_id: scrollbar.pane_id,
                start_y: py,
                movable: (scrollbar.track_h - scrollbar.thumb_h).max(1.0),
                max_scroll: scrollbar.max_scroll,
                base_offset,
                applied: base_offset,
            });
            // Capture the pointer at the OS level so the drag keeps tracking
            // after the cursor leaves the window.
            crate::win_util::capture_mouse();
            if !scrollbar.thumb_contains(py) {
                // Track press: page the viewport, towards history when the click
                // was above the thumb and towards the active area when below.
                let page = self.pane_viewport_rows(scrollbar.pane_id).saturating_sub(1).max(1) as i32;
                let delta = if py < scrollbar.thumb_y { page } else { -page };
                self.scroll_pane_by_id(scrollbar.pane_id, delta);
                // Keep the drag baseline in step with the page we just applied.
                if let Some(drag) = self.scrollbar_drag.as_mut() {
                    let moved = (drag.base_offset + f64::from(delta)).clamp(0.0, drag.max_scroll);
                    drag.base_offset = moved;
                    drag.applied = moved;
                }
            }
            self.redraw_counter += 1;
            return;
        }
        self.scrollbar_drag = None;

        // 1b. Split divider: pressing it starts resizing its split. It wins
        // over pane clicks, exactly like the scrollbar does.
        let mut split_hit = None;
        if self.split_drag.is_none() {
            if let Some(group) = self.active_group() {
                // Splitters are published by the frame that laid the tab out,
                // so a stale list without an active tab is not trusted.
                if group.tabs.get(group.active_tab_index).is_some() {
                    if let Some(split) = self
                        .splitters
                        .iter()
                        .copied()
                        .find(|split| split.contains(px, py))
                    {
                        split_hit = Some((group.active_tab_index, split));
                    }
                }
            }
        }
        self.split_drag = split_hit.map(|(tab_index, split)| SplitDrag {
            split: split.split,
            tab_index,
            direction: split.direction,
            total: split.total,
            start_x: px,
            start_y: py,
            start_ratio: split.ratio,
        });
        if self.split_drag.is_some() {
            // Capture the pointer at the OS level so the drag keeps tracking
            // after the cursor leaves the window.
            crate::win_util::capture_mouse();
            self.redraw_counter += 1;
            return;
        }

        // 2. Check if clicked a pane's top-right floating close button (if split panes are present)
        let mut clicked_close_pane_id = None;
        if let Some(group) = self.groups.get(self.active_group_index) {
            if let Some(tab) = group.tabs.get(group.active_tab_index) {
                if tab.pane_tree.pane_count() > 1 {
                    for (pane_id, rect) in &self.last_pane_layouts {
                        let cb_x_min = rect.x + rect.width - 32.0;
                        let cb_x_max = rect.x + rect.width;
                        let cb_y_min = rect.y;
                        let cb_y_max = rect.y + 32.0;
                        if px >= cb_x_min && px <= cb_x_max && py >= cb_y_min && py <= cb_y_max {
                            clicked_close_pane_id = Some(*pane_id);
                            break;
                        }
                    }
                }
            }
        }

        if let Some(pane_id) = clicked_close_pane_id {
            self.focus_pane_by_id(pane_id);
            self.close_pane();
            return;
        }

        // 2. Normal pane focus & selection/paste click
        let clicked = self.find_pane_at(px, py);
        if let Some((pane_id, rect)) = clicked {
            self.focus_pane_by_id(pane_id);
            // Ctrl+Click opens a link before anything else sees the press: the
            // link wins even inside a mouse-tracking app, and no local
            // selection starts.
            if ctrl && button == xilem::masonry::core::PointerButton::Primary {
                if let Some(link) = self.link_at_pos(pane_id, rect, px, py) {
                    self.clear_link_hover();
                    self.hover_link_cell = None;
                    // A link click is not a selection: drop any old one so the
                    // release handler does not copy it to the clipboard.
                    if let Some(pane) = self.active_pane_mut() {
                        pane.terminal.clear_selection();
                    }
                    self.drag_selection_focus = None;
                    self.open_link(link.url);
                    return;
                }
            }
            // Capture the mouse for any primary press so a drag keeps receiving
            // moves — and its release — after the cursor leaves the window.
            if button == xilem::masonry::core::PointerButton::Primary {
                crate::win_util::capture_mouse();
            }
            let btn_id = pointer_btn_id(button);

            // If the hosted app captures the mouse (and Shift isn't held to bypass),
            // report the press to the PTY and skip local selection.
            if self.try_report_press(pane_id, rect, px, py, btn_id, shift, alt, ctrl) {
                return;
            }

            // Determine click count for word/line selection (Primary button only)
            let click_count = if button == xilem::masonry::core::PointerButton::Primary {
                self.update_click_state(pane_id)
            } else {
                1
            };

            if let Some(group) = self.groups.get_mut(self.active_group_index) {
                if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                    if let Some((pane, _)) = tab.pane_tree.find_mut(pane_id) {
                        let cols = pane.terminal.grid_cols();
                        let rows = pane.terminal.grid_rows();

                        let col = (((px - rect.x) / self.cell_w).floor().max(0.0) as usize)
                            .min(cols.saturating_sub(1));
                        let row = (((py - rect.y) / self.cell_h).floor().max(0.0) as usize)
                            .min(rows.saturating_sub(1));

                        if button == xilem::masonry::core::PointerButton::Primary {
                            match click_count {
                                2 => pane.terminal.start_word_selection(row as i32, col),
                                3 => pane.terminal.start_line_selection(row as i32, col),
                                _ => pane.terminal.start_selection(row as i32, col),
                            }
                            self.drag_selection_focus = Some((row as i32, col));
                            self.redraw_counter += 1;
                        } else if button == xilem::masonry::core::PointerButton::Secondary {
                            // Right click -> Paste clipboard content
                            if let Some(ref mut clip) = self.clipboard {
                                if let Ok(text) = clip.get_contents() {
                                    let _ = pane.terminal.paste_text(&text);
                                }
                            }
                            pane.terminal.clear_selection();
                            self.drag_selection_focus = None;
                            self.redraw_counter += 1;
                        }
                    }
                }
            }
        }
    }

    /// If `pane_id`'s app captures the mouse, report a press and return true.
    fn try_report_press(
        &mut self,
        pane_id: PaneId,
        rect: crate::pane_tree::Rect,
        px: f64,
        py: f64,
        btn_id: u8,
        shift: bool,
        alt: bool,
        ctrl: bool,
    ) -> bool {
        if shift {
            return false;
        }
        // The right button is amux's paste, so a mouse-capturing app never sees
        // it: reporting it would swallow every paste inside a TUI.
        if btn_id == 1 {
            return false;
        }
        if let Some(group) = self.groups.get_mut(self.active_group_index) {
            if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                if let Some((pane, _)) = tab.pane_tree.find_mut(pane_id) {
                    if pane.terminal.mouse_is_reporting() {
                        let gx = (px - rect.x).max(0.0) as f32;
                        let gy = (py - rect.y).max(0.0) as f32;
                        pane.terminal.mouse_report(btn_id, 0, true, gx, gy, shift, alt, ctrl);
                        self.mouse_down_btn = Some(btn_id);
                        self.redraw_counter += 1;
                        return true;
                    }
                }
            }
        }
        false
    }

    // ─── Scrollbar dragging ───

    /// Move the dragged thumb to follow the pointer and scroll its pane.
    ///
    /// Everything is derived from the snapshot taken at grab time, so no engine
    /// query happens per mouse move. Sub-row steps are carried in `applied`
    /// instead of being dropped, which keeps slow drags continuous.
    ///
    /// Returns whether the pane actually scrolled.
    fn update_scrollbar_drag(&mut self, drag: ScrollbarDrag, py: f64) -> bool {
        if drag.max_scroll <= 0.0 {
            return false;
        }
        let travelled = (py - drag.start_y) / drag.movable * drag.max_scroll;
        // Ghostty's scrollbar offset counts from the top of the scrollback, so
        // the tail of the track is the live end. `scroll_viewport` takes a
        // positive delta for scrolling up into history, i.e. for decreasing
        // the offset, so the step is the negative of the remaining distance.
        let target = (drag.base_offset + travelled).clamp(0.0, drag.max_scroll);
        let step = (drag.applied - target).round() as i32;
        if step == 0 {
            return false;
        }
        self.scroll_pane_by_id(drag.pane_id, step);
        if let Some(drag) = self.scrollbar_drag.as_mut() {
            drag.applied -= f64::from(step);
        }
        self.redraw_counter += 1;
        true
    }

    /// Divider drag: move the split's ratio with the pointer.
    ///
    /// The ratio follows the pointer's travel from the press, measured against
    /// the split's own length, so grabbing the handle off its centre does not
    /// jump the divider. It is clamped so neither side collapses.
    ///
    /// Returns whether the layout changed.
    fn update_split_drag(&mut self, drag: SplitDrag, px: f64, py: f64) -> bool {
        // Smallest share a side may keep, in pixels.
        const MIN_EXTENT: f64 = 48.0;

        let travel = match drag.direction {
            SplitDirection::Horizontal => px - drag.start_x,
            SplitDirection::Vertical => py - drag.start_y,
        };
        let total = drag.total.max(1.0);
        let min = (MIN_EXTENT / total).min(0.45);
        let ratio = (drag.start_ratio + travel / total).clamp(min, 1.0 - min);
        // Clamped at either end the divider stops moving; a move that cannot
        // change the layout must not queue a repaint (and a PTY resize).
        let current = self
            .splitters
            .iter()
            .find(|split| split.split == drag.split)
            .map(|split| split.ratio);
        if current.is_some_and(|current| (current - ratio).abs() < 1e-6) {
            return false;
        }
        let group_index = self.active_group_index;
        let Some(tab) = self
            .groups
            .get_mut(group_index)
            .and_then(|group| group.tabs.get_mut(drag.tab_index))
        else {
            return false;
        };
        if !tab.pane_tree.set_ratio(drag.split, ratio) {
            return false;
        }
        self.redraw_counter += 1;
        true
    }

    /// Drop every in-flight drag (thumb, splitter, selection edge scroll), e.g.
    /// when the window loses the pointer.
    pub fn cancel_drag(&mut self) {
        self.scrollbar_drag = None;
        self.split_drag = None;
        self.drag_selection_focus = None;
        self.set_auto_scroll(None);
        self.hover_link_cell = None;
        self.clear_link_hover();
        crate::win_util::release_mouse();
        self.redraw_counter += 1;
        self.wake();
    }

    // ─── Edge auto-scroll (selection dragged outside a pane) ───

    /// Arm or disarm edge auto-scroll from a selection drag position.
    ///
    /// Triggered only past the pane's first/last row, so the scrollback scrolls
    /// while the user keeps the button down outside it. Returns whether the
    /// armed state changed.
    fn update_edge_auto_scroll(&mut self, pane_id: PaneId, rect: &crate::pane_tree::Rect, py: f64) -> bool {
        const EDGE_MARGIN: f64 = 6.0;
        let overflow_up = (rect.y + EDGE_MARGIN - py).max(0.0);
        let overflow_down = (py - (rect.y + rect.height - EDGE_MARGIN)).max(0.0);

        let armed = if overflow_up > 0.0 {
            Some((overflow_up, 1))
        } else if overflow_down > 0.0 {
            Some((overflow_down, -1))
        } else {
            None
        };

        match armed {
            // Ramp with distance: a row per tick at the edge, up to ten.
            Some((overflow, sign)) => {
                let step = ((1.0 + overflow / 30.0).floor() as i32).clamp(1, 10) * sign;
                self.set_auto_scroll(Some(AutoScroll { pane_id, step }))
            }
            None => self.set_auto_scroll(None),
        }
    }

    /// Set the auto-scroll state, keeping the timer's flag in sync. Returns
    /// whether the armed state changed.
    fn set_auto_scroll(&mut self, auto: Option<AutoScroll>) -> bool {
        let changed = self.auto_scroll.is_some() != auto.is_some();
        self.auto_scroll = auto;
        self.auto_scroll_active
            .store(auto.is_some(), std::sync::atomic::Ordering::Relaxed);
        if changed {
            self.redraw_counter += 1;
        }
        changed
    }

    /// One timer tick: scroll the pane by one auto-scroll step.
    ///
    /// The engine clamps at the ends of the scrollback, and the selection is
    /// content-anchored, so scrolling extends what is selected.
    pub fn apply_auto_scroll(&mut self) {
        let Some(auto) = self.auto_scroll else {
            return;
        };
        self.scroll_pane_by_id(auto.pane_id, auto.step);
        self.redraw_counter += 1;
    }

    /// Scroll a specific pane by `delta_lines` (positive = up into history).
    fn scroll_pane_by_id(&mut self, pane_id: PaneId, delta_lines: i32) {
        for group in &mut self.groups {
            for tab in &mut group.tabs {
                if let Some((pane, _)) = tab.pane_tree.find_mut(pane_id) {
                    pane.terminal.scroll_viewport(delta_lines);
                    self.redraw_counter += 1;
                    return;
                }
            }
        }
    }

    /// Visible rows of a pane's viewport (used as the track-click page size).
    fn pane_viewport_rows(&self, pane_id: PaneId) -> usize {
        self.find_pane(pane_id).map_or(0, |pane| pane.terminal.grid_rows())
    }

    /// Current scroll offset of a pane, in rows from the top of the scrollback.
    fn pane_scroll_offset(&self, pane_id: PaneId) -> f64 {
        self.find_pane(pane_id).map_or(0.0, |pane| pane.terminal.scrollbar_state().1 as f64)
    }

    /// Look up a pane by id across all groups and tabs.
    fn find_pane(&self, pane_id: PaneId) -> Option<&Pane> {
        self.groups
            .iter()
            .flat_map(|group| group.tabs.iter())
            .find_map(|tab| tab.pane_tree.find(pane_id).map(|(pane, _)| pane))
    }

    /// Handle mouse move/dragging at coordinates (px, py)
///
/// Returns whether the view actually changed. A move that changes nothing
/// visible (a pointer travelling over blank terminal space) must not ask for a
/// repaint: a repaint re-records and re-renders the entire grid.
pub fn handle_mouse_move(&mut self, px: f64, py: f64, is_dragging: bool, shift: bool, alt: bool, ctrl: bool) -> bool {
        let mut changed = false;
        let hover_moved = self.hover_pos != Some((px, py));
        if hover_moved {
            self.hover_pos = Some((px, py));
            // Hover only shows up in the settings overlay and the split-pane
            // close buttons, so everywhere else the move is invisible.
            changed |= self.hover_affects_paint();
        }

        // Ctrl turns the pointer into a link probe: hovering a link underlines
        // it so a Ctrl+Click is predictable. A drag or a scrollbar/splitter
        // grab is not a link probe.
        let probing = ctrl && !is_dragging
            && self.scrollbar_drag.is_none()
            && self.split_drag.is_none();
        changed |= self.update_link_hover(px, py, probing);

        // Scrollbar drag takes precedence over the widget's own drag state: it
        // is driven by `scrollbar_drag`, which outlives the press that set it.
        if let Some(drag) = self.scrollbar_drag {
            return changed | self.update_scrollbar_drag(drag, py);
        }
        // A splitter drag outlives its press the same way.
        if let Some(drag) = self.split_drag {
            return changed | self.update_split_drag(drag, px, py);
        }
        if !is_dragging {
            return changed;
        }

        // When the app captures the mouse, report drag motion instead of selecting.
        if self.try_report_motion(px, py, shift, alt, ctrl) {
            return true;
        }

        let active_id = if let Some(pane) = self.active_pane() {
            pane.id
        } else {
            return changed;
        };

        let active_rect = if let Some((_, r)) = self.last_pane_layouts.iter().find(|(id, _)| *id == active_id) {
            *r
        } else {
            return changed;
        };

        if let Some(group) = self.groups.get_mut(self.active_group_index) {
            for tab in &mut group.tabs {
                if let Some((pane, _)) = tab.pane_tree.find_mut(active_id) {
                    let cols = pane.terminal.grid_cols();
                    let rows = pane.terminal.grid_rows();

                    let col = (((px - active_rect.x) / self.cell_w).floor().max(0.0) as usize)
                        .min(cols.saturating_sub(1));
                    let row = (((py - active_rect.y) / self.cell_h).floor().max(0.0) as usize)
                        .min(rows.saturating_sub(1));

                    // Dragging inside the cell the selection already ends in
                    // cannot change what is on screen.
                    let focus = (row as i32, col);
                    if self.drag_selection_focus != Some(focus) {
                        self.drag_selection_focus = Some(focus);
                        pane.terminal.update_selection(row as i32, col);
                        changed = true;
                    }
                    break;
                }
            }
        }

        // Dragging the selection past a pane's rows keeps the view scrolling.
        changed | self.update_edge_auto_scroll(active_id, &active_rect, py)
    }

    /// Whether the current pointer position changes what is painted: the
    /// settings overlay highlights the chip under the pointer, and split panes
    /// highlight their close button.
    fn hover_affects_paint(&self) -> bool {
        self.show_settings
            || self.show_command
            || self.show_command_help
            || self.show_command_version
            || self.show_ssh
            || self.pending_group_close.is_some()
            || self.last_pane_layouts.len() > 1
    }

    /// Terminal row and column under a pointer position inside a pane.
    fn cell_in(
        &self,
        rect: crate::pane_tree::Rect,
        px: f64,
        py: f64,
        cols: usize,
        rows: usize,
    ) -> (i32, usize) {
        let col = (((px - rect.x) / self.cell_w).floor().max(0.0) as usize)
            .min(cols.saturating_sub(1));
        let row = (((py - rect.y) / self.cell_h).floor().max(0.0) as usize)
            .min(rows.saturating_sub(1));
        (row as i32, col)
    }

    /// The link under a pointer position, if the pane's output has one there.
    fn link_at_pos(
        &self,
        pane_id: PaneId,
        rect: crate::pane_tree::Rect,
        px: f64,
        py: f64,
    ) -> Option<crate::links::LinkSpan> {
        let pane = self.find_pane(pane_id)?;
        let cols = pane.terminal.grid_cols();
        let rows = pane.terminal.grid_rows();
        let (row, col) = self.cell_in(rect, px, py, cols, rows);
        pane.terminal.link_at(row as usize, col)
    }

    /// Re-probe the link under the pointer while Ctrl is held.
    ///
    /// The engine query only runs when the pointer enters a new cell; a move
    /// inside the same cell cannot change the answer. Returns whether the
    /// picture changed (the underline is shown or hidden).
    fn update_link_hover(&mut self, px: f64, py: f64, probing: bool) -> bool {
        if !probing {
            self.hover_link_cell = None;
            return self.clear_link_hover();
        }
        let Some((pane_id, rect)) = self.find_pane_at(px, py) else {
            self.hover_link_cell = None;
            return self.clear_link_hover();
        };
        let Some(pane) = self.find_pane(pane_id) else {
            self.hover_link_cell = None;
            return self.clear_link_hover();
        };
        let cols = pane.terminal.grid_cols();
        let rows = pane.terminal.grid_rows();
        let (row, col) = self.cell_in(rect, px, py, cols, rows);
        if self.hover_link_cell == Some((pane_id, row, col)) {
            return false;
        }
        // The borrowed pane ends with this query; the bookkeeping below mutates
        // the app, so it must come after the last use of `pane`.
        let link = pane
            .terminal
            .link_at(row as usize, col)
            .map(|link| HoverLink {
                pane_id,
                row,
                start_col: link.start_col,
                end_col: link.end_col,
                url: link.url,
            });
        self.hover_link_cell = Some((pane_id, row, col));
        let changed = link != self.hover_link;
        self.hover_link = link;
        if changed {
            crate::terminal_keyboard::set_link_hover(self.hover_link.is_some());
        }
        changed
    }

    /// Drop the hovered link (the pointer left it, or Ctrl was released).
    fn clear_link_hover(&mut self) -> bool {
        if self.hover_link.take().is_some() {
            crate::terminal_keyboard::set_link_hover(false);
            true
        } else {
            false
        }
    }

    /// Hand an accepted URL to the desktop's browser / mail client.
    fn open_link(&mut self, url: String) {
        if crate::links::is_openable(&url) {
            crate::win_util::open_url(&url);
            self.status_message = format!("Opened {}", shorten_url(&url));
        } else {
            self.status_message = format!("Refused link {}", shorten_url(&url));
        }
        self.redraw_counter += 1;
    }

    /// Handle mouse button release up at coordinates (px, py)
    pub fn handle_mouse_up(&mut self, px: f64, py: f64, button: xilem::masonry::core::PointerButton, shift: bool, alt: bool, ctrl: bool) {
        let btn_id = pointer_btn_id(button);
        self.mouse_down_btn = None;
        // Releasing the button ends any drag and edge auto-scroll, wherever the
        // pointer is.
        self.scrollbar_drag = None;
        self.split_drag = None;
        self.drag_selection_focus = None;
        self.set_auto_scroll(None);
        crate::win_util::release_mouse();

        // When the app captures the mouse, report the release and skip copy-on-select.
        if self.try_report_release(px, py, btn_id, shift, alt, ctrl) {
            return;
        }

        if button == xilem::masonry::core::PointerButton::Primary {
            let active_id = if let Some(pane) = self.active_pane() {
                pane.id
            } else {
                return;
            };

            if let Some(group) = self.groups.get_mut(self.active_group_index) {
                if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                    if let Some((pane, _)) = tab.pane_tree.find_mut(active_id) {
                        if let Some(selected_text) = pane.terminal.selection_to_string() {
                            if !selected_text.is_empty() {
                                if let Some(ref mut clip) = self.clipboard {
                                    let _ = clip.set_contents(selected_text);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Scroll wheel: report to the app if it captures the mouse, else scrollback.
    pub fn handle_scroll(&mut self, delta_lines: i32, px: f64, py: f64, shift: bool, alt: bool, ctrl: bool) {
        // The settings overlay owns the screen while it is open, and a picker
        // list is longer than the panel: the wheel scrolls that list rather
        // than the terminal behind the modal.
        if self.show_settings {
            self.scroll_picker(-delta_lines);
            return;
        }
        // The command overlays own the screen while open.
        if self.show_command || self.show_command_help || self.show_command_version {
            return;
        }
        // The SSH manager scrolls its own tree, not the terminal behind it.
        if self.show_ssh {
            if self.ssh_mode != crate::terminal_render::SshMode::Browse {
                return;
            }
            let rows = self.ssh_store.entries(&self.ssh_input).len();
            let visible = crate::terminal_render::PICKER_VISIBLE;
            let max = rows.saturating_sub(visible);
            let next = (self.ssh_scroll as i32 - delta_lines).clamp(0, max as i32) as usize;
            if next != self.ssh_scroll {
                self.ssh_scroll = next;
                self.redraw_counter += 1;
                self.wake();
            }
            return;
        }
        if !shift {
            if let Some(active_id) = self.active_pane().map(|p| p.id) {
                let rect = self
                    .last_pane_layouts
                    .iter()
                    .find(|(id, _)| *id == active_id)
                    .map(|(_, r)| *r);
                if let Some(rect) = rect {
                    if let Some(group) = self.groups.get_mut(self.active_group_index) {
                        if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                            if let Some((pane, _)) = tab.pane_tree.find_mut(active_id) {
                                if pane.terminal.mouse_is_reporting() {
                                    let gx = (px - rect.x).max(0.0) as f32;
                                    let gy = (py - rect.y).max(0.0) as f32;
                                    let btn = if delta_lines > 0 { 3 } else { 4 };
                                    pane.terminal.mouse_report(btn, 0, false, gx, gy, shift, alt, ctrl);
                                    self.redraw_counter += 1;
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }
        self.scroll_terminal(delta_lines);
    }

    /// Report a drag motion event if the active pane's app captures the mouse.
    fn try_report_motion(&mut self, px: f64, py: f64, shift: bool, alt: bool, ctrl: bool) -> bool {
        if shift {
            return false;
        }
        let btn = match self.mouse_down_btn {
            Some(b) => b,
            None => return false,
        };
        let active_id = match self.active_pane() {
            Some(p) => p.id,
            None => return false,
        };
        let rect = match self
            .last_pane_layouts
            .iter()
            .find(|(id, _)| *id == active_id)
        {
            Some((_, r)) => *r,
            None => return false,
        };
        if let Some(group) = self.groups.get_mut(self.active_group_index) {
            if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                if let Some((pane, _)) = tab.pane_tree.find_mut(active_id) {
                    if pane.terminal.mouse_is_reporting() {
                        let gx = (px - rect.x).max(0.0) as f32;
                        let gy = (py - rect.y).max(0.0) as f32;
                        pane.terminal.mouse_report(btn, 2, true, gx, gy, shift, alt, ctrl);
                        self.redraw_counter += 1;
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Report a button-release event if the active pane's app captures the mouse.
    fn try_report_release(
        &mut self,
        px: f64,
        py: f64,
        btn_id: u8,
        shift: bool,
        alt: bool,
        ctrl: bool,
    ) -> bool {
        if shift {
            return false;
        }
        // Mirrors try_report_press: a right press is handled locally, so the
        // matching release must not reach the app either.
        if btn_id == 1 {
            return false;
        }
        let active_id = match self.active_pane() {
            Some(p) => p.id,
            None => return false,
        };
        let rect = match self
            .last_pane_layouts
            .iter()
            .find(|(id, _)| *id == active_id)
        {
            Some((_, r)) => *r,
            None => return false,
        };
        if let Some(group) = self.groups.get_mut(self.active_group_index) {
            if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                if let Some((pane, _)) = tab.pane_tree.find_mut(active_id) {
                    if pane.terminal.mouse_is_reporting() {
                        let gx = (px - rect.x).max(0.0) as f32;
                        let gy = (py - rect.y).max(0.0) as f32;
                        pane.terminal.mouse_report(btn_id, 1, false, gx, gy, shift, alt, ctrl);
                        self.redraw_counter += 1;
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Settings that belong in `config.toml`, taken from the live state.
    fn config_snapshot(&self) -> Config {
        let mut cfg = self.user_config.clone();
        cfg.font_size = self.font_size;
        cfg.font = self.font_name.clone();
        cfg.theme = crate::theme::active_name();
        // Before the first layout the window reports (0, 0); keep the size from
        // the file rather than clamping the saved geometry to the minimum.
        if self.window_size.0 > 0.0 && self.window_size.1 > 0.0 {
            cfg.window.width = self.window_size.0.max(100.0);
            cfg.window.height = self.window_size.1.max(100.0);
        }
        cfg.window.maximized = self.window_maximized;
        cfg
    }

    /// Persist immediately after a settings change, so a crash or a forced
    /// kill does not undo it. The window position is refreshed here too.
    pub fn persist_config(&mut self) {
        let mut cfg = self.config_snapshot();
        if let Some(position) = crate::win_util::get_window_position() {
            cfg.window.position = Some(position);
        }
        self.write_config(&cfg);
    }

    /// Save on exit, when the caller has just read the final window geometry.
    pub fn save_config(&mut self, position: Option<crate::config::WindowPosition>) {
        let mut cfg = self.config_snapshot();
        // An unreadable window keeps the last stored position rather than
        // erasing it.
        cfg.window.position = position.or_else(|| cfg.window.position.clone());
        self.write_config(&cfg);
    }

    fn write_config(&mut self, cfg: &Config) {
        match cfg.save() {
            Ok(()) => log::debug!("Saved config to {:?}", Config::path()),
            Err(e) => {
                log::warn!("Failed to save config to {:?}: {e}", Config::path());
                self.status_message = format!("Config save failed: {e}");
            }
        }
    }

    /// Focus pane directionally (left, right, up, down)
    pub fn focus_pane_directionally(&mut self, direction: &str) {
        // println!("DEBUG: focus_pane_directionally: {}", direction);
        let active_id = if let Some(pane) = self.active_pane() {
            pane.id
        } else {
            return;
        };

        // Find active pane's rect
        let active_rect = if let Some((_, r)) = self.last_pane_layouts.iter().find(|(id, _)| *id == active_id) {
            *r
        } else {
            return;
        };

        let cx_a = active_rect.x + active_rect.width / 2.0;
        let cy_a = active_rect.y + active_rect.height / 2.0;

        let mut best_pane_id = None;
        let mut best_score = f64::MAX;

        for (pane_id, rect) in &self.last_pane_layouts {
            if *pane_id == active_id {
                continue;
            }
            let cx_p = rect.x + rect.width / 2.0;
            let cy_p = rect.y + rect.height / 2.0;

            let dx = cx_p - cx_a;
            let dy = cy_p - cy_a;

            let matches = match direction {
                "left" => dx < -1.0,
                "right" => dx > 1.0,
                "up" => dy < -1.0,
                "down" => dy > 1.0,
                _ => false,
            };

            if matches {
                let score = match direction {
                    "left" => -dx + 2.0 * dy.abs(),
                    "right" => dx + 2.0 * dy.abs(),
                    "up" => -dy + 2.0 * dx.abs(),
                    "down" => dy + 2.0 * dx.abs(),
                    _ => f64::MAX,
                };
                if score < best_score {
                    best_score = score;
                    best_pane_id = Some(*pane_id);
                }
            }
        }

        if let Some(pane_id) = best_pane_id {
            // Activate the new pane
            if let Some(group) = self.groups.get_mut(self.active_group_index) {
                if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                    if tab.active_pane_id != pane_id {
                        // Deactivate old active pane
                        if let Some((old_pane, _)) = tab.pane_tree.find_mut(tab.active_pane_id) {
                            old_pane.set_active(false);
                        }
                        // Activate clicked pane
                        if let Some((new_pane, _)) = tab.pane_tree.find_mut(pane_id) {
                            new_pane.set_active(true);
                            tab.active_pane_id = pane_id;
                            self.status_message = format!("Focused pane {}", pane_id);
                            self.redraw_counter += 1;
                        }
                    }
                }
            }
        }
    }
}

/// Map a masonry pointer button to the adapter's btn_id (0=left,1=right,2=middle,255=other).
fn pointer_btn_id(button: xilem::masonry::core::PointerButton) -> u8 {
    use xilem::masonry::core::PointerButton::*;
    match button {
        Primary => 0,
        Secondary => 1,
        Auxiliary => 2,
        _ => 255,
    }
}

/// Keep a link out of a long status line.
fn shorten_url(url: &str) -> String {
    const MAX: usize = 64;
    if url.chars().count() <= MAX {
        return url.to_string();
    }
    let mut short: String = url.chars().take(MAX).collect();
    short.push('…');
    short
}

