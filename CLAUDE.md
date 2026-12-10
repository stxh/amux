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

First build of `libghostty-vt-sys` clones the pinned Ghostty commit and compiles it with Zig (needs network + Zig 0.15.2). Offline/reproducible builds: set `GHOSTTY_SOURCE_DIR` to a Ghostty source checkout (e.g. `vendor/ghostty-a887df42c56f6de86c0fe6da9c4eeca37931e083`, gitignored) and keep Zig's package cache (`~/.cache/zig/p`) populated. `.cargo/config.toml` already sets `GHOSTTY_SOURCE_DIR` (relative) for this machine; plain `cargo build` works.

Seeding that Zig cache by hand, when a `build.zig.zon` dependency fails to resolve:
`deps.files.ghostty.org` and `gitlab.freedesktop.org` download directly (`curl --http1.1`,
no proxy) — verify the archive with `tar`, then `zig fetch <file>`. github.com-hosted
deps (`imgui` `v1.92.5-docking`, `zigimg`, `uucode`) have to be `git clone`d at the exact
pinned tag/commit instead, `.git` removed, and handed to `zig fetch <dir>`; the hash zig
prints then matches the `.hash` in `build.zig.zon`. Do not route zig through the local
HTTP proxy — it truncates HTTPS transfers and yields "invalid HTTP response:
HttpConnectionClosing". `GHOSTTY_ZIG_SYSTEM_DIR` expects `<hash>` directories at its top
level, so it does not accept `~/.cache/zig` as-is.

Building `libghostty-vt-sys` needs the MSVC environment: run cargo from a Developer Command Prompt (`call vcvars64.bat`), otherwise `cc-rs` fails with "cannot open windows.h".

Installers: `installer/package.ps1 -Arch x64|arm64` builds the Windows exe, a
WiX v5 MSI (per-user, `%LOCALAPPDATA%\Programs\amux`, no UAC) and a portable zip;
`installer/macos.sh --target aarch64-apple-darwin|x86_64-apple-darwin` builds the
macOS `.app`/`.dmg`/`.zip` (Intel builds cross-compile on Apple Silicon);
`installer/linux.sh --target …` builds a `.tar.gz` with the binary, a `.desktop`
entry, the icon and an `install.sh` that installs under `~/.local`. All output
lands in `dist/` (gitignored). Details and the WiX quirks are in
`installer/README.md`.

CI: `.github/workflows/release.yml` builds all six targets on tag push (or
`workflow_dispatch`) and attaches the artifacts plus `SHA256SUMS.txt` to the
release; `.github/workflows/ci.yml` runs `cargo test --release` on Ubuntu,
Windows and macOS for pushes to `main` and PRs. Every job caches the pinned
Ghostty checkout, Zig's package cache and the Rust build directory.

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
- `src/shell.rs` - Interactive shell choices (cmd / PowerShell / PowerShell Core / Git Bash / bash / zsh / fish)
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
   key (`glyph_key`), and overlay labels by text + size + weight (`ui_layout`,
   which also serves the measuring pass). All three caches are dropped when the
   bundled font registers, since that can change which face resolves.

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
- Config (font size, window geometry, GPU backend, single-instance) is written through `Config::save` on every settings change and again on exit, atomically (temp file + rename, previous file kept as `config.toml.bak`); unknown keys are preserved
- The settings overlay (`Ctrl+,`) also picks the shell new panes spawn with (`config.toml`'s `shell`), and `/` at a bare prompt (or `Ctrl+/`) opens the slash-command palette: `/help`, `/version`, `/ssh <host>`, `/new`
- `/ssh` opens a manager for saved hosts (filesystem-like groups stored in `%APPDATA%/amux/ssh.toml`); the host form stores address, port, user and a private key (`-i` with `IdentitiesOnly=yes`), `Ctrl+K` picks a key from `~/.ssh`, passwords/key passphrases are sealed with Argon2id + AES-256-GCM under a master password (`src/vault.rs`), and `~/.ssh/config` can be imported
