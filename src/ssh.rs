//! SSH host bookkeeping.
//!
//! Hosts live in a small filesystem-like tree: `groups` are directory paths
//! (`work`, `work/prod`) and every host has a full path (`work/prod/db1`).
//! The tree is stored in `%APPDATA%/amux/ssh.toml`; passwords and key
//! passphrases are sealed by [`crate::vault`] and never appear in plaintext.
//!
//! A connection is still made by the system `ssh`, so agent/key auth keeps
//! working; saving a password only lets amux answer ssh's prompt for you.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::vault::{self, Sealed, VaultKey};

/// One host (or key) in the tree.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SshHost {
    /// Full path in the tree, e.g. `work/prod/db1`.
    pub path: String,
    /// Host name or address passed to `ssh`.
    pub host: String,
    /// Port; 0 means ssh's default.
    #[serde(default)]
    pub port: u16,
    /// Login user; empty means ssh's default (the local user).
    #[serde(default)]
    pub user: String,
    /// Private key path (`-i`); empty means ssh's defaults/agent.
    #[serde(default)]
    pub key_path: String,
    /// Sealed password, when one is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<StoredSecret>,
}

impl SshHost {
    /// Whether this host authenticates with an explicit private key.
    pub fn has_key(&self) -> bool {
        !self.key_path.trim().is_empty()
    }

    /// File name of the configured key, for the host list.
    pub fn key_name(&self) -> Option<String> {
        let path = self.key_path.trim();
        if path.is_empty() {
            return None;
        }
        let name = Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        Some(name)
    }
}

/// A sealed secret as it sits in the TOML file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredSecret {
    pub nonce: String,
    pub data: String,
}

/// Vault parameters: the salt and a known-plaintext check blob.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultMeta {
    pub salt: String,
    pub check_nonce: String,
    pub check: String,
}

/// The whole store: vault metadata, group paths and hosts.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SshStore {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<VaultMeta>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub hosts: Vec<SshHost>,
}

/// One row of the browsable tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Group(String),
    Host(String),
}

impl Entry {
    pub fn path(&self) -> &str {
        match self {
            Entry::Group(path) | Entry::Host(path) => path,
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self, Entry::Group(_))
    }
}

/// A host parsed out of an OpenSSH `config` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedHost {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: String,
}

/// Fields of the `/ssh` host form, in tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostField {
    /// Tree path (`work/prod/db1`); fixed while editing.
    Path,
    /// Host name or address.
    Host,
    /// Port (`1`–`65535`, empty for ssh's default).
    Port,
    /// Login user.
    User,
    /// Login password (stored in the vault).
    Password,
    /// Private key (`-i`).
    Key,
}

impl HostField {
    /// Every field in tab order.
    pub const ALL: [HostField; 6] = [
        HostField::Path,
        HostField::Host,
        HostField::Port,
        HostField::User,
        HostField::Password,
        HostField::Key,
    ];

    pub fn index(self) -> usize {
        match self {
            HostField::Path => 0,
            HostField::Host => 1,
            HostField::Port => 2,
            HostField::User => 3,
            HostField::Password => 4,
            HostField::Key => 5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HostField::Path => "名称",
            HostField::Host => "主机",
            HostField::Port => "端口",
            HostField::User => "用户",
            HostField::Password => "密码",
            HostField::Key => "私钥",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            HostField::Path => "work/prod/db1",
            HostField::Host => "10.0.0.5 或 example.com",
            HostField::Port => "22（留空使用 ssh 默认）",
            HostField::User => "root（留空使用当前用户）",
            HostField::Password => "留空则不存密码，改用私钥或交互输入",
            HostField::Key => "~/.ssh/id_ed25519（留空使用 agent/默认密钥）",
        }
    }
}

/// A validated host form, ready to be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostValues {
    pub path: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub key_path: String,
}

/// Editable copy of a [`SshHost`] backing the `/ssh` host form.
#[derive(Debug, Clone, Default)]
pub struct HostForm {
    pub path: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: String,
    pub key_path: String,
    /// Path being edited; `None` while creating a host, which also makes the
    /// name field editable. Renaming a stored host is delete + add, so an edit
    /// keeps its vault AAD (the path) stable.
    pub editing: Option<String>,
    /// Index into [`HostField::ALL`] of the field the keyboard edits.
    pub focus: usize,
    /// Cursor position (in chars) inside each field, indexed by
    /// [`HostField::index`]. Editing inserts/removes *here*, so the caret can
    /// sit anywhere in a field — not just at its tail.
    cursors: [usize; HostField::ALL.len()],
    /// Anchor of the focused field's selection, in char indices. `None` when
    /// nothing is selected; the caret is the other end of the range.
    anchor: Option<usize>,
    /// Snapshots taken before edits, oldest first (Ctrl+Z).
    undo: Vec<FormSnapshot>,
    /// Snapshots popped by undo, available again for redo (Ctrl+Y).
    redo: Vec<FormSnapshot>,
    /// Kind of the last edit, so a run of typing or repeated Backspace undoes
    /// as one step instead of one character at a time.
    last_edit: Option<EditKind>,
}

/// A field's text and caret before an edit.
#[derive(Debug, Clone)]
struct FormSnapshot {
    field: HostField,
    text: String,
    cursor: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Backspace,
    Delete,
    /// Multi-character insert (paste); never coalesced with typing.
    Paste,
    /// Cut or any edit that should always be its own undo step.
    Other,
}



impl HostForm {
    /// An empty form for a new host, focused on the name.
    pub fn new_host() -> Self {
        Self::default()
    }

