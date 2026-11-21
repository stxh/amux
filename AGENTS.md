# amux - Terminal Multiplexer

## Project Overview

A cross-platform terminal multiplexer combining the Ghostty terminal engine (libghostty-vt) with Xilem/Vello GPU-accelerated rendering.

- **Type**: Desktop application (terminal emulator/multiplexer)
- **Language**: Rust
- **Framework**: Xilem + Masonry (canvas) + Vello
- **Version**: 0.8.0

## Key Dependencies

| Crate | Purpose |
|-------|---------|
| `libghostty-vt` | Terminal emulation (ANSI parsing, scrollback, selection, colors) |
| `xilem` / `xilem_masonry` | Declarative view tree, widgets, canvas |
| `portable-pty` | PTY management |
| `wgpu` / `pollster` | Backend probing before Xilem starts (`src/gpu.rs`) |
| `parley` / `peniko` | Text layout and color, through masonry |

## Build & Run

```bash
cargo build
cargo run
cargo build --release
cargo test --release        # headless renderer + single-instance tests
```

First build of `libghostty-vt-sys` clones the pinned Ghostty commit and compiles it with Zig (needs network + Zig 0.15.2). Offline/reproducible builds: set `GHOSTTY_SOURCE_DIR` to a Ghostty source checkout (e.g. `vendor/ghostty-a887df42c56f6de86c0fe6da9c4eeca37931e083`, gitignored) and optionally `GHOSTTY_ZIG_SYSTEM_DIR` for prefetched Zig packages. `.cargo/config.toml` already sets `GHOSTTY_SOURCE_DIR` (relative) for this machine; plain `cargo build` works.

Building `libghostty-vt-sys` needs the MSVC environment: run cargo from a Developer Command Prompt (`call vcvars64.bat`), otherwise `cc-rs` fails with "cannot open windows.h".

## GPU backend selection (Windows)

Xilem asks wgpu for `Backends::default()`, which enables D3D12, Vulkan and
OpenGL at once. A display driver that implements one of them badly can abort
the process before the first frame:

- D3D12 adapter enumeration panics inside `wgpu-hal` (`unreachable!()` in
  `dx12/adapter.rs`) when a driver answers the shader-model query with a model
  it did not advertise; older Intel drivers (e.g. HD 520 21.20.16.5174) do that.
- Creating the Vulkan instance can raise a foreign SEH exception, which Rust
  cannot catch, so the process dies with "Rust cannot catch foreign exceptions".

`src/gpu.rs` selects the backend in this order: `WGPU_BACKEND` from the
environment (testing escape hatch), then `wgpu_backend` from `config.toml`
(`auto`, `dx12`, `gl` or `vulkan`), then probing. `auto` probes D3D12 with a
throw-away wgpu instance; if D3D12 can create a device it sets
`WGPU_BACKEND=dx12` so Vulkan is never initialised, and if the probe fails or
panics it sets `WGPU_BACKEND=gl`. Pinning a backend (`wgpu_backend = "gl"`)
skips the probe; `Ctrl+,` → GPU 后端 saves that choice from the settings
overlay, and it takes effect on the next launch.

`vendor/vello` is Vello 0.8.0 with Windows shader initialisation serialised to
one thread: wgpu's WGL backend holds the GL context while compiling a pipeline
and panics when another thread waits more than a second, which the OpenGL
fallback hits on slow drivers. See `vendor/vello/PATCH.md` for the patch and
when it can be removed (then also drop `[patch.crates-io]` from `Cargo.toml`).

## Architecture

