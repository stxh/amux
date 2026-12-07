//! Shell selection: which interactive shell a spawned pane runs.

/// An interactive shell a pane can be started with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// Windows `cmd.exe` — the default terminal on Windows.
    Cmd,
    /// Windows PowerShell 5.1 (`powershell.exe`).
    PowerShell,
    /// PowerShell Core (`pwsh`).
    PowerShellCore,
    /// Git Bash (the `bash.exe` of a Git for Windows install).
    GitBash,
    /// bash.
    Bash,
    /// zsh.
    Zsh,
    /// fish.
    Fish,
}

impl Default for Shell {
    fn default() -> Self {
        if cfg!(target_os = "windows") {
            Shell::Cmd
        } else {
            Shell::Bash
        }
    }
}

impl Shell {
    /// Stable id stored in `config.toml` and shown in the picker.
    pub fn id(&self) -> &'static str {
        match self {
            Shell::Cmd => "cmd",
            Shell::PowerShell => "powershell",
            Shell::PowerShellCore => "pwsh",
            Shell::GitBash => "git-bash",
            Shell::Bash => "bash",
            Shell::Zsh => "zsh",
            Shell::Fish => "fish",
        }
    }

    /// Human-readable label for the picker.
    pub fn label(&self) -> &'static str {
        match self {
            Shell::Cmd => "cmd",
            Shell::PowerShell => "PowerShell",
            Shell::PowerShellCore => "PowerShell Core",
            Shell::GitBash => "Git Bash",
            Shell::Bash => "bash",
            Shell::Zsh => "zsh",
            Shell::Fish => "fish",
        }
    }

    /// The shells offered by the settings picker on this platform.
    pub fn choices() -> &'static [Shell] {
        if cfg!(target_os = "windows") {
            &[
                Shell::Cmd,
                Shell::PowerShell,
                Shell::PowerShellCore,
                Shell::GitBash,
            ]
        } else {
            &[Shell::Bash, Shell::Zsh, Shell::Fish]
        }
    }

    /// The default shell for a fresh pane on this platform.
    pub fn default() -> Shell {
        if cfg!(target_os = "windows") {
            Shell::Cmd
        } else {
            Shell::Bash
        }
    }

    /// Whether the shell belongs to the Windows family (cmd / PowerShell /
    /// pwsh / Git Bash). Only the platform test needs this predicate.
    #[cfg(test)]
    pub fn is_windows_shell(&self) -> bool {
        matches!(
            self,
            Shell::Cmd | Shell::PowerShell | Shell::PowerShellCore | Shell::GitBash
        )
    }

    /// The executable a pane is spawned as for this shell, when the platform
    /// has one.
    pub fn program(&self) -> Option<String> {
        if cfg!(target_os = "windows") {
            Some(match self {
                Shell::Cmd => std::env::var_os("ComSpec")
                    .filter(|v| !v.is_empty())
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "C:\\Windows\\System32\\cmd.exe".to_string()),
                Shell::PowerShell => {
                    "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe".to_string()
                }
                Shell::PowerShellCore => {
                    let path = "C:\\Program Files\\PowerShell\\7\\pwsh.exe";
                    std::path::Path::new(path)
                        .is_file()
                        .then(|| path.to_string())
                        .unwrap_or_else(|| "pwsh".to_string())
                }
                Shell::GitBash => {
                    let path = "C:\\Program Files\\Git\\bin\\bash.exe";
                    std::path::Path::new(path)
                        .is_file()
                        .then(|| path.to_string())
                        .unwrap_or_else(|| "bash".to_string())
                }
                _ => return None,
            })
        } else {
            match self {
                Shell::Bash => Some("/bin/bash".to_string()),
                Shell::Zsh => Some("/bin/zsh".to_string()),
                Shell::Fish => Some("/usr/bin/fish".to_string()),
                _ => None,
            }
        }
    }

    /// Resolve a stored shell id, defaulting when it is unknown.
    pub fn normalized(id: &str) -> Shell {
        let id = id.trim();
        Shell::choices()
            .iter()
            .copied()
            .find(|shell| shell.id().eq_ignore_ascii_case(id))
            .unwrap_or_else(Shell::default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable() {
        assert_eq!(Shell::Cmd.id(), "cmd");
        assert_eq!(Shell::PowerShell.id(), "powershell");
        assert_eq!(Shell::PowerShellCore.id(), "pwsh");
        assert_eq!(Shell::GitBash.id(), "git-bash");
        assert_eq!(Shell::Bash.id(), "bash");
        assert_eq!(Shell::Zsh.id(), "zsh");
        assert_eq!(Shell::Fish.id(), "fish");
    }

    #[test]
    fn normalized_accepts_known_ids_case_insensitively() {
        // Only the ids this platform's picker offers are resolvable.
        for shell in Shell::choices() {
            assert_eq!(Shell::normalized(&shell.id().to_uppercase()), *shell);
        }
    }

    #[test]
    fn normalized_falls_back_to_the_platform_default() {
        assert_eq!(Shell::normalized("nope"), Shell::default());
        assert_eq!(Shell::normalized(""), Shell::default());
    }

    #[test]
    fn windows_pickers_offer_the_windows_shells() {
        if cfg!(target_os = "windows") {
            assert_eq!(Shell::choices().len(), 4);
            assert_eq!(Shell::choices()[0], Shell::Cmd);
            assert_eq!(Shell::choices()[1], Shell::PowerShell);
            assert_eq!(Shell::choices()[2], Shell::PowerShellCore);
            assert_eq!(Shell::choices()[3], Shell::GitBash);
        } else {
            // Unix-like pickers never offer the Windows shells.
            assert_eq!(Shell::choices().len(), 3);
            assert!(Shell::choices().iter().all(|s| !s.is_windows_shell()));
        }
    }
}