    /// A form prefilled from a stored host, focused on the host field.
    pub fn from_host(host: &SshHost) -> Self {
        let mut form = Self {
            path: host.path.clone(),
            host: host.host.clone(),
            port: if host.port == 0 {
                String::new()
            } else {
                host.port.to_string()
            },
            user: host.user.clone(),
            // The sealed password is never shown; type a new one to replace it.
            password: String::new(),
            key_path: host.key_path.clone(),
            editing: Some(host.path.clone()),
            focus: HostField::Host.index(),
            cursors: [0; HostField::ALL.len()],
            anchor: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
        };
        form.sync_cursors();
        form
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// The mutable text of one field.
    pub fn field_mut(&mut self, field: HostField) -> &mut String {
        match field {
            HostField::Path => &mut self.path,
            HostField::Host => &mut self.host,
            HostField::Port => &mut self.port,
            HostField::User => &mut self.user,
            HostField::Password => &mut self.password,
            HostField::Key => &mut self.key_path,
        }
    }
    /// The text of one field.
    pub fn field(&self, field: HostField) -> &str {
        match field {
            HostField::Path => &self.path,
            HostField::Host => &self.host,
            HostField::Port => &self.port,
            HostField::User => &self.user,
            HostField::Password => &self.password,
            HostField::Key => &self.key_path,
        }
    }

    /// Whether a field accepts keyboard input (the name is fixed on edits).
    pub fn is_editable(&self, field: HostField) -> bool {
        !(self.is_editing() && field == HostField::Path)
    }

    /// Push every field's cursor to its end (a freshly populated form).
    pub fn sync_cursors(&mut self) {
        for (i, field) in HostField::ALL.iter().enumerate() {
            self.cursors[i] = self.field(*field).chars().count();
        }
    }

    /// Character index the caret sits at inside a field.
    pub fn cursor(&self, field: HostField) -> usize {
        self.cursors[field.index()].min(self.field(field).chars().count())
    }

    /// Insert `text` at the caret, replacing the selection, and move the caret
    /// past it. Only the character kinds a field accepts are kept (port digits,
    /// no spaces except in the key path, control characters dropped).
    ///
    /// Returns `true` when anything was actually injected into the field.
    pub fn insert(&mut self, text: &str) -> bool {
        crate::app::__debug_log(&format!("ssh insert: focus={} accepted={:?}", self.focused().label(), text));
        let field = self.focused();
        if !self.is_editable(field) {
            return false;
        }
        let accepted: String = text
            .chars()
            .filter(|&ch| {
                if ch.is_control() {
                    return false;
                }
                if field == HostField::Port && !ch.is_ascii_digit() {
                    return false;
                }
                if field != HostField::Key
                    && field != HostField::Password
                    && ch.is_whitespace()
                {
                    return false;
                }
                true
            })
            .collect();
        if accepted.is_empty() {
            return false;
        }
        // A paste is its own undo step; typing coalesces into one.
        let kind = if accepted.chars().count() > 1 {
            EditKind::Paste
        } else {
            EditKind::Insert
        };
        self.snapshot(kind);
        let (start, end) = self.selection().unwrap_or_else(|| {
            let pos = self.cursor(field);
            (pos, pos)
        });
        let mut chars: Vec<char> = self.field(field).chars().collect();
        let room = 300usize.saturating_sub(chars.len().saturating_sub(end - start));
        let take = accepted.chars().count().min(room);
        chars.splice(start..end, accepted.chars().take(take));
        *self.field_mut(field) = chars.into_iter().collect();
        self.cursors[field.index()] = start + take;
        self.anchor = None;
        crate::app::__debug_log(&format!("ssh insert: field={} pos={} text={:?}", field.label(), start, self.field(field)));
        true
    }

    /// Delete the selection, or the char before the caret (Backspace).
    pub fn backspace(&mut self) {
        let field = self.focused();
        if !self.is_editable(field) {
            return;
        }
        if self.delete_selection(EditKind::Backspace) {
            return;
        }
        let pos = self.cursor(field);
        if pos == 0 {
            return;
        }
        self.snapshot(EditKind::Backspace);
        let mut chars: Vec<char> = self.field(field).chars().collect();
        chars.remove(pos - 1);
        *self.field_mut(field) = chars.into_iter().collect();
        self.cursors[field.index()] = pos - 1;
        self.anchor = None;
    }

    /// Delete the selection, or the char at the caret (Delete).
    pub fn delete_forward(&mut self) {
        let field = self.focused();
        if !self.is_editable(field) {
            return;
        }
        if self.delete_selection(EditKind::Delete) {
            return;
        }
        let pos = self.cursor(field);
        let mut chars: Vec<char> = self.field(field).chars().collect();
        if pos >= chars.len() {
            return;
        }
        self.snapshot(EditKind::Delete);
        chars.remove(pos);
        *self.field_mut(field) = chars.into_iter().collect();
        self.anchor = None;
    }

    /// Delete the word before (Ctrl+Backspace) or after (Ctrl+Delete) the caret.
    pub fn delete_word(&mut self, forward: bool) {
        let field = self.focused();
        if !self.is_editable(field) {
            return;
        }
        let kind = if forward {
            EditKind::Delete
        } else {
            EditKind::Backspace
        };
        if self.delete_selection(kind) {
            return;
        }
        let chars: Vec<char> = self.field(field).chars().collect();
        let len = chars.len();
        let pos = self.cursor(field);
        let (start, end) = if forward {
            let mut end = pos;
            while end < len && chars[end].is_whitespace() {
                end += 1;
            }
            while end < len && !chars[end].is_whitespace() {
                end += 1;
            }
            (pos, end)
        } else {
            let mut start = pos;
            while start > 0 && chars[start - 1].is_whitespace() {
                start -= 1;
            }
            while start > 0 && !chars[start - 1].is_whitespace() {
                start -= 1;
            }
            (start, pos)
        };
        if start == end {
            return;
        }
        self.snapshot(kind);
        let mut chars = chars;
        chars.drain(start..end);
        *self.field_mut(field) = chars.into_iter().collect();
        self.cursors[field.index()] = start;
        self.anchor = None;
    }

    /// The focused field's selection as a normalized `(start, end)` char range.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        let caret = self.cursor(self.focused());
        let (start, end) = if anchor <= caret {
            (anchor, caret)
        } else {
            (caret, anchor)
        };
        (start < end).then_some((start, end))
    }

    /// Select the whole focused field (Ctrl+A).
    pub fn select_all(&mut self) {
        let field = self.focused();
        if !self.is_editable(field) {
            return;
        }
        self.anchor = Some(0);
        self.cursors[field.index()] = self.field(field).chars().count();
        self.last_edit = None;
    }

