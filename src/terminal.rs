use libghostty_vt::key::Mods;
use crate::links::LinkSpan;
use libghostty_vt::mouse::{
    Action as MouseAction, Button as MouseButton, Encoder as MouseEncoder, EncoderSize,
    Event as MouseEvent, Position as MousePosition,
};
use libghostty_vt::render::{CellIterator, RenderState, RowIterator};
use libghostty_vt::selection::{FormatOptions, SelectLineOptions, SelectWordOptions, Selection};
use crate::shell::Shell;
use crate::theme::Theme;
use libghostty_vt::paste;
use libghostty_vt::terminal::{
    Mode, Options as TerminalOptions, Point, PointCoordinate, ScrollViewport,
};
use libghostty_vt::Terminal as GhosttyTerminal;
use portable_pty::{MasterPty, PtySize};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::sync::Mutex;
use std::thread;

/// Terminal configuration
#[derive(Clone)]
pub struct TerminalConfig {
    pub rows: u16,
    pub cols: u16,
    pub cell_width: u16,
    pub cell_height: u16,
    /// Initial working directory for spawned shells (from `amux <path>`).
    pub working_dir: Option<std::path::PathBuf>,
    /// The shell a pane spawns with.
    pub shell: Shell,
    /// An explicit program to spawn instead of the shell (e.g. `ssh <host>`
    /// for the `/ssh` command). When set, it overrides [`Self::shell`].
    pub command: Option<Vec<String>>,
    /// Password to type when ssh asks for one. Kept out of the persisted
    /// config; only a per-spawn clone carries it.
    pub password: Option<String>,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            rows: 30,
            cols: 80,
            cell_width: 10,
            cell_height: 28,
            working_dir: None,
            shell: Shell::default(),
            command: None,
            password: None,
        }
    }
}

/// Mark the grid dirty and wake the UI at most once per undrained batch.
///
/// `needs_redraw` doubles as the coalescing flag: it stays set until
/// [`Terminal::check_and_clear_redraw`] drains the channel. When no proxy is
/// installed yet the wake has nowhere to go, so the flag has to be replayed
/// once one is — see [`Terminal::set_redraw_notifier`].
fn request_redraw(
    needs_redraw: &Mutex<bool>,
    notifier: &Mutex<Option<xilem::core::MessageProxy<()>>>,
) {
    let already_pending = {
        let mut needs = needs_redraw.lock().unwrap();
        std::mem::replace(&mut *needs, true)
    };
    if !already_pending {
        if let Some(proxy) = &*notifier.lock().unwrap() {
            let _ = proxy.message(());
        }
    }
}

const MAX_SCROLLBACK: usize = 10000;

/// Hand a colour scheme to the engine, which then is the single source of
/// truth for the pane's colours (OSC 4/10/11 keep working on top of it).
fn apply_theme(term: &mut GhosttyTerminal<'_, '_>, theme: &Theme) {
    term.set_default_fg_color(Some(theme.fg)).expect("set default fg");
    term.set_default_bg_color(Some(theme.bg)).expect("set default bg");
    term.set_default_cursor_color(Some(theme.cursor))
        .expect("set default cursor");
    term.set_default_color_palette(Some(theme.palette()))
        .expect("set palette");
}

/// Ghostty engine + render state, owned by the UI thread.
pub(crate) struct Engine {
    pub term: GhosttyTerminal<'static, 'static>,
    pub render: RenderState<'static>,
    pub rows: RowIterator<'static>,
    pub cells: CellIterator<'static>,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Closing a pane must terminate its shell, or the process leaks.
        if let Some(killer) = &mut self.child_killer {
            let _ = killer.kill();
        }
    }
}

/// Wraps libghostty-vt's Terminal with PTY I/O.
///
/// The Ghostty terminal is `!Send`, so it is owned by the UI thread inside a
/// `RefCell`. The PTY reader thread only pushes raw byte chunks through a
/// channel; the UI thread feeds them via [`Terminal::check_and_clear_redraw`].
pub struct Terminal {
    engine: RefCell<Engine>,
    pty_master: Option<Box<dyn MasterPty + Send>>,
    child_killer: Option<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
    pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    pty_rx: Arc<Mutex<mpsc::Receiver<Vec<u8>>>>,
    config: TerminalConfig,
    needs_redraw: Arc<Mutex<bool>>,
    shell_exited: Arc<AtomicBool>,
    shell_aborted: Arc<Mutex<Option<u32>>>,
    pub redraw_notifier: Arc<Mutex<Option<xilem::core::MessageProxy<()>>>>,
    pub title: Arc<Mutex<Option<String>>>,
    /// Working directory reported by the shell via OSC 7, if it does that.
    osc_pwd: Arc<Mutex<Option<String>>>,
    /// Live shell process id, used to read its current directory.
    shell_pid: Option<u32>,
    /// Password to answer an ssh prompt with, taken once.
    pending_password: Mutex<Option<String>>,
    /// Tail of recent PTY output, scanned for a password prompt.
    password_scan: Mutex<String>,
    sel_anchor: Option<Point>,
}

impl Terminal {
    pub fn new(config: &TerminalConfig) -> Self {
        let needs_redraw = Arc::new(Mutex::new(false));
        let shell_exited = Arc::new(AtomicBool::new(false));
        let shell_aborted = Arc::new(Mutex::new(None));
        let title = Arc::new(Mutex::new(None));
        let osc_pwd: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let redraw_notifier: Arc<Mutex<Option<xilem::core::MessageProxy<()>>>> =
            Arc::new(Mutex::new(None));
        let pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>> = Arc::new(Mutex::new(None));
        let (_, rx) = mpsc::channel::<Vec<u8>>();

        let mut term = GhosttyTerminal::new(TerminalOptions {
            cols: config.cols,
            rows: config.rows,
            max_scrollback: MAX_SCROLLBACK,
        })
        .expect("failed to create ghostty terminal");

        apply_theme(&mut term, crate::theme::active());

        // Route query responses (DSR/DA/cursor reports) back to the PTY.
        {
            let writer = pty_writer.clone();
            term.on_pty_write(move |_t: &GhosttyTerminal, data: &[u8]| {
                if let Ok(mut w) = writer.lock() {
                    if let Some(w) = w.as_mut() {
                        let _ = w.write_all(data);
                        let _ = w.flush();
                    }
                }
            })
            .expect("register pty write handler");
        }

        // Mirror OSC title changes into a shared slot and wake the UI.
        {
            let title = title.clone();
            let notifier = redraw_notifier.clone();
            term.on_title_changed(move |t: &GhosttyTerminal| {
                let new = t
                    .title()
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_owned());
                let changed = match title.lock() {
                    Ok(mut cur) => {
                        if cur.as_deref() == new.as_deref() {
                            false
                        } else {
                            *cur = new;
                            true
                        }
                    }
                    Err(_) => false,
                };
                // Only a real change is worth a wake-up: the message re-records
                // and re-renders the whole grid, and shells repaint their title
                // (and send OSC 0) far more often than they actually change it.
                if changed {
                    if let Some(proxy) = &*notifier.lock().unwrap() {
                        let _ = proxy.message(());
                    }
                }
            })
            .expect("register title handler");
        }