- `src/main.rs` - `app_logic` (view tree + redraw task), Win32 helpers, single-instance wiring
- `src/gpu.rs` - Windows wgpu backend probe: D3D12 if it works, otherwise OpenGL
- `src/app.rs` - Global state: groups → tabs → pane trees; all event handling
- `src/terminal.rs` - Ghostty engine + PTY (reader/writer threads, selection, mouse reports)
- `src/terminal_render.rs` - Render snapshot → scene (the hot path, see below)
- `src/terminal_view.rs` - Canvas widget: pane layout, hover, resize queueing, frame profile
- `src/terminal_keyboard.rs` - Masonry widgets: keyboard capture, focusless buttons
- `src/links.rs` - Hyperlink detection: OSC 8 URIs and plain-text URLs, scheme allow-list
- `src/keyboard.rs` - Direct hotkey table + key→ANSI encoding
- `src/pane_tree.rs`, `src/tab.rs`, `src/group.rs` - Layout and containers
- `src/single_instance.rs` - Discovery file + path forwarding
- `src/theme.rs` - Colour schemes: 16 ANSI colours per scheme, the generated 256 palette, and the chrome (panels, borders, selection, scrollbar) derived from them
- `src/fonts.rs` - Terminal font enumeration (families whose basic Latin is really fixed pitch) + the active family and its fallback chain
- `src/shell.rs` - Interactive shell choices (cmd / PowerShell / PowerShell Core / Git Bash / bash / zsh / fish) and the executable each spawns
- `src/ssh.rs` - SSH host tree (filesystem-like groups), `ssh.toml` persistence, OpenSSH `config` import, and the `ssh` argv for a saved host
- `src/vault.rs` - Credential vault: Argon2id key derivation and AES-256-GCM sealing for stored SSH passwords
- `src/config.rs` - TOML config (`%APPDATA%/amux/config.toml`)

## Keyboard Shortcuts

`Ctrl+B` is the tmux-style prefix; the next key is a multiplexer command.

| Shortcut | Action |
|----------|--------|
| Ctrl+B, c / % | Split pane down |
| Ctrl+B, d / " | Split pane right |
| Ctrl+B, n / p | Focus next / previous pane |
| Ctrl+B, x | Close pane |
| Ctrl+B, t / w | New tab / close tab |
| Ctrl+B, b | Toggle sidebar |
| Ctrl+T / Ctrl+W | New tab / close tab |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+D / Ctrl+Shift+D | Split right / split down |
| Ctrl+Alt+arrows | Focus pane directionally |
| Ctrl+K | Back to live prompt |
| Ctrl+V / right-click | Paste (bracketed if the app set DEC 2004; right button is never handed to a mouse-tracking app) |
| Ctrl+Click | Open an OSC 8 or plain-text link in the browser |
| Ctrl+N | New workspace |
| Ctrl+= / Ctrl+- / Ctrl+0 | Font size +1 / −1 / reset |
| Ctrl+, / Ctrl+Shift+, | Settings / open config dir |
| Shift+PgUp/PgDn | Scroll back one page |

The full table lives in README.md.

## Rendering pipeline (read before touching performance)

`src/terminal_render.rs::render_grid` is the hot path. A repaint re-records the
whole scene, so the rules that keep frames cheap are:

1. **Only repaint when something visible changed.** `TerminalKeyboardView::message`
   returns `MessageResult::Nop` unless its handler changed the picture; the PTY
   wake-ups coalesce through `needs_redraw`; the OSC title callback only wakes on
   an actual change.
2. **One FFI call per fact.** Every accessor on a `Cell` / `CellIteration` crosses
   the FFI boundary. Cell text goes through `graphemes_utf8` into a reused buffer
   (the C API *replaces* the buffer, it does not append, and answers an empty
   string for cells without text, so no `has_text` query is needed); `raw_cell()`
   is fetched once for the `wide` flag; cells with neither text nor decoration
   skip the foreground lookup.
3. **Merge fills.** Adjacent same-colour backgrounds / underlines become one rect
   (`FillRun`).
4. **Batch glyph runs.** `GLYPH_LAYOUTS` caches a `GlyphEntry` per distinct
   text: the parley layout, the glyph ids with their cell-relative offsets, and
   the font identity (blob id, size, variable axes) a run must match. Cells
   sharing font + colour share one `GlyphRun` draw (`batch_entry`); entries
   marked `per_cell` (several runs, a synthesised skew, nothing drawable) and
   cell fillers needing a per-cell vertical stretch stay on `render_text`.
5. **Cache what does not change.** Glyph entries by `font_size` + text, cell
   metrics by `font_size` (`cell_metrics_full`, shared with the view), FxHash-style
   key (`glyph_key`), and overlay labels by text + size + weight + family chain
   (`ui_layout_in`, which also serves the measuring pass). `invalidate_font_caches`
   drops all three when the bundled font registers or the user picks another
   family, since either can change which face resolves.