    /// The selected text of the focused field, if any (Ctrl+C).
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        Some(
            self.field(self.focused())
                .chars()
                .skip(start)
                .take(end - start)
                .collect(),
        )
    }

    /// Remove the selection (Ctrl+X); returns whether there was one.
    pub fn cut(&mut self) -> bool {
        self.delete_selection(EditKind::Other)
    }

    /// Undo the last edit; returns whether anything changed.
    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        self.push_redo_current();
        self.restore(snap);
        true
    }

    /// Redo the last undone edit; returns whether anything changed.
    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.redo.pop() else {
            return false;
        };
        let field = self.focused();
        self.undo.push(FormSnapshot {
            field,
            text: self.field(field).to_string(),
            cursor: self.cursor(field),
        });
        self.restore(snap);
        true
    }

    fn push_redo_current(&mut self) {
        let field = self.focused();
        self.redo.push(FormSnapshot {
            field,
            text: self.field(field).to_string(),
            cursor: self.cursor(field),
        });
    }

    fn restore(&mut self, snap: FormSnapshot) {
        self.focus = snap.field.index();
        *self.field_mut(snap.field) = snap.text;
        self.cursors[snap.field.index()] = snap.cursor;
        self.anchor = None;
        self.last_edit = None;
    }

    /// Record the focused field before an edit. Consecutive edits of the same
    /// kind (typing, repeated Backspace) collapse into one undo step.
    fn snapshot(&mut self, kind: EditKind) {
        let coalesce = !matches!(kind, EditKind::Paste | EditKind::Other)
            && self.last_edit == Some(kind);
        if coalesce {
            return;
        }
        let field = self.focused();
        self.undo.push(FormSnapshot {
            field,
            text: self.field(field).to_string(),
            cursor: self.cursor(field),
        });
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last_edit = Some(kind);
    }

    /// Remove the selected range and put the caret at its start.
    fn delete_selection(&mut self, kind: EditKind) -> bool {
        let field = self.focused();
        if !self.is_editable(field) {
            return false;
        }
        let Some((start, end)) = self.selection() else {
            return false;
        };
        self.snapshot(kind);
        let mut chars: Vec<char> = self.field(field).chars().collect();
        chars.drain(start..end);
        *self.field_mut(field) = chars.into_iter().collect();
        self.cursors[field.index()] = start;
        self.anchor = None;
        true
    }

    /// Move the caret `delta` chars, clamped to the field.
    pub fn move_cursor(&mut self, delta: i32) {
        self.move_cursor_by(delta, false);
    }

    /// Move the caret `delta` chars while extending the selection (Shift+←/→).
    pub fn move_cursor_extend(&mut self, delta: i32) {
        self.move_cursor_by(delta, true);
    }

    fn move_cursor_by(&mut self, delta: i32, extend: bool) {
        let field = self.focused();
        if !self.is_editable(field) {
            return;
        }
        let len = self.field(field).chars().count();
        let next = self.cursor(field) as i32 + delta;
        self.set_caret(next.clamp(0, len as i32) as usize, extend);
    }

    /// Put the caret at the start (Home) of the focused field.
    pub fn home(&mut self) {
        self.set_caret(0, false);
    }

    /// Extend the selection to the start of the field (Shift+Home).
    pub fn home_extend(&mut self) {
        self.set_caret(0, true);
    }

    /// Put the caret at the end (End) of the focused field.
    pub fn end(&mut self) {
        let field = self.focused();
        if self.is_editable(field) {
            let len = self.field(field).chars().count();
            self.set_caret(len, false);
        }
    }

    /// Extend the selection to the end of the field (Shift+End).
    pub fn end_extend(&mut self) {
        let field = self.focused();
        if self.is_editable(field) {
            let len = self.field(field).chars().count();
            self.set_caret(len, true);
        }
    }

    /// Move the caret one word. `delta` positive moves right, negative left.
    pub fn move_cursor_word(&mut self, delta: i32) {
        self.move_cursor_word_by(delta, false);
    }

    /// Move the caret one word while extending the selection (Ctrl+Shift+←/→).
    pub fn move_cursor_word_extend(&mut self, delta: i32) {
        self.move_cursor_word_by(delta, true);
    }

    fn move_cursor_word_by(&mut self, delta: i32, extend: bool) {
        let field = self.focused();
        if !self.is_editable(field) {
            return;
        }
        let chars: Vec<char> = self.field(field).chars().collect();
        let len = chars.len();
        let mut pos = self.cursor(field);
        if delta >= 0 {
            // Right: skip the current run, then a run of word chars.
            while pos < len && chars[pos].is_whitespace() {
                pos += 1;
            }
            while pos < len && !chars[pos].is_whitespace() {
                pos += 1;
            }
        } else {
            // Left: skip trailing spaces, then back over a word.
            while pos > 0 && chars[pos - 1].is_whitespace() {
                pos -= 1;
            }
            while pos > 0 && !chars[pos - 1].is_whitespace() {
                pos -= 1;
            }
        }
        self.set_caret(pos, extend);
    }

    /// Move the caret, optionally extending the selection from its anchor.
    /// A plain move drops the selection and breaks an undo run.
    fn set_caret(&mut self, pos: usize, extend: bool) {
        let field = self.focused();
        if !self.is_editable(field) {
            return;
        }
        let len = self.field(field).chars().count();
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor(field));
            }
        } else {
            self.anchor = None;
        }
        self.cursors[field.index()] = pos.min(len);
        self.last_edit = None;
    }

    /// Move focus by `delta`, skipping the fixed name field on edits.
    pub fn focus_next(&mut self, delta: i32) {
        let mut index = self.focus as i32;
        for _ in 0..HostField::ALL.len() {
            index = (index + delta).rem_euclid(HostField::ALL.len() as i32);
            if self.is_editable(HostField::ALL[index as usize]) {
                break;
            }
        }
        self.focus = index as usize;
        self.anchor = None;
        self.last_edit = None;
    }

    /// Focus a field by index; ignored when that field is read-only.
    pub fn focus_field(&mut self, index: usize) {
        if let Some(field) = HostField::ALL.get(index) {
            if self.is_editable(*field) {
                self.focus = index;
                self.cursors[field.index()] = self.field(*field).chars().count();
                self.anchor = None;
                self.last_edit = None;
            }
        }
    }

    /// The field the keyboard edits.
    pub fn focused(&self) -> HostField {
        HostField::ALL[self.focus.min(HostField::ALL.len() - 1)]
    }



    /// Validate the fields into connection settings.
    pub fn values(&self) -> Result<HostValues, String> {
        let path = match &self.editing {
            Some(path) => path.clone(),
            None => normalize_path(&self.path),
        };
        if path.is_empty() {
            return Err("名称不能为空，格式: 分组/名称".to_string());
        }
        let host = self.host.trim().to_string();
        if host.is_empty() {
            return Err("主机地址不能为空".to_string());
        }
        if host.chars().any(char::is_whitespace) {
            return Err("主机地址不能包含空格".to_string());
        }
        let port = parse_port_field(&self.port)?;
        let user = self.user.trim().to_string();
        if user.chars().any(char::is_whitespace) {
            return Err("用户名不能包含空格".to_string());
        }
        let password = if self.password.is_empty() {
            None
        } else {
            Some(self.password.clone())
        };
        let key_path = normalize_key_path(&self.key_path)?;
        Ok(HostValues {
            path,
            host,
            port,
            user,
            password,
            key_path,
        })
    }
}