        // Mirror OSC 7 working-directory reports. Stock Windows shells do not
        // send them, but bash/zsh (and PowerShell with shell integration) do,
        // and it costs one cached string to honour them.
        {
            let pwd = osc_pwd.clone();
            term.on_pwd_changed(move |t: &GhosttyTerminal| {
                let new = t.pwd().ok().filter(|s| !s.is_empty()).map(|s| s.to_owned());
                if let Ok(mut cur) = pwd.lock() {
                    *cur = new;
                }
            })
            .expect("register pwd handler");
        }

        let render = RenderState::new().expect("failed to create render state");
        let rows = RowIterator::new().expect("failed to create row iterator");
        let cells = CellIterator::new().expect("failed to create cell iterator");

        Self {
            engine: RefCell::new(Engine { term, render, rows, cells }),
            pty_master: None,
            child_killer: None,
            pty_writer,
            pty_rx: Arc::new(Mutex::new(rx)),
            config: config.clone(),
            needs_redraw,
            shell_exited,
            shell_aborted,
            redraw_notifier,
            title,
            osc_pwd,
            shell_pid: None,
            pending_password: Mutex::new(config.password.clone()),
            password_scan: Mutex::new(String::new()),
            sel_anchor: None,
        }
    }

    /// Borrow the engine mutably (UI-thread only).
    pub(crate) fn engine(&self) -> std::cell::RefMut<'_, Engine> {
        self.engine.borrow_mut()
    }

    /// Re-inject the colour scheme into this pane's engine.
    ///
    /// The render state is refreshed from the terminal every frame, so nothing
    /// else has to happen for the new colours to show.
    pub fn set_theme(&self, theme: &Theme) {
        let mut eng = self.engine();
        apply_theme(&mut eng.term, theme);
    }

    /// Install the proxy that wakes the UI, replaying a wake that could not be
    /// delivered earlier.
    ///
    /// The first pane spawns its shell in `App::new`, i.e. before the first
    /// frame builds the task that owns the proxy. A prompt printed in that
    /// window marks the pane dirty with nobody to tell; without this replay the
    /// coalescing flag stays set, every later wake is swallowed, and the pane
    /// sits blank until some unrelated event happens to drain it.
    pub fn set_redraw_notifier(&self, proxy: xilem::core::MessageProxy<()>) {
        *self.redraw_notifier.lock().unwrap() = Some(proxy.clone());
        // Replay anything the UI would act on that happened before the proxy
        // existed: unread PTY output, or a shell that already exited.
        let dirty = *self.needs_redraw.lock().unwrap()
            || self.shell_exited.load(Ordering::Relaxed)
            || self
                .shell_aborted
                .lock()
                .map(|code| code.is_some())
                .unwrap_or(false);
        if dirty {
            let _ = proxy.message(());
        }
    }

    /// Start a PTY shell process (e.g., zsh, bash, powershell)
    pub fn spawn_shell(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let pty_system = portable_pty::native_pty_system();

        let size = PtySize {
            rows: self.config.rows,
            cols: self.config.cols,
            pixel_width: 0,
            pixel_height: 0,
        };

        let pair = pty_system.openpty(size)?;
        let mut cmd = portable_pty::CommandBuilder::new_default_prog();
        // An explicit command is a `Vec<String>` list, e.g. `["ssh", "host"]`.
        // It overrides the pane's configured shell entirely.
        if let Some(cmd_list) = &self.config.command {
            let args: Vec<std::ffi::OsString> =
                cmd_list.iter().map(std::ffi::OsString::from).collect();
            cmd = portable_pty::CommandBuilder::from_argv(args);
        } else if let Some(program) = self.config.shell.program() {
            // The pane's configured shell wins over the platform default, so a
            // quick-launch of a specific shell actually spawns that shell.
            cmd = portable_pty::CommandBuilder::new(program);
        }
        if let Some(dir) = &self.config.working_dir {
            cmd.cwd(dir);
        }
        // A terminal emulator owns the environment of the programs it runs.
        // A GUI `.app` bundle is launched with no `TERM` at all (only a launch
        // from a terminal inherits one), and a shell without terminfo falls
        // back to a dumb line editor that echoes every keystroke twice — zsh
        // shows `aa` for one `a`. The locale matters for the same reason:
        // without a UTF-8 one, zsh measures the emoji in a starship prompt in
        // bytes and redraws at the wrong columns.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let no_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .all(|key| std::env::var_os(key).map_or(true, |value| value.is_empty()));
        if no_locale {
            cmd.env("LANG", "en_US.UTF-8");
        }
        let child = pair.slave.spawn_command(cmd)?;
        // `cd` moves the shell process' own directory, so remember its pid to
        // read the live path back for the activity-bar tooltip.
        self.shell_pid = child.process_id();
        self.child_killer = Some(child.clone_killer());
        self.pty_master = Some(pair.master);

        // On Windows the ConPTY reader never sees EOF when the shell exits,
        // so a dedicated thread waits on the child and flags termination.
        // Only a clean exit (status 0, e.g. the user typed `exit`) closes the
        // pane. A shell killed by a child TUI (e.g. opencode's parent-kill
        // bug) is an abnormal exit: keep the window alive and notify instead.
        {
            let shell_exited = self.shell_exited.clone();
            let shell_aborted = self.shell_aborted.clone();
            let redraw_notifier = self.redraw_notifier.clone();
            thread::spawn(move || {
                let mut child = child;
                match child.wait() {
                    Ok(status) if status.success() => {
                        shell_exited.store(true, Ordering::Relaxed);
                    }
                    Ok(status) => {
                        if let Ok(mut c) = shell_aborted.lock() {
                            *c = Some(status.exit_code());
                        }
                    }
                    Err(_) => {}
                }
                if let Some(proxy) = &*redraw_notifier.lock().unwrap() {
                    let _ = proxy.message(());
                }
            });
        }

        // Split reader/writer for async I/O
        let reader;
        {
            let master = self.pty_master.as_mut().expect("pty master");
            reader = master.try_clone_reader()?;
            let writer = master.take_writer()?;
            *self.pty_writer.lock().unwrap() = Some(writer);
        }

        // Background thread: read PTY output, sniff OSC notifications, and push
        // raw chunks to the UI thread which feeds them to the terminal.
        let needs_redraw = self.needs_redraw.clone();
        let redraw_notifier = self.redraw_notifier.clone();
        let pty_writer = self.pty_writer.clone();
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        self.pty_rx = Arc::new(Mutex::new(rx));

        thread::spawn(move || {
            let mut reader = reader;
            // Bigger than a pipe's usual granularity: `cat`ing a big file used
            // to wake the UI once per 4 KiB chunk, and every wake costs a
            // channel push plus a repaint of the whole grid.
            let mut buf = [0u8; 65536];
            let mut osc_parser = OscNotificationParser::new();

            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Err(_) => break,
                    Ok(bytes_read) => {
                        for byte in &buf[..bytes_read] {
                            osc_parser.advance(*byte);
                        }

                        if tx.send(buf[..bytes_read].to_vec()).is_err() {
                            break;
                        }

                        // Coalesce redraw trigger: only send message if none pending
                        request_redraw(&needs_redraw, &redraw_notifier);
                    }
                }
            }

            // PTY read broke. This is NOT proof the shell exited: ConPTY can
            // transiently break its output pipe (e.g. when a full-screen TUI
            // resets the console on exit) while the shell is still alive.
            // Only the child.wait() thread may flag shell exit. Drop the
            // writer so any pending query callbacks stop, and wake the UI.
            *pty_writer.lock().unwrap() = None;
            if let Some(proxy) = &*redraw_notifier.lock().unwrap() {
                let _ = proxy.message(());
            }
        });

        Ok(())
    }

    /// Write input to the PTY (user keystrokes)
    pub fn write_input(&mut self, data: &[u8]) -> std::io::Result<()> {
        // Typing always returns the view to the live prompt.
        self.scroll_to_bottom();
        if let Some(writer) = &mut *self.pty_writer.lock().unwrap() {
            writer.write_all(data)?;
            writer.flush()?;
        }
        Ok(())
    }

    /// Paste clipboard text into the hosted app, framed the way the app asked.
    ///
    /// The engine tracks DEC 2004, so the framing follows what the app requested:
    /// fenced when it reads a paste as one block (a Bubble Tea TUI such as
    /// opencode does), bare when it does not.
    pub fn paste_text(&mut self, text: &str) -> std::io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let bracketed = self
            .engine
            .borrow()
            .term
            .mode(Mode::BRACKETED_PASTE)
            .unwrap_or(false);
        self.write_input(&paste_bytes(text, bracketed))
    }

    /// Drain pending PTY data into the terminal and report whether a redraw is needed
    pub fn check_and_clear_redraw(&self) -> bool {
        let mut fed = false;
        {
            // One lock for the whole batch: output usually arrives in bursts,
            // and taking the channel lock per chunk showed up under heavy
            // output. No other thread takes this lock, so feeding the engine
            // while holding it cannot deadlock against the PTY writer.
            let rx = self.pty_rx.lock().unwrap();
            while let Ok(data) = rx.try_recv() {
                self.engine.borrow_mut().term.vt_write(&data);
                self.answer_password(&data);
                fed = true;
            }
        }

        let mut needs = self.needs_redraw.lock().unwrap();
        let val = *needs || fed;
        *needs = false;
        val
    }

    /// Type the stored ssh password once, when ssh asks for it.
    ///
    /// The password is not echoed: ssh turns echo off before its prompt. The
    /// scan buffer keeps a tail of recent output so a prompt split across PTY
    /// chunks is still recognised, and the password is taken only once.
    fn answer_password(&self, data: &[u8]) {
        if self
            .pending_password
            .lock()
            .map(|pending| pending.is_none())
            .unwrap_or(true)
        {
            return;
        }

        let prompt_seen = {
            let mut scan = self.password_scan.lock().unwrap();
            scan.push_str(&String::from_utf8_lossy(data));
            if scan.len() > 1024 {
                let cut = scan.len() - 1024;
                scan.drain(..cut);
            }
            let lower = scan.to_ascii_lowercase();
            looks_like_password_prompt(&lower)
        };
        if !prompt_seen {
            return;
        }

        let password = self.pending_password.lock().ok().and_then(|mut p| p.take());
        if let Some(password) = password {
            if let Some(writer) = &mut *self.pty_writer.lock().unwrap() {
                let _ = writer.write_all(password.as_bytes());
                let _ = writer.write_all(b"\r");
                let _ = writer.flush();
            }
            self.password_scan.lock().unwrap().clear();
        }
    }

    /// Whether the shell process has exited (PTY reader thread saw EOF).
    pub fn shell_exited(&self) -> bool {
        self.shell_exited.load(Ordering::Relaxed)
    }

    /// Take the abnormal shell exit code once (killed by a child TUI, etc.).
    /// The pane is kept alive so the user sees the message and closes it.
    pub fn take_shell_abort(&self) -> Option<u32> {
        let mut code = self.shell_aborted.lock().unwrap();
        code.take()
    }

    /// Append a notice line to the terminal grid (UI thread).
    pub fn print_notice(&self, text: &str) {
        let mut payload = String::from("\r\n");
        payload.push_str(text);
        self.engine.borrow_mut().term.vt_write(payload.as_bytes());
        // Going through the coalescing path matters: a bare `needs_redraw = true`
        // here would leave the flag set after the caller's repaint and suppress
        // the next PTY wake.
        request_redraw(&self.needs_redraw, &self.redraw_notifier);
    }

    /// Get the active terminal shell title
    pub fn title(&self) -> Option<String> {
        self.title.lock().unwrap().clone()
    }

    /// Whether the cursor rests on a bare prompt with nothing typed yet.
    ///
    /// This is the guard for the `/` command palette: a slash typed at an empty
    /// prompt opens the palette instead of reaching the shell, while a slash in
    /// the middle of a command line is written to the PTY as usual.
    ///
    /// A real prompt cannot be recognised without shell integration, so this
    /// looks at the text on the cursor row: it must end with one of the usual
    /// prompt markers (`$`, `%`, `#`, `>`, `❯`, …) and carry nothing after it.
    /// Output that happens to end in such a marker is harmless — the palette
    /// opens over the prompt, and Esc returns to the shell untouched.
    pub fn prompt_is_empty(&self) -> bool {
        // A full-screen TUI owns the screen; its last line is not a prompt.
        {
            let engine = self.engine.borrow();
            let alt = engine
                .term
                .mode(Mode::ALT_SCREEN)
                .or_else(|_| engine.term.mode(Mode::ALT_SCREEN_LEGACY))
                .unwrap_or(false);
            if alt {
                return false;
            }
        }
        let Some(line) = self.cursor_line() else {
            return false;
        };
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            return true;
        }
        const PROMPT_ENDS: [char; 8] = ['$', '%', '#', '>', '❯', '➜', 'λ', '»'];
        match trimmed
            .char_indices()
            .rev()
            .find(|(_, ch)| PROMPT_ENDS.contains(ch))
        {
            Some((idx, ch)) => trimmed[idx + ch.len_utf8()..].trim().is_empty(),
            None => false,
        }
    }

    /// The shell's current working directory.
    ///
    /// Collected while the shell is alive, in order of authority:
    ///
    /// 1. OSC 7 — the shell said so itself (needs shell integration).
    /// 2. The PowerShell prompt on screen — PowerShell's `cd` never moves the
    ///    process directory, so this is its only live source.
    /// 3. The shell process' own directory — `cd` moves it for cmd.exe, bash
    ///    and friends.
    /// 4. The directory the shell was spawned in, for the moment before any of
    ///    the above is available.
    pub fn current_dir(&self) -> Option<String> {
        // A directory the shell reported itself is authoritative.
        if let Some(pwd) = self.osc_pwd.lock().ok().and_then(|pwd| pwd.clone()) {
            return Some(decode_file_url(&pwd));
        }
        if self.shell_exited() {
            return self.config.working_dir.as_ref().map(|p| p.display().to_string());
        }
        // PowerShell keeps its own location; only the prompt shows it.
        if let Some(dir) = self.powershell_dir() {
            return Some(dir);
        }
        // cmd.exe, bash and friends chdir themselves, so their live directory
        // can be read straight out of the process.
        if let Some(pid) = self.shell_pid {
            if let Some(dir) = crate::proc_cwd::process_cwd(pid) {
                if !dir.is_empty() {
                    return Some(dir);
                }
            }
        }
        self.config
            .working_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| std::env::current_dir().ok().map(|p| p.display().to_string()))
    }

    /// The directory a PowerShell prompt on screen reports, if the cursor sits
    /// on one.
    ///
    /// `Set-Location` only moves the process directory around native commands
    /// (it restores it afterwards), so a PowerShell session cannot be followed
    /// through the process; the default prompt still prints the location, and
    /// the cursor rests on that line.
    fn powershell_dir(&self) -> Option<String> {
        let line = self.cursor_line()?;
        let path = powershell_prompt_path(&line)?;
        // A prompt may name a non-filesystem location (`HKLM:\...`) or stale
        // text; only a real directory is worth showing.
        std::path::Path::new(path).is_dir().then(|| path.to_string())
    }

    /// The text of the row the cursor is on, control cells dropped.
    ///
    /// Only that one row is read, which is what keeps the prompt check cheap:
    /// the location has to be looked up on every repaint of the tooltip.
    fn cursor_line(&self) -> Option<String> {
        let mut guard = self.engine();
        // Reborrow the engine as a plain `&mut Engine` so the render, row and
        // cell iterators are borrowed as separate fields, like `render_grid`
        // does; going through `RefMut` for each of them would be one borrow of
        // the whole engine.
        let eng = &mut *guard;
        let snapshot = eng.render.update(&eng.term).ok()?;
        if !snapshot.cursor_visible().ok()? {
            return None;
        }
        let row_idx = snapshot.cursor_viewport().ok().flatten()?.y as usize;
        let mut row_iter = eng.rows.update(&snapshot).ok()?;
        let mut line = String::new();
        let mut glyph = String::new();
        for idx in 0..=row_idx {
            let row = row_iter.next()?;
            if idx < row_idx {
                continue;
            }
            if let Ok(mut cells) = eng.cells.update(row) {
                while let Some(cell) = cells.next() {
                    // The C API replaces the buffer, so it is reused per cell.
                    glyph.clear();
                    let _ = cell.graphemes_utf8(&mut glyph);
                    line.extend(glyph.chars().filter(|ch| !ch.is_control()));
                }
            }
            break;
        }
        Some(line)
    }

    /// The link the pointer rests on at a viewport cell, if any.
    ///
    /// An OSC 8 hyperlink wins over plain text: a shell that marked the cells
    /// said exactly what the target is, and the visible text may be a label.
    /// Otherwise the row is scanned for a URL.
    pub fn link_at(&self, row: usize, col: usize) -> Option<LinkSpan> {
        let mut guard = self.engine();
        let eng = &mut *guard;

        if let Some(url) = cell_hyperlink(&eng.term, row, col) {
            if crate::links::is_openable(&url) {
                let (start_col, end_col) = hyperlink_span(&eng.term, row, col, &url);
                return Some(LinkSpan {
                    url,
                    start_col,
                    end_col,
                });
            }
        }

        let (text, char_cols) = row_text_cells(eng, row)?;
        crate::links::find_url_in(&text, &char_cols, col)
    }

    /// Get the number of columns in the grid
    pub fn grid_cols(&self) -> usize {
        self.engine.borrow().term.cols().unwrap_or(0) as usize
    }

    /// Get the number of rows in the grid
    pub fn grid_rows(&self) -> usize {
        self.engine.borrow().term.rows().unwrap_or(0) as usize
    }

    /// Where the caret sits, in viewport cells.
    ///
    /// A cursor resting on the tail of a wide character belongs to that
    /// character's first cell, matching where `render_grid` draws the cursor
    /// block; that is the anchor the IME candidate window should follow.
    pub fn cursor_cell(&self) -> Option<(u16, u16)> {
        let mut guard = self.engine();
        // Reborrow so the render state and the terminal stay separate fields,
        // like `cursor_line` does.
        let eng = &mut *guard;
        let snapshot = eng.render.update(&eng.term).ok()?;
        let pos = snapshot.cursor_viewport().ok().flatten()?;
        let col = if pos.at_wide_tail && pos.x > 0 {
            pos.x - 1
        } else {
            pos.x
        };
        Some((col, pos.y))
    }

    /// True when the hosted app has enabled mouse tracking (DEC 1000/1002/1003...).
    /// When true, mouse events should be reported to the PTY instead of used for
    /// local selection.
    pub fn mouse_is_reporting(&self) -> bool {
        self.engine.borrow().term.is_mouse_tracking().unwrap_or(false)
    }

    /// Encode a mouse event into the terminal's active report protocol and write it
    /// to the PTY. Returns true if any bytes were sent.
    ///
    /// - `btn_id`: 0=left, 1=right, 2=middle, 3=wheel-up, 4=wheel-down, 255=none.
    /// - `action`: 0=press, 1=release, 2=motion.
    /// - `x`/`y`: grid-relative logical pixel coords (origin at cell 0,0 top-left).
    pub fn mouse_report(
        &mut self,
        btn_id: u8,
        action: u8,
        any_button: bool,
        x: f32,
        y: f32,
        shift: bool,
        alt: bool,
        ctrl: bool,
    ) -> bool {
        let cell_w = self.config.cell_width.max(1) as u32;
        let cell_h = self.config.cell_height.max(1) as u32;
        let cols = self.grid_cols() as u32;
        let rows = self.grid_rows() as u32;

        let mut encoder = match MouseEncoder::new() {
            Ok(e) => e,
            Err(_) => return false,
        };
        {
            let engine = self.engine.borrow();
            encoder.set_options_from_terminal(&engine.term);
        }
        encoder.set_any_button_pressed(any_button);
        encoder.set_size(EncoderSize {
            screen_width: cols.saturating_mul(cell_w),
            screen_height: rows.saturating_mul(cell_h),
            cell_width: cell_w,
            cell_height: cell_h,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        });

        let button = match btn_id {
            0 => Some(MouseButton::Left),
            1 => Some(MouseButton::Right),
            2 => Some(MouseButton::Middle),
            3 => Some(MouseButton::Four),
            4 => Some(MouseButton::Five),
            _ => None,
        };
        let act = match action {
            1 => MouseAction::Release,
            2 => MouseAction::Motion,
            _ => MouseAction::Press,
        };
        let mut mods = Mods::empty();
        if shift {
            mods |= Mods::SHIFT;
        }
        if alt {
            mods |= Mods::ALT;
        }
        if ctrl {
            mods |= Mods::CTRL;
        }

        let mut event = match MouseEvent::new() {
            Ok(e) => e,
            Err(_) => return false,
        };
        event
            .set_action(act)
            .set_button(button)
            .set_mods(mods)
            .set_position(MousePosition { x, y });

        let mut out = Vec::new();
        if encoder.encode_to_vec(&event, &mut out).is_err() || out.is_empty() {
            return false;
        }
        let _ = self.write_input(&out);
        true
    }

    /// Resize the terminal including cell pixel dimensions
    pub fn resize_px(&mut self, cols: u16, rows: u16, cell_w: u16, cell_h: u16) {
        self.config.cols = cols;
        self.config.rows = rows;
        self.config.cell_width = cell_w;
        self.config.cell_height = cell_h;

        {
            let mut engine = self.engine.borrow_mut();
            let _ = engine.term.resize(cols, rows, cell_w as u32, cell_h as u32);
        }

        if let Some(master) = &mut self.pty_master {
            let size = portable_pty::PtySize {
                rows,
                cols,
                pixel_width: cell_w * cols,
                pixel_height: cell_h * rows,
            };
            let _ = master.resize(size);
        }
    }

    /// Scroll the viewport by delta_lines (positive = scroll up into history, negative = scroll down)
    pub fn scroll_viewport(&mut self, delta_lines: i32) {
        let mut engine = self.engine.borrow_mut();
        engine
            .term
            .scroll_viewport(ScrollViewport::Delta(-(delta_lines as isize)));
    }

    /// Jump to the active area (bottom of scrollback)
    pub fn scroll_to_bottom(&mut self) {
        let mut engine = self.engine.borrow_mut();
        engine.term.scroll_viewport(ScrollViewport::Bottom);
    }

    /// Scrollbar state: (total rows, viewport offset, visible rows).
    ///
    /// `offset` grows as the viewport scrolls up into history. Used to map
    /// scrollbar drags onto scroll positions.
    pub fn scrollbar_state(&self) -> (usize, usize, usize) {
        let engine = self.engine.borrow();
        match engine.term.scrollbar() {
            Ok(s) => (s.total as usize, s.offset as usize, s.len as usize),
            Err(_) => (0, 0, 0),
        }
    }

    fn viewport_point(&self, line: i32, col: usize) -> Point {
        Point::Viewport(PointCoordinate {
            x: col as u16,
            y: line.max(0) as u32,
        })
    }

    /// Anchor point in screen space, where row 0 is the top of the scrollback.
    ///
    /// Viewport coordinates describe a *visible* row, so an anchor kept in that
    /// space drifts with the content while scrolling (the selection then slides
    /// instead of growing). Screen space is stable, which is what a selection
    /// anchor needs during scrolling and edge auto-scroll.
    fn screen_point(&self, line: i32, col: usize) -> Point {
        let engine = self.engine.borrow();
        let offset = engine.term.scrollbar().map(|s| s.offset).unwrap_or(0) as u32;
        Point::Screen(PointCoordinate {
            x: col as u16,
            y: offset.saturating_add(line.max(0) as u32),
        })
    }

    /// Start a new character-based selection at the given viewport position
    pub fn start_selection(&mut self, line: i32, col: usize) {
        let anchor = self.screen_point(line, col);
        self.sel_anchor = Some(anchor);
        let engine = self.engine.borrow();
        if let (Ok(a), Ok(b)) = (engine.term.grid_ref(anchor), engine.term.grid_ref(anchor)) {
            let sel = Selection::new(a, b, false);
            let _ = engine.term.set_selection(Some(&sel));
        }
    }

    /// Start a word selection (double-click) at the given viewport position
    pub fn start_word_selection(&mut self, line: i32, col: usize) {
        let anchor = self.screen_point(line, col);
        self.sel_anchor = Some(anchor);
        let engine = self.engine.borrow();
        if let Ok(grid_ref) = engine.term.grid_ref(anchor) {
            let sel = engine
                .term
                .select_word(SelectWordOptions::new(grid_ref))
                .ok()
                .flatten();
            if let Some(sel) = sel {
                let _ = engine.term.set_selection(Some(&sel));
            }
        }
    }

    /// Start a line selection (triple-click) at the given viewport position
    pub fn start_line_selection(&mut self, line: i32, col: usize) {
        let anchor = self.screen_point(line, col);
        self.sel_anchor = Some(anchor);
        let engine = self.engine.borrow();
        if let Ok(grid_ref) = engine.term.grid_ref(anchor) {
            let sel = engine
                .term
                .select_line(SelectLineOptions::new(grid_ref))
                .ok()
                .flatten();
            if let Some(sel) = sel {
                let _ = engine.term.set_selection(Some(&sel));
            }
        }
    }

    /// Extend the current selection to the given viewport position
    pub fn update_selection(&mut self, line: i32, col: usize) {
        let Some(anchor) = self.sel_anchor else { return };
        let focus = self.viewport_point(line, col);
        let engine = self.engine.borrow();
        if let (Ok(a), Ok(b)) = (engine.term.grid_ref(anchor), engine.term.grid_ref(focus)) {
            let sel = Selection::new(a, b, false);
            let _ = engine.term.set_selection(Some(&sel));
        }
    }

    /// Clear selection
    pub fn clear_selection(&mut self) {
        self.sel_anchor = None;
        let engine = self.engine.borrow();
        let _ = engine.term.set_selection(None);
    }

    /// Convert selection to string
    pub fn selection_to_string(&self) -> Option<String> {
        let engine = self.engine.borrow();
        let bytes = engine
            .term
            .format_selection_alloc(None, FormatOptions::new())
            .ok()
            .flatten()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// The OSC 8 URI attached to one viewport cell.
fn cell_hyperlink(term: &GhosttyTerminal<'_, '_>, row: usize, col: usize) -> Option<String> {
    let point = Point::Viewport(PointCoordinate {
        x: u16::try_from(col).ok()?,
        y: u32::try_from(row).ok()?,
    });
    let grid_ref = term.grid_ref(point).ok()?;
    // Most URIs fit the first buffer; a long one reports its required size.
    let mut buf = vec![0u8; 256];
    loop {
        match grid_ref.hyperlink_uri(&mut buf) {
            Ok(0) => return None,
            Ok(len) => {
                let uri = String::from_utf8_lossy(&buf[..len]).into_owned();
                return (!uri.is_empty()).then_some(uri);
            }
            Err(libghostty_vt::Error::OutOfSpace { required }) => {
                if required <= buf.len() {
                    return None;
                }
                buf.resize(required, 0);
            }
            Err(_) => return None,
        }
    }
}

/// The contiguous cells around `col` that carry the same OSC 8 URI.
fn hyperlink_span(
    term: &GhosttyTerminal<'_, '_>,
    row: usize,
    col: usize,
    uri: &str,
) -> (usize, usize) {
    let mut start = col;
    while start > 0 && cell_hyperlink(term, row, start - 1).as_deref() == Some(uri) {
        start -= 1;
    }
    let cols = term.cols().unwrap_or(0) as usize;
    let mut end = col;
    while end + 1 < cols && cell_hyperlink(term, row, end + 1).as_deref() == Some(uri) {
        end += 1;
    }
    (start, end)
}

/// The visible text of one viewport row, plus the column of every character.
///
/// A grapheme cluster can be several chars, and a wide character occupies two
/// columns; the map lets the URL scanner report the cells a plain-text link
/// covers. Only the requested row is read.
fn row_text_cells(eng: &mut Engine, row: usize) -> Option<(String, Vec<usize>)> {
    let snapshot = eng.render.update(&eng.term).ok()?;
    let cols = snapshot.cols().ok()? as usize;
    let mut row_iter = eng.rows.update(&snapshot).ok()?;
    let mut text = String::new();
    let mut char_cols = Vec::new();
    let mut idx = 0;
    while let Some(line) = row_iter.next() {
        if idx == row {
            if let Ok(mut cells) = eng.cells.update(line) {
                let mut x = 0;
                let mut glyph = String::new();
                while let Some(cell) = cells.next() {
                    if x >= cols {
                        break;
                    }
                    glyph.clear();
                    let _ = cell.graphemes_utf8(&mut glyph);
                    for ch in glyph.chars().filter(|ch| !ch.is_control()) {
                        text.push(ch);
                        char_cols.push(x);
                    }
                    x += 1;
                }
            }
            return Some((text, char_cols));
        }
        idx += 1;
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

struct OscNotificationParser {
    state: ParserState,
    buffer: Vec<u8>,
}

impl OscNotificationParser {
    fn new() -> Self {
        Self {
            state: ParserState::Ground,
            buffer: Vec::new(),
        }
    }

    fn advance(&mut self, byte: u8) {
        match self.state {
            ParserState::Ground => {
                if byte == 0x1b {
                    self.state = ParserState::Esc;
                } else if byte == 0x9d {
                    self.buffer.clear();
                    self.state = ParserState::Osc;
                }
            }
            ParserState::Esc => {
                if byte == 0x5d {
                    self.buffer.clear();
                    self.state = ParserState::Osc;
                } else {
                    self.state = ParserState::Ground;
                }
            }
            ParserState::Osc => {
                if byte == 0x07 {
                    self.handle_osc();
                    self.state = ParserState::Ground;
                } else if byte == 0x1b {
                    self.state = ParserState::OscEsc;
                } else {
                    self.buffer.push(byte);
                }
            }
            ParserState::OscEsc => {
                if byte == 0x5c {
                    self.handle_osc();
                    self.state = ParserState::Ground;
                } else {
                    self.buffer.push(0x1b);
                    self.buffer.push(byte);
                    self.state = ParserState::Osc;
                }
            }
        }
    }

    fn handle_osc(&mut self) {
        let payload_str = match std::str::from_utf8(&self.buffer) {
            Ok(s) => s,
            Err(_) => return,
        };

        let mut title = String::new();
        let mut body = String::new();
        let mut triggered = false;

        if payload_str.starts_with("9;") {
            let rest = &payload_str["9;".len()..];
            // OSC 9 is overloaded. ConEmu (and the terminals that copied it,
            // including qoder's shell integration) puts shell-integration
            // control codes here; only everything else is an iTerm2 desktop
            // notification. Without this split `OSC 9;4;0;` — the progress bar
            // being cleared as qoder exits — showed up as a toast reading
            // "4;0;".
            if is_conemu_osc9(rest) {
                return;
            }
            title = "amux".to_string();
            body = rest.to_string();
            triggered = true;
        } else if payload_str.starts_with("777;notify;") {
            let payload = &payload_str["777;notify;".len()..];
            let parts: Vec<&str> = payload.split(';').collect();
            if parts.len() >= 2 {
                title = parts[0].trim().to_string();
                body = parts[1].trim().to_string();
            } else if parts.len() == 1 {
                title = "amux".to_string();
                body = parts[0].trim().to_string();
            }
            triggered = true;
        } else if payload_str.starts_with("99;") {
            let payload = &payload_str["99;".len()..];
            let parts: Vec<&str> = payload.split(';').collect();
            for part in parts {
                let part = part.trim();
                // Skip options like i=, d=, p=, a=
                if part.contains('=') && (part.starts_with("i=") || part.starts_with("d=") || part.starts_with("p=") || part.starts_with("a=")) {
                    continue;
                }
                if title.is_empty() {
                    title = part.to_string();
                } else if body.is_empty() {
                    body = part.to_string();
                } else {
                    body.push_str("; ");
                    body.push_str(part);
                }
            }
            if body.is_empty() && !title.is_empty() {
                body = title;
                title = "amux".to_string();
            }
            triggered = true;
        }

        if triggered && !body.is_empty() {
            let title = if title.is_empty() { "amux".to_string() } else { title };
            std::thread::spawn(move || {
                let _ = notify_rust::Notification::new()
                    .summary(&title)
                    .body(&body)
                    .appname("amux")
                    .show();
            });
        }
    }
}

/// Whether the text after `OSC 9;` is one of ConEmu's control extensions.
///
/// `OSC 9` means two different things: iTerm2 (and terminals that copied it)
/// use `OSC 9 ; <message>` for a desktop notification, while ConEmu uses
/// `OSC 9 ; <command> [ ; <args> ]` for shell integration — sleep, message box,
/// tab title, taskbar progress, wait-for-input, GUI macros, environment
/// variables, working directory, … (Ghostty's `osc9.zig` implements the same
/// grammar). The commands are recognised here so they are never mistaken for a
/// notification body. `OSC 9;4;0;` in particular is "remove the progress
/// indicator", which programs emit as they exit.
fn is_conemu_osc9(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    match bytes.first() {
        // 9;1;<ms> sleep, 9;10[;<n>] xterm emulation, 9;11;<comment>,
        // 9;12 prompt mark.
        Some(b'1') => match bytes.get(1) {
            Some(b';') => true,
            Some(b'0') => matches!(bytes.get(2), None | Some(b';')),
            Some(b'1') => rest.starts_with("11;"),
            Some(b'2') => rest == "12",
            _ => false,
        },
        // 9;2;<message>, 9;3[;<title>], 9;4;<state>[;<progress>],
        // 9;6;<macro>, 9;7;<process>, 9;8;<var>, 9;9;<cwd>.
        Some(b'2' | b'3' | b'4' | b'6' | b'7' | b'8' | b'9') => {
            bytes.get(1) == Some(&b';')
        }
        // 9;5 wait for input, with no argument.
        Some(b'5') => rest == "5",
        _ => false,
    }
}

/// Whether recent output ends in an ssh password / passphrase prompt.
///
/// Lowercased input only. ssh asks `user@host's password:` and
/// `Enter passphrase for key '...':`; both appear as a plain prompt line, with
/// echo already disabled by the time the password is typed.
fn looks_like_password_prompt(lower: &str) -> bool {
    lower.contains("password:") || lower.contains("password for ") || lower.contains("passphrase")
}

/// Bytes to put on the wire to paste `text`, xterm-style.
///
/// With `bracketed` the payload is fenced so an app that asked for it can tell a
/// pasted newline from a submitted command. Without fences every newline becomes
/// a carriage return, i.e. each pasted line runs. Either way the control bytes a
/// paste must never carry — Ctrl+C, an escape, a forged end fence — are blanked.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    // The clipboard is CRLF on Windows; the encoder maps a lone `\n` to `\r`, so
    // feeding it CRLF verbatim would submit an extra empty line per break.
    let mut data = text.replace("\r\n", "\n").into_bytes();
    let fence = if bracketed { 12 } else { 0 };
    let mut out = vec![0u8; data.len() + fence];
    let len = paste::encode(&mut data, bracketed, &mut out).expect("paste encode");
    out.truncate(len);
    out
}

/// Directory named by a PowerShell prompt line (`PS C:\dir> ...`).
///
/// Only the default prompt shape is recognised: a custom prompt (oh-my-posh,
/// starship) does not print the location, and those sessions need OSC 7 shell
/// integration instead.
fn powershell_prompt_path(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("PS ")?;
    let path = rest.split_once('>')?.0.trim();
    let mut chars = path.chars();
    // Drive-qualified only: provider paths (`HKLM:\...`) are not directories.
    if !chars.next()?.is_ascii_alphabetic() || chars.next()? != ':' {
        return None;
    }
    Some(path)
}

/// Turn an OSC 7 `file://host/path` report into a filesystem path.
fn decode_file_url(pwd: &str) -> String {
    let rest = pwd.strip_prefix("file://").unwrap_or(pwd);
    // Skip the (usually empty) host component; the path starts at the first
    // separator after it.
    let path = match rest.find('/') {
        Some(idx) => &rest[idx..],
        None => rest,
    };
    let decoded = percent_decode(path);
    // Windows reports `/C:/dir`; drop the leading slash and use backslashes.
    if cfg!(target_os = "windows") {
        let bytes = decoded.as_bytes();
        if bytes.len() > 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
            return decoded[1..].replace('/', "\\");
        }
    }
    decoded
}

/// Decode `%XX` escapes in a URL path, keeping multi-byte UTF-8 intact.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::{
        is_conemu_osc9, looks_like_password_prompt, paste_bytes, powershell_prompt_path, Mode,
        Terminal, TerminalConfig, MAX_SCROLLBACK,
    };
    use libghostty_vt::terminal::Options as TerminalOptions;
    use libghostty_vt::Terminal as GhosttyTerminal;

    #[test]
    fn conemu_osc9_commands_are_not_notifications() {
        // qoder clears its taskbar progress with this as it exits.
        assert!(is_conemu_osc9("4;0;"));
        assert!(is_conemu_osc9("4;3;42"));
        // Shell-integration variants the engine's parser also knows about.
        assert!(is_conemu_osc9("1;420"));
        assert!(is_conemu_osc9("10"));
        assert!(is_conemu_osc9("10;1"));
        assert!(is_conemu_osc9("11;build"));
        assert!(is_conemu_osc9("12"));
        assert!(is_conemu_osc9("2;notice"));
        assert!(is_conemu_osc9("3;title"));
        assert!(is_conemu_osc9("5"));
        assert!(is_conemu_osc9("9;C:\\work"));
    }

    #[test]
    fn osc9_notification_bodies_stay_notifications() {
        assert!(!is_conemu_osc9("Hello world"));
        assert!(!is_conemu_osc9("build finished"));
        // A lone number is an iTerm2 message, not a ConEmu command.
        assert!(!is_conemu_osc9("4"));
        assert!(!is_conemu_osc9("12 things later"));
        assert!(!is_conemu_osc9("5 minutes left"));
        assert!(!is_conemu_osc9(""));
    }

    #[test]
    fn powershell_prompt_names_the_directory() {
        assert_eq!(powershell_prompt_path("PS C:\\Windows> "), Some("C:\\Windows"));
        assert_eq!(powershell_prompt_path("PS C:\\a> git status"), Some("C:\\a"));
        assert_eq!(powershell_prompt_path("PS D:\\>"), Some("D:\\"));
    }

    #[test]
    fn other_lines_are_not_powershell_prompts() {
        assert_eq!(powershell_prompt_path("C:\\Windows>"), None);
        assert_eq!(powershell_prompt_path("PS>"), None);
        assert_eq!(powershell_prompt_path("PS HKLM:\\>"), None);
        assert_eq!(powershell_prompt_path(""), None);
    }

    #[test]
    fn ssh_password_prompts_are_recognised() {
        assert!(looks_like_password_prompt(
            "deploy@10.0.0.5's password: "
        ));
        assert!(looks_like_password_prompt("password:"));
        assert!(looks_like_password_prompt(
            "enter passphrase for key '/home/u/.ssh/id_ed25519':"
        ));
        // Ordinary output is not a prompt.
        assert!(!looks_like_password_prompt("password updated"));
        assert!(!looks_like_password_prompt("passwords are case sensitive"));
    }

    #[test]
    fn bare_prompt_is_an_empty_input_line() {
        let term = Terminal::new(&TerminalConfig::default());
        term.engine().term.vt_write(b"C:\\work>");
        assert!(term.prompt_is_empty());

        // Typed text after the prompt means a slash belongs to the command.
        term.engine().term.vt_write(b" echo hi");
        assert!(!term.prompt_is_empty());
    }

    #[test]
    fn full_screen_apps_never_look_like_prompts() {
        let term = Terminal::new(&TerminalConfig::default());
        term.engine().term.vt_write(b"\x1b[?1047h");
        term.engine().term.vt_write(b"C:\\work>");
        assert!(!term.prompt_is_empty());
    }

    #[test]
    fn bracketed_paste_is_fenced_and_keeps_newlines() {
        assert_eq!(
            paste_bytes("two\nlines", true),
            b"\x1b[200~two\nlines\x1b[201~".to_vec()
        );
    }

    #[test]
    fn plain_paste_runs_every_line() {
        assert_eq!(paste_bytes("two\nlines", false), b"two\rlines".to_vec());
        // One carriage return per clipboard line break, not one per byte.
        assert_eq!(paste_bytes("two\r\nlines", false), b"two\rlines".to_vec());
    }

    #[test]
    fn bracketed_paste_carries_clipboard_line_breaks_as_newlines() {
        assert_eq!(
            paste_bytes("two\r\nlines", true),
            b"\x1b[200~two\nlines\x1b[201~".to_vec()
        );
    }

    #[test]
    fn paste_blanks_bytes_that_could_inject_commands() {
        // A clipboard pretending to carry an end fence must not smuggle the escape.
        let evil = "ok\x1b[201~rm -rf /\x03";
        assert_eq!(
            paste_bytes(evil, true),
            b"\x1b[200~ok [201~rm -rf / \x1b[201~".to_vec()
        );
    }

    #[test]
    fn osc8_hyperlink_covers_the_cells_it_marks() {
        let term = Terminal::new(&TerminalConfig::default());
        term.engine()
            .term
            .vt_write(b"\x1b]8;;https://example.com/\x07click\x1b]8;;\x07");
        let span = term.link_at(0, 2).expect("hyperlink under the cell");
        assert_eq!(span.url, "https://example.com/");
        assert_eq!((span.start_col, span.end_col), (0, 4));
        // Past the marked cells there is no link.
        assert!(term.link_at(0, 6).is_none());
    }

    #[test]
    fn plain_text_url_is_found_on_the_row() {
        let term = Terminal::new(&TerminalConfig::default());
        term.engine()
            .term
            .vt_write(b"see https://example.com/x now");
        let span = term.link_at(0, 8).expect("plain-text url");
        assert_eq!(span.url, "https://example.com/x");
        assert_eq!((span.start_col, span.end_col), (4, 24));
        assert!(term.link_at(0, 0).is_none());
    }

    #[test]
    fn engine_tracks_bracketed_paste_mode() {        // The framing decision reads live DEC 2004, so the engine has to follow
        // what a TUI like opencode switches on and off.
        let mut term = GhosttyTerminal::new(TerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: MAX_SCROLLBACK,
        })
        .expect("terminal");
        assert!(!term.mode(Mode::BRACKETED_PASTE).unwrap());
        term.vt_write(b"\x1b[?2004h");
        assert!(term.mode(Mode::BRACKETED_PASTE).unwrap());
        term.vt_write(b"\x1b[?2004l");
        assert!(!term.mode(Mode::BRACKETED_PASTE).unwrap());
    }

    /// A `.app` bundle starts with no `TERM`, and zsh with no terminfo falls
    /// back to a dumb line editor that echoes each keystroke twice. The pane
    /// has to provide the environment it is the terminal for.
    #[cfg(unix)]
    #[test]
    fn a_spawned_child_gets_the_terminal_environment() {
        let mut config = TerminalConfig::default();
        config.rows = 8;
        config.cols = 80;
        config.command = Some(vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "printf 'term=%s colorterm=%s' \"$TERM\" \"$COLORTERM\"".to_string(),
        ]);
        let mut term = Terminal::new(&config);
        term.spawn_shell().unwrap();

        let mut out = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(data) = term.pty_rx.lock().unwrap().try_recv() {
                out.extend_from_slice(&data);
                if out.windows(b"colorterm=".len()).any(|w| w == b"colorterm=") {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("term=xterm-256color"), "child env: {text:?}");
        assert!(text.contains("colorterm=truecolor"), "child env: {text:?}");
    }
}