6. **Colours come from the scheme, never from constants.** `crate::theme::chrome()`
   hands the renderer its surfaces (`crust`/`base`/`mantle`/`surface*`/`subtext`/
   `selection`/`scrim`/`track`), derived from the active scheme's fg/bg with
   luminance-aware mixing; the pane's own ground comes from the same scheme
   through the engine palette. Switching schemes therefore repaints chrome and
   panes together.

`src/terminal_render.rs` has headless tests that render a terminal into a `Scene`
without a window — including one that compares the batched output against a
per-cell `render_text` reference. Extend them when changing the renderer.

`AMUX_FRAME_LOG=1` prints a per-120-frame breakdown: total, snapshot, cell scan,
glyph pass, and cells/glyphs/runs.

## Notes

- Pane layout is a recursive split tree; `Split` carries a `ratio` (0.5 on
  split, draggable: `PaneTree::splits` exposes the handle geometry for the
  pointer, `set_ratio` applies the drag)
- The Ghostty engine is `!Send`: the UI thread owns it via `RefCell`; PTY reader threads only push byte chunks over a channel which the UI thread feeds via `vt_write`
- On Windows a broken ConPTY read is not treated as shell exit; only `child.wait()` flags it, and an abnormal exit prints a notice instead of closing the pane
- Config (font size, font family, colour scheme, shell, GPU backend, window geometry, single-instance) is written through `Config::save` on every settings change (font, theme, shell, size, GPU backend, single-instance) and again on exit; writes go to a temp file and are renamed over `config.toml`, with the previous file kept as `config.toml.bak`, so a crash cannot truncate it. Unknown keys are preserved; `font`, `theme` and `shell` are read back at startup through `App::new`, which also pushes the scheme into every new pane
- The settings overlay is paged (`SettingsPage::Main` / `Font` / `Theme` / `Gpu` / `Shell`): the pickers scroll a window of `PICKER_VISIBLE` rows, the font list is filled lazily from `crate::fonts::list`, and every page writes straight through to `App::set_font` / `App::set_theme` / `App::set_gpu_backend` / `App::set_shell`
- `/` at a bare prompt (or `Ctrl+/`) opens the command palette (`App::show_command`, rendered by `terminal_render::render_command_overlay`). It is modal, filters by the first word (so `/ssh host` matches `ssh` and keeps `host` as the argument), and runs `/help`, `/version`, `/ssh <host>` and `/new`. `Terminal::prompt_is_empty` decides when a slash belongs to the palette; after Esc, `App::command_dismissed` keeps the next slash literal so paths stay typeable
- `/ssh` opens the SSH manager (`App::show_ssh`, `terminal_render::render_ssh_overlay`): a modal tree of groups/hosts stored in `%APPDATA%/amux/ssh.toml` by `src/ssh.rs`. `Ctrl+N`/`Ctrl+E` open the host form (`ssh::HostForm`: name, address, port, user, private key; `Tab`/`↑↓` walk the fields, `Ctrl+K` picks a key found in `~/.ssh`). Connecting builds an `ssh` argv (`-p`/`-l`/`-i`, plus `-o IdentitiesOnly=yes` when a key is pinned) and spawns it in a new tab. Passwords and key passphrases are sealed by `src/vault.rs` (Argon2id → AES-256-GCM, AAD = host path) under a master password asked once per session; `Terminal::answer_password` types a stored secret into ssh's prompt once, without echoing it. `Ctrl+I` imports `~/.ssh/config` under `imported/` without overwriting existing paths
- The IME (Chinese/Japanese candidate window) is anchored by the focused widget's
  IME area: Masonry reports it to the platform and, when unset, falls back to the
  widget's whole border box (the candidate box then sat in the terminal's
  top-left corner). `App::ime_caret_rect` computes the caret rect from the active
  pane, the cursor cell and the cell metrics, and `TerminalKeyboardView::rebuild`
  hands it to Masonry; rebuild runs on every app re-render, so the anchor follows
  the caret without extra events.