/// Parse the form's port field: empty means ssh's default.
pub fn parse_port_field(text: &str) -> Result<u16, String> {
    let text = text.trim();
    if text.is_empty() || text == "0" {
        return Ok(0);
    }
    if !text.chars().all(|ch| ch.is_ascii_digit()) {
        return Err(format!("端口必须是数字: {text}"));
    }
    match text.parse::<u32>() {
        Ok(port) if (1..=65535).contains(&port) => Ok(port as u16),
        _ => Err(format!("端口超出范围 (1-65535): {text}")),
    }
}

/// Normalize a key path typed into the form.
///
/// Empty stays empty (agent/default keys). A bare file name is looked up in
/// `~/.ssh`, a public key path is accepted as a shorthand for its private
/// sibling, `~/` is expanded for the existence check, and a missing key is
/// reported before the host is saved.
pub fn normalize_key_path(text: &str) -> Result<String, String> {
    let typed = text.trim().trim_matches('"').trim_matches('\'');
    if typed.is_empty() {
        return Ok(String::new());
    }
    // `id_ed25519` almost certainly means `~/.ssh/id_ed25519`.
    let bare = !typed.contains('/') && !typed.contains('\\') && !Path::new(typed).is_absolute();
    let base = if bare {
        format!("~/.ssh/{typed}")
    } else {
        typed.to_string()
    };
    let private = match base.strip_suffix(".pub") {
        Some(stem) if Path::new(&expand_home(stem)).is_file() => stem.to_string(),
        _ => base,
    };
    let expanded = expand_home(&private);
    if !Path::new(&expanded).is_file() {
        return Err(format!("私钥不存在: {expanded}"));
    }
    Ok(private)
}

/// Candidate private keys in `~/.ssh`, as `~/.ssh/<name>` strings.
///
/// Only regular files that look like keys are offered: `id_*` names or a file
/// whose head says `PRIVATE KEY`. Public halves, `config`, `known_hosts` and
/// `authorized_keys` are skipped.
pub fn discover_private_keys() -> Vec<String> {
    let dir = expand_home("~/.ssh");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().map(|kind| kind.is_file()).unwrap_or(false))
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            is_private_key_candidate(&name, &entry.path())
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| format!("~/.ssh/{name}"))
        .collect()
}

fn is_private_key_candidate(name: &str, path: &Path) -> bool {
    if name.ends_with(".pub") || name.starts_with('.') {
        return false;
    }
    if matches!(
        name,
        "config" | "known_hosts" | "known_hosts.old" | "authorized_keys" | "authorized_keys2"
            | "environment" | "rc"
    ) {
        return false;
    }
    if name.starts_with("id_") {
        return true;
    }
    // Keys are often named after the host; paint with a text sniff instead of
    // guessing from the name (old PEM keys are text too).
    use std::io::Read;
    let mut head = [0u8; 64];
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let read = file.read(&mut head).unwrap_or(0);
    String::from_utf8_lossy(&head[..read]).contains("PRIVATE KEY")
}

/// Trim `/`, drop empty segments: `//work//prod/` → `work/prod`.
pub fn normalize_path(path: &str) -> String {
    path.split('/')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// The last segment of a path.
pub fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Depth of a path (`a` → 0, `a/b` → 1).
pub fn depth(path: &str) -> usize {
    path.matches('/').count()
}

fn parent_paths(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(segment);
        out.push(current.clone());
    }
    // The path itself is a group only when it is an ancestor; callers pop it.
    out
}

