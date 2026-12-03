/// Terminal keyboard input handler - Alacritty-style
///
/// Handles keyboard events similar to how alacritty does:
/// 1. Check for prefix key (Ctrl+B)
/// 2. Handle prefix mode commands (pane, tab, group management)
/// 3. Build ANSI escape sequences for special keys
/// 4. Handle modifier keys (Ctrl, Alt, Shift)
/// 5. Write to terminal PTY

use crate::app::App;
use crate::pane_tree::SplitDirection;
use crate::terminal::Terminal;

/// Handle a keyboard character event with modifier information
/// This follows alacritty's approach to keyboard handling
/// Handle a keyboard character event with modifier information
/// This implements the comprehensive direct hotkey table (Windows Ctrl maps to Mac ⌘)
pub fn handle_key_input(app: &mut App, key: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
    crate::app::__debug_log(&format!("KEY: {} ctrl={} alt={} shift={}", key, ctrl, alt, shift));
    // ─── Close-workspace confirmation: modal ───
    // Confirming closes a workspace and every shell in it, so the dialog
    // swallows keys: Enter confirms, Esc cancels, anything else is ignored.
    if app.pending_group_close.is_some() {
        match key {
            "escape" => app.cancel_close_group(),
            "enter" => app.confirm_close_group(),
            _ => {
                app.redraw_counter += 1;
            }
        }
        return true;
    }

    // ─── System settings overlay: modal ───
    // While it is open every key is consumed by the overlay, so nothing leaks
    // into the terminal PTY.
    if app.show_settings {
        use crate::terminal_render::{SettingsAction, SettingsPage};
        match key {
            // A picker steps back to the rows; the rows close the overlay.
            "escape" => {
                if app.settings_page == SettingsPage::Main {
                    app.close_settings();
                } else {
                    app.apply_settings_action(SettingsAction::Back);
                }
            }
            // The wheel also scrolls a list, but a keyboard should not need it:
            // arrows walk the rows, a page jumps between them and Enter picks.
            "up" => app.move_picker_cursor(-1),
            "down" => app.move_picker_cursor(1),
            "pageup" => app.move_picker_cursor(-(crate::terminal_render::PICKER_VISIBLE as i32)),
            "pagedown" => app.move_picker_cursor(crate::terminal_render::PICKER_VISIBLE as i32),
            // No picker is open on the rows page, so a key that would confirm
            // there still closes the overlay here.
            "enter" | "return" | " " if app.picker_cursor.is_some() => app.confirm_picker(),
            _ => app.close_settings(),
        }
        app.redraw_counter += 1;
        return true;
    }

    // ─── SSH manager: modal while open ───
    if app.show_ssh {
        crate::app::__debug_log(&format!("ssh key: {} ctrl={} alt={} shift={}", key, ctrl, alt, shift));
        use crate::terminal_render::SshMode;
        match key {
            "escape" => match app.ssh_mode {
                SshMode::Browse => app.close_ssh(),
                SshMode::KeyPicker => app.ssh_key_picker_cancel(),
                _ => app.ssh_cancel_form(),
            },
            "enter" | "return" => match app.ssh_mode {
                SshMode::KeyPicker => app.ssh_pick_key(),
                _ => app.ssh_confirm(),
            },
            // Tab walks the host form's fields (Shift+Tab backwards).
            "tab" if app.ssh_mode == SshMode::HostForm && shift => app.ssh_form_focus(-1),
            "tab" if app.ssh_mode == SshMode::HostForm => app.ssh_form_focus(1),
            "up" => match app.ssh_mode {
                SshMode::Browse => app.move_ssh_cursor(-1),
                SshMode::HostForm => app.ssh_form_focus(-1),
                SshMode::KeyPicker => app.move_ssh_key_cursor(-1),
                _ => {}
            },
            "down" => match app.ssh_mode {
                SshMode::Browse => app.move_ssh_cursor(1),
                SshMode::HostForm => app.ssh_form_focus(1),
                SshMode::KeyPicker => app.move_ssh_key_cursor(1),
                _ => {}
            },
            "left" if app.ssh_mode == SshMode::HostForm && ctrl && shift && !alt => {
                app.ssh_form_cursor_word_extend(-1)
            }
            "left" if app.ssh_mode == SshMode::HostForm && shift && !alt => {
                app.ssh_form_cursor_extend(-1)
            }
            "left" if app.ssh_mode == SshMode::HostForm && ctrl && !alt && !shift => {
                app.ssh_form_cursor_word(-1)
            }
            "left" if app.ssh_mode == SshMode::HostForm => app.ssh_form_cursor(-1),
            "right" if app.ssh_mode == SshMode::HostForm && ctrl && shift && !alt => {
                app.ssh_form_cursor_word_extend(1)
            }
            "right" if app.ssh_mode == SshMode::HostForm && shift && !alt => {
                app.ssh_form_cursor_extend(1)
            }
            "right" if app.ssh_mode == SshMode::HostForm && ctrl && !alt && !shift => {
                app.ssh_form_cursor_word(1)
            }
            "right" if app.ssh_mode == SshMode::HostForm => app.ssh_form_cursor(1),
            "home" if app.ssh_mode == SshMode::HostForm && shift => {
                app.ssh_form_home_extend()
            }
            "home" if app.ssh_mode == SshMode::HostForm => app.ssh_form_home(),
            "end" if app.ssh_mode == SshMode::HostForm && shift => app.ssh_form_end_extend(),
            "end" if app.ssh_mode == SshMode::HostForm => app.ssh_form_end(),
            "backspace" if app.ssh_mode == SshMode::HostForm && ctrl && !alt => {
                app.ssh_form_delete_word(false)
            }
            "backspace" => match app.ssh_mode {
                SshMode::HostForm => app.ssh_form_backspace(),
                SshMode::KeyPicker => {}
                _ => app.ssh_input_backspace(),
            },
            "delete" if app.ssh_mode == SshMode::HostForm && ctrl && !alt => {
                app.ssh_form_delete_word(true)
            }
            "delete" if app.ssh_mode == SshMode::HostForm => app.ssh_form_delete(),
            "space" | " " => match app.ssh_mode {
                SshMode::HostForm => { let _ = app.ssh_form_insert(" "); }
                SshMode::KeyPicker => {}
                _ => app.ssh_input_push(' '),
            },
            // Ctrl+V pastes into the focused form field or secret input.
            "v" if app.ssh_mode == SshMode::HostForm && ctrl && !alt && !shift => {
                app.ssh_form_paste()
            }
            "v" if matches!(app.ssh_mode, SshMode::Password | SshMode::Unlock)
                && ctrl
                && !alt
                && !shift =>
            {
                app.ssh_secret_paste()
            }
            // Shift+Insert and Ctrl+Insert are another paste path into the
            // focused form field or secret input.
            "insert" => match app.ssh_mode {
                SshMode::HostForm => app.ssh_form_paste(),
                SshMode::Password | SshMode::Unlock => app.ssh_secret_paste(),
                _ => {}
            },
            // Standard text-editing shortcuts for the host form. Masonry only
            // turns Ctrl+V into ClipboardPaste; the rest arrive as keys.
            _ if app.ssh_mode == SshMode::HostForm
                && ctrl
                && !alt
                && !shift
                && key.eq_ignore_ascii_case("a") =>
            {
                app.ssh_form_select_all()
            }
            _ if app.ssh_mode == SshMode::HostForm
                && ctrl
                && !alt
                && !shift
                && key.eq_ignore_ascii_case("c") =>
            {
                app.ssh_form_copy()
            }
            _ if app.ssh_mode == SshMode::HostForm
                && ctrl
                && !alt
                && !shift
                && key.eq_ignore_ascii_case("x") =>
            {
                app.ssh_form_cut()
            }
            _ if app.ssh_mode == SshMode::HostForm
                && ctrl
                && !alt
                && !shift
                && key.eq_ignore_ascii_case("z") =>
            {
                app.ssh_form_undo()
            }
            _ if app.ssh_mode == SshMode::HostForm
                && ctrl
                && !alt
                && shift
                && key.eq_ignore_ascii_case("z") =>
            {
                app.ssh_form_redo()
            }
            _ if app.ssh_mode == SshMode::HostForm
                && ctrl
                && !alt
                && !shift
                && key.eq_ignore_ascii_case("y") =>
            {
                app.ssh_form_redo()
            }
            // Host list commands only make sense on the tree.
            _ if app.ssh_mode == SshMode::Browse && ctrl && !alt && key == "n" => {
                app.ssh_new_host_form()
            }
            _ if app.ssh_mode == SshMode::Browse && ctrl && !alt && key == "e" => {
                app.ssh_edit_host_form()
            }
            _ if app.ssh_mode == SshMode::Browse && ctrl && shift && !alt && key == "p" => {
                app.ssh_clear_password()
            }
            _ if app.ssh_mode == SshMode::Browse && ctrl && !alt && key == "d" => app.ssh_delete(),
            _ if app.ssh_mode == SshMode::Browse && ctrl && !alt && key == "p" => {
                app.ssh_password_form()
            }
            _ if app.ssh_mode == SshMode::Browse && ctrl && !alt && key == "i" => {
                app.ssh_import_openssh()
            }
            // Ctrl+K calls the key picker from the form, where typing a long
            // path by hand is the only alternative.
            _ if app.ssh_mode == SshMode::HostForm && ctrl && !alt && key == "k" => {
                app.ssh_open_key_picker()
            }
            _ if !ctrl && !alt && key.chars().count() == 1 => {
                if let Some(ch) = key.chars().next() {
                    match app.ssh_mode {
                        SshMode::HostForm => { let _ = app.ssh_form_insert(&ch.to_string()); }
                        SshMode::KeyPicker => {}
                        _ => app.ssh_input_push(ch),
                    }
                }
            }
            _ => {}
        }
        app.redraw_counter += 1;
        return true;
    }

    // ─── `/help` and `/version` panels: any key closes ───
    if app.close_command_info() {
        return true;
    }

    // ─── Command palette: modal while open ───
    // The query is filtered live; Enter runs the highlighted row, Esc closes.
    // Every key is consumed, so nothing leaks into the shell behind it.
    if app.show_command {
        match key {
            "escape" => app.close_command(),
            "enter" | "return" => app.run_selected_command(),
            "up" => app.move_command_cursor(-1),
            "down" => app.move_command_cursor(1),
            "backspace" => app.command_backspace(),
            "space" | " " => app.command_push(' '),
            _ if !ctrl && !alt && key.chars().count() == 1 => {
                if let Some(ch) = key.chars().next() {
                    app.command_push(ch);
                }
            }
            _ => {}
        }
        app.redraw_counter += 1;
        return true;
    }

    // ─── tmux-style prefix: next key is a multiplexer command ───
    // The prefix key itself is Ctrl+B and the second key is often pressed with
    // Ctrl still held (`Ctrl+B x` closes the pane), so modifiers do not gate
    // the dispatch: while prefix_mode is set, every key is a command.
    if app.prefix_mode {
        app.handle_key(key);
        app.redraw_counter += 1;
        return true;
    }

    // ─── Workspaces (Groups) ───
    if ctrl && !shift && !alt && key == "n" {
        app.add_group();
        return true;
    }
    if ctrl && !shift && !alt {
        if let Ok(num) = key.parse::<usize>() {
            if num >= 1 && num <= 8 {
                app.switch_group(num - 1);
                return true;
            }
            if num == 9 {
                if !app.groups.is_empty() {
                    app.switch_group(app.groups.len() - 1);
                }
                return true;
            }
        }
    }
    if ctrl && (alt || shift) && key == "]" {
        app.next_group();
        return true;
    }
    if ctrl && (alt || shift) && key == "[" {
        app.prev_group();
        return true;
    }
    if ctrl && shift && !alt && key == "w" {
        app.remove_group();
        return true;
    }
    if ctrl && shift && !alt && key == "r" {
        app.rename_active_group();
        return true;
    }
    if ctrl && alt && !shift && key == "e" {
        app.edit_active_group_description();
        return true;
    }
    if ctrl && !shift && !alt && key == "b" {
        app.prefix_mode = true;
        app.status_message = "PREFIX - waiting for command...".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && alt && !shift && key == "b" {
        app.show_right_sidebar = !app.show_right_sidebar;
        app.status_message = format!("Right sidebar visibility: {}", app.show_right_sidebar);
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && shift && !alt && key == "e" {
        app.status_message = "Right sidebar focused".to_string();
        app.redraw_counter += 1;
        return true;
    }

    // ─── Surfaces (Tabs) ───
    if ctrl && !shift && !alt && key == "t" {
        app.add_tab();
        return true;
    }
    if ctrl && shift && !alt && key == "]" {
        app.next_tab();
        return true;
    }
    if ctrl && shift && !alt && key == "[" {
        app.prev_tab();
        return true;
    }
    if ctrl && !shift && !alt && key == "tab" {
        app.next_tab();
        return true;
    }
    if ctrl && shift && !alt && key == "tab" {
        app.prev_tab();
        return true;
    }
    if alt && !ctrl && !shift {
        if let Ok(num) = key.parse::<usize>() {
            if num >= 1 && num <= 8 {
                app.switch_tab(num - 1);
                return true;
            }
            if num == 9 {
                if let Some(group) = app.active_group() {
                    if !group.tabs.is_empty() {
                        app.switch_tab(group.tabs.len() - 1);
                    }
                }
                return true;
            }
        }
    }
    if ctrl && !shift && !alt && key == "w" {
        app.remove_tab();
        return true;
    }

    // ─── Split Panes ───
    if ctrl && !shift && !alt && key == "d" {
        app.split_pane(SplitDirection::Horizontal);
        app.status_message = "Split right".to_string();
        return true;
    }
    if ctrl && shift && !alt && key == "d" {
        app.split_pane(SplitDirection::Vertical);
        app.status_message = "Split down".to_string();
        return true;
    }
    if ctrl && alt && !shift {
        match key {
            "left" => { app.focus_pane_directionally("left"); return true; }
            "right" => { app.focus_pane_directionally("right"); return true; }
            "up" => { app.focus_pane_directionally("up"); return true; }
            "down" => { app.focus_pane_directionally("down"); return true; }
            _ => {}
        }
    }
    if ctrl && shift && !alt && key == "h" {
        app.status_message = "Flash focused pane".to_string();
        app.redraw_counter += 1;
        return true;
    }

    // ─── Browser ───
    if ctrl && shift && !alt && key == "l" {
        app.status_message = "Open browser in split".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "l" {
        app.status_message = "Focus address bar".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "[" {
        app.status_message = "Browser back".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "]" {
        app.status_message = "Browser forward".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "r" {
        app.status_message = "Reload browser page".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && alt && !shift && key == "i" {
        app.status_message = "Toggle Developer Tools".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && alt && !shift && key == "c" {
        app.status_message = "Show JavaScript Console".to_string();
        app.redraw_counter += 1;
        return true;
    }

    // ─── Notifications ───
    if ctrl && !shift && !alt && key == "i" {
        app.status_message = "Show notifications panel".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && shift && !alt && key == "u" {
        app.status_message = "Jump to latest unread notification".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && alt && !shift && key == "u" {
        app.status_message = "Toggle current item unread state".to_string();
        app.redraw_counter += 1;
        return true;
    }

    // ─── Find ───
    if ctrl && !shift && !alt && key == "f" {
        app.status_message = "Find".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && shift && !alt && key == "f" {
        app.status_message = "Find in directory".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "g" {
        app.status_message = "Find next".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && alt && !shift && key == "g" {
        app.status_message = "Find previous".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && alt && shift && key == "f" {
        app.status_message = "Hide find bar".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "e" {
        app.status_message = "Use selection for find".to_string();
        app.redraw_counter += 1;
        return true;
    }

    // ─── Terminal ───
    if ctrl && !shift && !alt && key == "k" {
        if let Some(group) = app.groups.get_mut(app.active_group_index) {
            if let Some(tab) = group.tabs.get_mut(group.active_tab_index) {
                if let Some((pane, _)) = tab.pane_tree.find_mut(tab.active_pane_id) {
                    pane.terminal.scroll_to_bottom();
                    app.redraw_counter += 1;
                    app.status_message = "Cleared scrollback".to_string();
                }
            }
        }
        return true;
    }
    if ctrl && !shift && !alt && key == "v" {
        let text = app.clipboard_text().unwrap_or_default();
        if text.is_empty() {
            app.status_message = "Clipboard empty".to_string();
        } else if let Some(pane) = app.active_pane_mut() {
            let _ = pane.terminal.paste_text(&text);
            app.status_message = "Pasted text".to_string();
            app.redraw_counter += 1;
        }
        return true;
    }
    if shift && !ctrl && !alt && (key == "pageup" || key == "pagedown") {
        let rows = app
            .active_pane()
            .map(|p| p.terminal.grid_rows() as i32)
            .unwrap_or(20);
        let delta = if key == "pageup" { rows } else { -rows };
        app.scroll_terminal(delta);
        return true;
    }
    if ctrl && !shift && !alt && (key == "+" || key == "=") {
        app.font_size = (app.font_size + 1.0).min(72.0);
        app.status_message = format!("Font size: {}", app.font_size);
        app.persist_config();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "-" {
        app.font_size = (app.font_size - 1.0).max(6.0);
        app.status_message = format!("Font size: {}", app.font_size);
        app.persist_config();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "0" {
        app.font_size = 18.0;
        app.status_message = "Font size: 18".to_string();
        app.persist_config();
        app.redraw_counter += 1;
        return true;
    }

    // ─── Window ───
    if ctrl && shift && !alt && key == "n" {
        app.status_message = "New window".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && shift && !alt && key == "o" {
        app.status_message = "Reopen previous session".to_string();
        app.redraw_counter += 1;
        return true;
    }
    if ctrl && !shift && !alt && key == "," {
        app.toggle_settings();
        return true;
    }
    if ctrl && shift && !alt && key == "," {
        crate::config::open_config_dir();
        app.status_message = "Opened config directory".to_string();
        app.redraw_counter += 1;
        return true;
    }

    // A slash at a bare prompt opens the command palette instead of being
    // typed into the shell; Ctrl+/ opens it anywhere. After Esc dismisses the
    // palette, the next slash is typed literally so paths stay enterable.
    if key == "/" {
        let bare_prompt = !ctrl
            && !alt
            && app
                .active_pane()
                .map_or(false, |pane| pane.terminal.prompt_is_empty());
        if (ctrl && !alt) || (bare_prompt && !app.command_dismissed) {
            app.open_command();
            return true;
        }
    }

    // Not a shortcut - forward to active terminal PTY
    app.command_dismissed = false;
    if let Some(pane) = app.active_pane_mut() {
        send_to_terminal(&mut pane.terminal, key, ctrl, alt, shift);
        return true;
    }

    false
}

/// Send key input to terminal PTY - Alacritty-style
/// Converts key events to appropriate escape sequences
fn send_to_terminal(term: &mut Terminal, key: &str, ctrl: bool, alt: bool, shift: bool) {
    // Build modifier flags like alacritty does
    let mods = build_modifiers(ctrl, alt, shift);

    // Check if we should build an escape sequence
    let need_sequence = should_build_sequence(key, ctrl, alt, shift);

    let bytes = if need_sequence {
        build_ansi_sequence(key, mods, ctrl, alt, shift)
    } else {
        // Simple character or text with optional ESC prefix for Alt
        let mut bytes = Vec::with_capacity(key.len() + 1);
        if alt && key.len() == 1 {
            bytes.push(b'\x1b'); // Alt prefix with ESC
        }
        bytes.extend_from_slice(key.as_bytes());
        bytes
    };

    // Write to PTY
    if !bytes.is_empty() {
        let _ = term.write_input(&bytes);
    }
}

/// Build modifier flags bitfield (alacritty-style)
fn build_modifiers(ctrl: bool, alt: bool, shift: bool) -> u8 {
    let mut mods = 0u8;
    if shift {
        mods |= 0b0000_0001; // SHIFT = +1
    }
    if alt {
        mods |= 0b0000_0010; // ALT = +2
    }
    if ctrl {
        mods |= 0b0000_0100; // CONTROL = +4
    }
    mods
}

/// Determine if we should build an escape sequence for this key
fn should_build_sequence(key: &str, ctrl: bool, alt: bool, _shift: bool) -> bool {
    matches!(key,
        "up" | "down" | "left" | "right"
        | "home" | "end" | "pageup" | "pagedown"
        | "insert" | "delete"
        | "f1" | "f2" | "f3" | "f4" | "f5" | "f6"
        | "f7" | "f8" | "f9" | "f10" | "f11" | "f12"
        | "enter" | "backspace" | "escape" | "tab" | "space"
    ) || (ctrl || (alt && key.len() == 1))
}

/// Build ANSI escape sequence for a key with modifiers
/// Following alacritty's approach
fn build_ansi_sequence(key: &str, mods: u8, ctrl: bool, alt: bool, shift: bool) -> Vec<u8> {
    // For simple Ctrl+letter, generate control character
    if ctrl && !alt && key.len() == 1 && key >= "a" && key <= "z" {
        let ctrl_char = (key.as_bytes()[0] - b'a' + 1) as u8;
        return vec![ctrl_char];
    }

    // For special keys, build escape sequences
    let (base, terminator) = match key {
        "up" => ("A", ""),
        "down" => ("B", ""),
        "right" => ("C", ""),
        "left" => ("D", ""),
        "home" => ("H", ""),
        "end" => ("F", ""),
        "pageup" => ("", "5~"),
        "pagedown" => ("", "6~"),
        "insert" => ("", "2~"),
        "delete" => ("", "3~"),
        "f1" => ("P", ""),
        "f2" => ("Q", ""),
        "f3" => ("R", ""),
        "f4" => ("S", ""),
        "f5" => ("", "15~"),
        "f6" => ("", "17~"),
        "f7" => ("", "18~"),
        "f8" => ("", "19~"),
        "f9" => ("", "20~"),
        "f10" => ("", "21~"),
        "f11" => ("", "23~"),
        "f12" => ("", "24~"),
        "enter" => return vec![b'\r'],
        "backspace" => return vec![b'\x7f'],
        "escape" => return vec![b'\x1b'],
        "tab" => {
            if shift {
                return b"\x1b[Z".to_vec(); // Shift+Tab
            }
            return vec![b'\t'];
        }
        "space" => {
            if ctrl {
                return vec![0x00]; // Ctrl+Space = NUL
            }
            return b" ".to_vec();
        }
        _ => return key.as_bytes().to_vec(),
    };

    // Build CSI sequence: \x1b[<base>;<mods><terminator>
    let mut result = Vec::new();
    result.push(b'\x1b'); // ESC
    result.push(b'[');    // CSI

    if !base.is_empty() {
        // Arrow keys: \x1b[<base> or \x1b[1;<mods><base>
        if mods != 0 {
            result.extend_from_slice(b"1;");
            // Encode modifiers: 1 + mod_bits
            let mod_num = mods + 1;
            result.extend_from_slice(format!("{}", mod_num).as_bytes());
        }
        result.extend_from_slice(base.as_bytes());
    } else {
        // Function keys with ~: \x1b[<number>;<mods>~
        result.extend_from_slice(terminator[..terminator.len()-1].as_bytes());
        if mods != 0 {
            let mod_num = mods + 1;
            result.push(b';');
            result.extend_from_slice(format!("{}", mod_num).as_bytes());
        }
        result.push(terminator.as_bytes()[terminator.len()-1]);
    }

    result
}