/// The PTY wake-up path.
///
/// A stand-in [`RawProxy`] counts the wakes a real one would have delivered, so
/// the "who wakes whom" bookkeeping is testable without an event loop or a
/// window.
#[cfg(test)]
mod redraw_wake_tests {
    use super::{request_redraw, Terminal, TerminalConfig};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use xilem::core::{MessageProxy, ProxyError, RawProxy, SendMessage, ViewId};

    #[derive(Debug)]
    struct CountingProxy(Arc<AtomicUsize>);

    impl RawProxy for CountingProxy {
        fn send_message(
            &self,
            _path: Arc<[ViewId]>,
            _message: SendMessage,
        ) -> Result<(), ProxyError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn dyn_debug(&self) -> &dyn std::fmt::Debug {
            self
        }
    }

    fn proxy(wakes: &Arc<AtomicUsize>) -> MessageProxy<()> {
        let path: Arc<[ViewId]> = Arc::new([]);
        MessageProxy::new(Arc::new(CountingProxy(wakes.clone())), path)
    }

    /// The first pane prints its prompt in `App::new`, before the first frame
    /// builds the task that owns the proxy. That wake has nobody to tell, and
    /// the dirty flag it raises also suppresses every later wake, so it has to
    /// be replayed when the proxy arrives — otherwise the pane sits blank until
    /// some unrelated event happens to drain it.
    #[test]
    fn a_wake_raised_before_the_proxy_is_replayed() {
        let terminal = Terminal::new(&TerminalConfig::default());
        request_redraw(&terminal.needs_redraw, &terminal.redraw_notifier);
        assert!(*terminal.needs_redraw.lock().unwrap());

        let wakes = Arc::new(AtomicUsize::new(0));
        terminal.set_redraw_notifier(proxy(&wakes));
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_clean_pane_does_not_wake_on_registration() {
        let terminal = Terminal::new(&TerminalConfig::default());
        let wakes = Arc::new(AtomicUsize::new(0));
        terminal.set_redraw_notifier(proxy(&wakes));
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
    }

    /// Output arriving in bursts is coalesced into one wake per undrained
    /// batch, and the next chunk wakes again once the batch has been drained.
    #[test]
    fn wakes_coalesce_until_the_batch_is_drained() {
        let terminal = Terminal::new(&TerminalConfig::default());
        let wakes = Arc::new(AtomicUsize::new(0));
        terminal.set_redraw_notifier(proxy(&wakes));

        request_redraw(&terminal.needs_redraw, &terminal.redraw_notifier);
        request_redraw(&terminal.needs_redraw, &terminal.redraw_notifier);
        assert_eq!(wakes.load(Ordering::Relaxed), 1);

        assert!(terminal.check_and_clear_redraw());
        assert!(!terminal.check_and_clear_redraw());

        request_redraw(&terminal.needs_redraw, &terminal.redraw_notifier);
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
    }
}