impl SshStore {
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .map(|dir| dir.join("amux").join("ssh.toml"))
            .unwrap_or_else(|| PathBuf::from("ssh.toml"))
    }

    /// Read the store, falling back to an empty one on error.
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                log::warn!("Failed to parse SSH store at {path:?}: {e}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        write_atomic(path, &text)
    }

    // ─── Vault ───

    pub fn has_vault(&self) -> bool {
        self.vault.is_some()
    }

    pub fn has_secret(&self, path: &str) -> bool {
        self.hosts
            .iter()
            .find(|host| host.path == path)
            .and_then(|host| host.secret.as_ref())
            .is_some()
    }

    /// Unlock with the master password, or create the vault on first use.
    ///
    /// Returns the derived key; the caller keeps it for the session.
    pub fn unlock(&mut self, password: &str) -> Result<VaultKey, String> {
        match &self.vault {
            Some(meta) => {
                let salt = vault::unb64(&meta.salt)?;
                let key = vault::derive_key(password, &salt)?;
                let sealed = Sealed {
                    nonce: vault::unb64(&meta.check_nonce)?,
                    data: vault::unb64(&meta.check)?,
                };
                let plain = vault::open(&key, vault::CHECK_AAD, &sealed)?;
                if plain != vault::CHECK_PLAINTEXT {
                    return Err("密码错误".to_string());
                }
                Ok(key)
            }
            None => {
                let salt = vault::new_salt()?;
                let key = vault::derive_key(password, &salt)?;
                let sealed = vault::seal(&key, vault::CHECK_AAD, vault::CHECK_PLAINTEXT)?;
                self.vault = Some(VaultMeta {
                    salt: vault::b64(&salt),
                    check_nonce: vault::b64(&sealed.nonce),
                    check: vault::b64(&sealed.data),
                });
                Ok(key)
            }
        }
    }

    /// Seal `password` for the host at `path`.
    pub fn set_secret(&mut self, path: &str, password: &str, key: &VaultKey) -> Result<(), String> {
        let sealed = vault::seal(key, path.as_bytes(), password.as_bytes())?;
        let host = self
            .host_mut(path)
            .ok_or_else(|| format!("没有该主机: {path}"))?;
        host.secret = Some(StoredSecret {
            nonce: vault::b64(&sealed.nonce),
            data: vault::b64(&sealed.data),
        });
        Ok(())
    }

    pub fn clear_secret(&mut self, path: &str) {
        if let Some(host) = self.host_mut(path) {
            host.secret = None;
        }
    }

    /// Decrypt the stored password for a host.
    pub fn secret(&self, path: &str, key: &VaultKey) -> Result<Option<String>, String> {
        let Some(host) = self.hosts.iter().find(|host| host.path == path) else {
            return Ok(None);
        };
        let Some(stored) = &host.secret else {
            return Ok(None);
        };
        let sealed = Sealed {
            nonce: vault::unb64(&stored.nonce)?,
            data: vault::unb64(&stored.data)?,
        };
        let plain = vault::open(key, path.as_bytes(), &sealed)?;
        Ok(Some(String::from_utf8_lossy(&plain).into_owned()))
    }

    // ─── Tree ───

    pub fn host(&self, path: &str) -> Option<&SshHost> {
        self.hosts.iter().find(|host| host.path == path)
    }

    pub fn host_mut(&mut self, path: &str) -> Option<&mut SshHost> {
        self.hosts.iter_mut().find(|host| host.path == path)
    }

    fn ensure_group(&mut self, group: &str) {
        if !group.is_empty() && !self.groups.iter().any(|g| g == group) {
            self.groups.push(group.to_string());
        }
    }

    /// Ensure every ancestor directory of `path` exists as a group.
    fn ensure_parents(&mut self, path: &str) {
        let mut ancestors = parent_paths(path);
        ancestors.pop(); // the path itself is the host, not a group
        for group in ancestors {
            self.ensure_group(&group);
        }
    }

    /// Create or update every connection field of a host.
    ///
    /// Returns true when the host was new; an existing host keeps its sealed
    /// secret (the AAD is the path, which does not change here).
    pub fn save_host(
        &mut self,
        path: &str,
        host: &str,
        port: u16,
        user: &str,
        key_path: &str,
    ) -> bool {
        let path = normalize_path(path);
        if path.is_empty() {
            return false;
        }
        self.ensure_parents(&path);
        if let Some(existing) = self.hosts.iter_mut().find(|h| h.path == path) {
            existing.host = host.to_string();
            existing.port = port;
            existing.user = user.to_string();
            existing.key_path = key_path.to_string();
            return false;
        }
        self.hosts.push(SshHost {
            path,
            host: host.to_string(),
            port,
            user: user.to_string(),
            key_path: key_path.to_string(),
            secret: None,
        });
        self.hosts.sort_by(|a, b| a.path.cmp(&b.path));
        true
    }

    /// Remove a host or a whole group (with everything under it).
    pub fn remove_path(&mut self, path: &str) -> usize {
        let path = normalize_path(path);
        if path.is_empty() {
            return 0;
        }
        let is_group = self.groups.iter().any(|group| group == &path)
            || self
                .hosts
                .iter()
                .any(|host| host.path.starts_with(&format!("{path}/")));
        let removed = if is_group {
            let prefix = format!("{path}/");
            let before = self.hosts.len();
            self.hosts
                .retain(|host| host.path != path && !host.path.starts_with(&prefix));
            self.groups
                .retain(|group| group != &path && !group.starts_with(&prefix));
            before - self.hosts.len()
        } else {
            let before = self.hosts.len();
            self.hosts.retain(|host| host.path != path);
            before - self.hosts.len()
        };
        self.prune_empty_groups();
        removed
    }

    fn prune_empty_groups(&mut self) {
        loop {
            let used: BTreeSet<String> = self
                .hosts
                .iter()
                .flat_map(|host| {
                    let mut ancestors = parent_paths(&host.path);
                    ancestors.pop();
                    ancestors
                })
                .collect();
            let before = self.groups.len();
            self.groups.retain(|group| used.contains(group));
            if self.groups.len() == before {
                break;
            }
        }
    }

    /// The flattened tree, filtered by a case-insensitive substring query.
    ///
    /// Groups stay visible when they match themselves or contain a matching
    /// host, so a filter never hides the path it found the host under.
    pub fn entries(&self, query: &str) -> Vec<Entry> {
        let query = query.trim().to_ascii_lowercase();
        let visible_hosts: Vec<&SshHost> = self
            .hosts
            .iter()
            .filter(|host| query.is_empty() || host.path.to_ascii_lowercase().contains(&query))
            .collect();

        let mut groups: BTreeSet<String> = BTreeSet::new();
        for group in &self.groups {
            if query.is_empty() || group.to_ascii_lowercase().contains(&query) {
                groups.insert(group.clone());
            }
        }
        for host in &visible_hosts {
            let mut ancestors = parent_paths(&host.path);
            ancestors.pop();
            groups.extend(ancestors);
        }

        let mut rows: Vec<(String, bool)> = groups
            .into_iter()
            .map(|group| (group, true))
            .chain(visible_hosts.iter().map(|host| (host.path.clone(), false)))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows.into_iter()
            .map(|(path, is_group)| {
                if is_group {
                    Entry::Group(path)
                } else {
                    Entry::Host(path)
                }
            })
            .collect()
    }

    /// Host paths only, in tree order.
    pub fn visible_hosts(&self, query: &str) -> Vec<String> {
        self.entries(query)
            .into_iter()
            .filter(|entry| !entry.is_group())
            .map(|entry| entry.path().to_string())
            .collect()
    }

    /// How a host is shown in the list: `user@host:port`, plus its key name.
    pub fn summary(&self, path: &str) -> String {
        let Some(host) = self.host(path) else {
            return String::new();
        };
        let mut text = String::new();
        if !host.user.is_empty() {
            text.push_str(&host.user);
            text.push('@');
        }
        text.push_str(&host.host);
        if host.port != 0 {
            text.push(':');
            text.push_str(&host.port.to_string());
        }
        if host.has_key() {
            let key_name = host.key_name().unwrap_or("密钥".to_string());
            text.push_str("  🔑 ");
            text.push_str(&key_name);
        } else if host.secret.is_some() {
            text.push_str("  🔒");
        }
        text
    }

    /// The `argv` for connecting to the host at `path`.
    ///
    /// A configured private key is used exclusively (`IdentitiesOnly=yes`), so
    /// the explicit key wins over whatever the agent happens to hold.
    pub fn connect_command(&self, path: &str) -> Option<Vec<String>> {
        let host = self.host(path)?;
        if host.host.trim().is_empty() {
            return None;
        }
        let mut argv = vec!["ssh".to_string()];
        if host.port != 0 {
            argv.push("-p".to_string());
            argv.push(host.port.to_string());
        }
        if !host.user.trim().is_empty() {
            argv.push("-l".to_string());
            argv.push(host.user.trim().to_string());
        }
        if host.has_key() {
            argv.push("-i".to_string());
            argv.push(expand_home(host.key_path.trim()));
            argv.push("-o".to_string());
            argv.push("IdentitiesOnly=yes".to_string());
        }
        argv.push(host.host.trim().to_string());
        Some(argv)
    }

    /// Merge hosts parsed from an OpenSSH config; returns how many were added.
    ///
    /// Existing paths win, so re-importing never overwrites hand-edited hosts.
    pub fn import_openssh(&mut self, text: &str, prefix: &str) -> usize {
        let prefix = normalize_path(prefix);
        let mut added = 0;
        for imported in parse_openssh_config(text) {
            let path = if prefix.is_empty() {
                imported.alias.clone()
            } else {
                format!("{prefix}/{}", imported.alias)
            };
            if self.host(&path).is_some() {
                continue;
            }
            self.save_host(
                &path,
                &imported.host,
                imported.port,
                &imported.user,
                &imported.key_path,
            );
            added += 1;
        }
        added
    }
}

/// Parse `user@host[:port]` (the ad-hoc form of `/ssh user@host`).
///
/// Returns `(user, host, port)`; user and port are empty/0 when absent.
pub fn parse_target(target: &str) -> (String, String, u16) {
    let target = target.trim();
    let (user, rest) = match target.rsplit_once('@') {
        Some((user, rest)) => (user.trim().to_string(), rest.trim()),
        None => (String::new(), target),
    };
    // Bracketed IPv6: `[::1]` or `[::1]:2222`.
    if let Some(after) = rest.strip_prefix('[') {
        if let Some((host, tail)) = after.split_once(']') {
            let port = tail
                .strip_prefix(':')
                .and_then(|port| port.parse::<u16>().ok())
                .unwrap_or(0);
            return (user, host.to_string(), port);
        }
    }
    // A bare IPv6 address has many colons and no port; only a single colon
    // followed by digits is a port.
    let (host, port) = if rest.matches(':').count() == 1 {
        match rest.rsplit_once(':') {
            Some((host, port))
                if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) =>
            {
                (host.to_string(), port.parse::<u16>().unwrap_or(0))
            }
            _ => (rest.to_string(), 0),
        }
    } else {
        (rest.to_string(), 0)
    };
    (user, host, port)
}

/// `~/x` or `~\x` → the user's home directory.
pub fn expand_home(path: &str) -> String {
    let rest = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\"));
    if let Some(rest) = rest {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        if let Some(home) = home {
            return home.join(rest).display().to_string();
        }
    }
    path.to_string()
}

/// Parse the parts of an OpenSSH `config` amux can use.
///
/// `Host` blocks with wildcards are skipped (they are patterns, not concrete
/// targets); global `User` / `Port` / `IdentityFile` values apply to later
/// blocks, matching ssh's own precedence.
pub fn parse_openssh_config(text: &str) -> Vec<ImportedHost> {
    #[derive(Default, Clone)]
    struct Block {
        aliases: Vec<String>,
        host: Option<String>,
        user: Option<String>,
        port: Option<u16>,
        key_path: Option<String>,
    }

    let mut global = Block::default();
    let mut current: Option<Block> = None;
    let mut out = Vec::new();

    let flush = |block: Option<Block>, out: &mut Vec<ImportedHost>| {
        let Some(block) = block else { return };
        for alias in block.aliases {
            if alias.contains('*') || alias.contains('?') {
                continue;
            }
            out.push(ImportedHost {
                alias,
                host: block.host.clone().unwrap_or_default(),
                port: block.port.unwrap_or(0),
                user: block.user.clone().unwrap_or_default(),
                key_path: block.key_path.clone().unwrap_or_default(),
            });
        }
    };

    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let rest: Vec<&str> = parts.collect();
        // `IdentityFile "~/.ssh/my key"` keeps its quotes in the file but not
        // in the path we hand to `ssh -i`.
        let value = rest
            .join(" ")
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                flush(current.take(), &mut out);
                if !rest.is_empty() {
                    current = Some(Block {
                        aliases: rest.iter().map(|s| s.to_string()).collect(),
                        host: global.host.clone(),
                        user: global.user.clone(),
                        port: global.port,
                        key_path: global.key_path.clone(),
                    });
                }
            }
            "hostname" => {
                if let Some(block) = current.as_mut() {
                    block.host = Some(value);
                }
            }
            "user" => {
                if let Some(block) = current.as_mut() {
                    block.user = Some(value);
                } else {
                    global.user = Some(value);
                }
            }
            "port" => {
                let port = value.trim().parse::<u16>().ok();
                if let Some(block) = current.as_mut() {
                    block.port = port.or(block.port);
                } else {
                    global.port = port;
                }
            }
            "identityfile" => {
                if let Some(block) = current.as_mut() {
                    block.key_path = Some(value);
                } else {
                    global.key_path = Some(value);
                }
            }
            _ => {}
        }
    }
    flush(current.take(), &mut out);

    // An alias without HostName still connects somewhere useful.
    for host in &mut out {
        if host.host.is_empty() {
            host.host = host.alias.clone();
        }
    }
    out.sort_by(|a, b| a.alias.cmp(&b.alias));
    out
}

fn write_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
    }
    if path.exists() {
        let backup = path.with_extension("toml.bak");
        let _ = std::fs::copy(path, backup);
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SshStore {
        let mut store = SshStore::default();
        store.save_host("work/prod/db1", "10.0.0.5", 2222, "deploy", "");
        store.save_host("work/staging/web", "staging.example.com", 0, "ops", "");
        store.save_host("home/nas", "nas.local", 0, "", "");
        store
    }

    #[test]
    fn paths_are_normalized() {
        assert_eq!(normalize_path("//work//prod/"), "work/prod");
        assert_eq!(normalize_path(""), "");
        assert_eq!(leaf("work/prod/db1"), "db1");
        assert_eq!(depth("a/b/c"), 2);
    }

    #[test]
    fn adding_a_host_creates_its_parent_groups() {
        let store = sample();
        assert!(store.groups.contains(&"work".to_string()));
        assert!(store.groups.contains(&"work/prod".to_string()));
        assert!(store.hosts.iter().any(|h| h.path == "work/prod/db1"));
    }

    #[test]
    fn save_host_updates_an_existing_host() {
        let mut store = sample();
        assert!(!store.save_host("work/prod/db1", "10.0.0.9", 22, "root", ""));
        let host = store.host("work/prod/db1").unwrap();
        assert_eq!(host.host, "10.0.0.9");
        assert_eq!(host.port, 22);
        assert_eq!(host.user, "root");
    }

    #[test]
    fn removing_a_group_removes_its_hosts_and_prunes_parents() {
        let mut store = sample();
        assert_eq!(store.remove_path("work/prod"), 1);
        assert!(store.host("work/prod/db1").is_none());
        // `work` still has the staging host, so it stays.
        assert!(store.groups.contains(&"work".to_string()));
        assert!(!store.groups.contains(&"work/prod".to_string()));

        assert_eq!(store.remove_path("work/staging/web"), 1);
        assert_eq!(store.remove_path("work/staging"), 0);
        // Nothing under `work` remains, so the group is pruned.
        assert!(!store.groups.contains(&"work".to_string()));
    }

    #[test]
    fn entries_are_grouped_in_tree_order_and_filtered() {
        let store = sample();
        let rows: Vec<String> = store
            .entries("")
            .into_iter()
            .map(|entry| {
                if entry.is_group() {
                    format!("{}/", entry.path())
                } else {
                    entry.path().to_string()
                }
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                "home/",
                "home/nas",
                "work/",
                "work/prod/",
                "work/prod/db1",
                "work/staging/",
                "work/staging/web",
            ]
        );

        let filtered = store.visible_hosts("staging");
        assert_eq!(filtered, vec!["work/staging/web".to_string()]);
    }

    #[test]
    fn connect_command_builds_ssh_arguments() {
        let store = sample();
        assert_eq!(
            store.connect_command("work/prod/db1").unwrap(),
            vec!["ssh", "-p", "2222", "-l", "deploy", "10.0.0.5"]
        );
        assert_eq!(
            store.connect_command("work/staging/web").unwrap(),
            vec!["ssh", "-l", "ops", "staging.example.com"]
        );
        assert_eq!(
            store.connect_command("home/nas").unwrap(),
            vec!["ssh", "nas.local"]
        );
        assert!(store.connect_command("nope").is_none());
    }

    #[test]
    fn connecting_with_a_key_uses_it_exclusively() {
        let dir = std::env::temp_dir().join(format!("amux-ssh-key-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let key = dir.join("id_test");
        std::fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();

        let mut store = SshStore::default();
        store.save_host(
            "work/db1",
            "10.0.0.5",
            2222,
            "deploy",
            &key.display().to_string(),
        );
        assert_eq!(
            store.connect_command("work/db1").unwrap(),
            vec![
                "ssh",
                "-p",
                "2222",
                "-l",
                "deploy",
                "-i",
                &key.display().to_string(),
                "-o",
                "IdentitiesOnly=yes",
                "10.0.0.5",
            ]
        );
        assert!(store.summary("work/db1").contains("id_test"));

        // The key survives a TOML round trip.
        let file = dir.join("ssh.toml");
        store.save_to(&file).unwrap();
        let loaded = SshStore::load_from(&file);
        assert_eq!(
            loaded.host("work/db1").unwrap().key_path,
            key.display().to_string()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_host_updates_port_and_key_without_dropping_the_secret() {
        let dir = std::env::temp_dir().join(format!("amux-ssh-save-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let key = dir.join("id_ed25519");
        std::fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();

        let mut store = SshStore::default();
        assert!(store.save_host("db1", "old", 0, "", ""));
        let vault = store.unlock("master").unwrap();
        store.set_secret("db1", "hunter2", &vault).unwrap();

        assert!(!store.save_host("db1", "new", 2200, "root", &key.display().to_string()));
        let host = store.host("db1").unwrap();
        assert_eq!(host.host, "new");
        assert_eq!(host.port, 2200);
        assert_eq!(host.user, "root");
        assert_eq!(host.key_path, key.display().to_string());
        assert_eq!(store.secret("db1", &vault).unwrap().as_deref(), Some("hunter2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn port_field_accepts_empty_and_rejects_out_of_range_values() {
        assert_eq!(parse_port_field(""), Ok(0));
        assert_eq!(parse_port_field("   "), Ok(0));
        assert_eq!(parse_port_field("22"), Ok(22));
        assert_eq!(parse_port_field("65535"), Ok(65535));
        assert!(parse_port_field("0").is_ok_and(|port| port == 0));
        assert!(parse_port_field("65536").is_err());
        assert!(parse_port_field("22a").is_err());
        assert!(parse_port_field("-1").is_err());
    }

    #[test]
    fn host_form_validates_and_keeps_a_public_key_shortcut() {
        let dir = std::env::temp_dir().join(format!("amux-ssh-form-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let key = dir.join("id_ed25519");
        std::fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();
        let public = format!("{}.pub", key.display());
        std::fs::write(&public, "ssh-ed25519 AAAA").unwrap();

        let mut form = HostForm::new_host();
        form.path = " //work//prod/db1/ ".to_string();
        form.host = " 10.0.0.5 ".to_string();
        form.port = "2222".to_string();
        form.user = " deploy ".to_string();
        form.key_path = public.clone();
        let values = form.values().unwrap();
        assert_eq!(values.path, "work/prod/db1");
        assert_eq!(values.host, "10.0.0.5");
        assert_eq!(values.port, 2222);
        assert_eq!(values.user, "deploy");
        assert_eq!(values.key_path, key.display().to_string()); // .pub dropped

        form.path = "   ".to_string();
        assert!(form.values().unwrap_err().contains("名称"));
        form.path = "db1".to_string();
        form.port = "70000".to_string();
        assert!(form.values().unwrap_err().contains("端口"));
        form.port = "22".to_string();
        form.key_path = "~/.ssh/definitely-not-here".to_string();
        assert!(form.values().unwrap_err().contains("私钥不存在"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_a_host_locks_the_name_field() {
        let dir = std::env::temp_dir().join(format!("amux-ssh-edit-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let key = dir.join("id_rsa");
        std::fs::write(&key, "-----BEGIN RSA PRIVATE KEY-----\n").unwrap();

        let mut store = SshStore::default();
        store.save_host("work/db1", "10.0.0.5", 2222, "deploy", &key.display().to_string());
        let mut form = HostForm::from_host(store.host("work/db1").unwrap());
        assert!(form.is_editing());
        assert_eq!(form.focused(), HostField::Host);
        // Tab from the host field never lands on the fixed name.
        form.focus_next(1);
        form.focus_next(-1);
        form.focus_next(-1);
        assert_eq!(form.focused(), HostField::Key);
        form.focus_next(1);
        assert_eq!(form.focused(), HostField::Host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_form_selects_and_undoes_edits() {
        let mut form = HostForm::new_host();
        form.path = "work/db1".to_string();
        form.focus_field(HostField::Host.index());
        assert!(form.insert("10.0.0.5"));
        assert_eq!(form.host, "10.0.0.5");

        // Ctrl+A then typing replaces the selection as one undo step.
        form.select_all();
        assert_eq!(form.selected_text().as_deref(), Some("10.0.0.5"));
        assert!(form.insert("db.local"));
        assert_eq!(form.host, "db.local");

        assert!(form.undo());
        assert_eq!(form.host, "10.0.0.5");
        assert!(form.undo());
        assert_eq!(form.host, "");
        assert!(!form.undo());
        assert!(form.redo());
        assert_eq!(form.host, "10.0.0.5");
        assert!(form.redo());
        assert_eq!(form.host, "db.local");
    }

    #[test]
    fn host_form_extends_selection_and_deletes_words() {
        let mut form = HostForm::new_host();
        form.path = "work/db1".to_string();
        form.focus_field(HostField::Password.index());
        form.insert("deploy user");

        // Shift+Home selects the whole value; Backspace removes it, undo restores it.
        form.home_extend();
        assert_eq!(form.selected_text().as_deref(), Some("deploy user"));
        form.backspace();
        assert_eq!(form.password, "");
        assert!(form.undo());
        assert_eq!(form.password, "deploy user");

        // Ctrl+Backspace removes the word before the caret.
        form.end();
        form.delete_word(false);
        assert_eq!(form.password, "deploy ");
        // Ctrl+Delete removes the next word, then the leftover space.
        form.home();
        form.delete_word(true);
        assert_eq!(form.password, " ");
        form.delete_word(true);
        assert_eq!(form.password, "");
    }

    #[test]
    fn store_round_trips_through_toml() {
        let dir = std::env::temp_dir().join(format!("amux-ssh-{}", std::process::id()));
        let path = dir.join("ssh.toml");
        let _ = std::fs::remove_dir_all(&dir);
        let store = sample();
        store.save_to(&path).unwrap();
        let loaded = SshStore::load_from(&path);
        assert_eq!(loaded.hosts.len(), 3);
        assert_eq!(loaded.host("work/prod/db1").unwrap().port, 2222);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets_need_the_right_password() {
        let mut store = SshStore::default();
        store.save_host("db1", "10.0.0.5", 0, "root", "");
        let key = store.unlock("master").unwrap();
        store.set_secret("db1", "hunter2", &key).unwrap();
        assert_eq!(
            store.secret("db1", &key).unwrap().as_deref(),
            Some("hunter2")
        );

        // The same store with a wrong password cannot open the secret.
        let mut store2 = store.clone();
        let wrong = store2.unlock("wrong").unwrap_err();
        assert!(wrong.contains("密码错误") || wrong.contains("解密失败"));
    }

    #[test]
    fn vault_check_rejects_a_wrong_password() {
        let mut store = SshStore::default();
        store.unlock("right").unwrap();
        // Reloading from the same struct with a wrong password fails.
        let mut copy = store.clone();
        assert!(copy.unlock("wrong").is_err());
        assert!(copy.unlock("right").is_ok());
    }

    #[test]
    fn openssh_config_is_parsed() {
        let text = r#"
User globaluser
Port 2200

Host db
    HostName db.example.com
    User dba

Host web web2
    HostName 10.0.0.7
    Port 2222
    IdentityFile ~/.ssh/id_ed25519

Host *
    User ignored
"#;
        let hosts = parse_openssh_config(text);
        let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, vec!["db", "web", "web2"]);

        let db = hosts.iter().find(|h| h.alias == "db").unwrap();
        assert_eq!(db.host, "db.example.com");
        assert_eq!(db.user, "dba");
        assert_eq!(db.port, 2200); // global port

        let web = hosts.iter().find(|h| h.alias == "web").unwrap();
        assert_eq!(web.port, 2222);
        assert_eq!(web.key_path, "~/.ssh/id_ed25519");
    }

    #[test]
    fn openssh_values_lose_their_quotes() {
        let hosts = parse_openssh_config(
            "Host q\n  HostName q.example.com\n  IdentityFile \"~/.ssh/my key\"\n",
        );
        assert_eq!(hosts[0].key_path, "~/.ssh/my key");
    }

    #[test]
    fn importing_skips_existing_paths() {
        let mut store = sample();
        store.save_host("db", "old", 0, "", "");
        let text = "Host db\n  HostName new\nHost fresh\n  HostName 1.2.3.4\n";
        assert_eq!(store.import_openssh(text, ""), 1);
        assert_eq!(store.host("db").unwrap().host, "old");
        assert!(store.host("fresh").is_some());
    }

    #[test]
    fn targets_parse_user_host_and_port() {
        assert_eq!(
            parse_target("deploy@10.0.0.5:2222"),
            ("deploy".to_string(), "10.0.0.5".to_string(), 2222)
        );
        assert_eq!(
            parse_target("host.example.com"),
            (String::new(), "host.example.com".to_string(), 0)
        );
        assert_eq!(
            parse_target("root@host"),
            ("root".to_string(), "host".to_string(), 0)
        );
        // An IPv6 literal keeps its colons; only a numeric tail is a port.
        assert_eq!(parse_target("fe80::1"), (String::new(), "fe80::1".to_string(), 0));
        assert_eq!(
            parse_target("[::1]:2222"),
            (String::new(), "::1".to_string(), 2222)
        );
        assert_eq!(
            parse_target("root@[fe80::1]"),
            ("root".to_string(), "fe80::1".to_string(), 0)
        );
    }
}
