use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_font_size")]
    pub font_size: f64,
    /// Terminal font family, as the font picker names it.
    #[serde(default = "default_font")]
    pub font: String,
    /// Colour scheme, one of [`crate::theme::THEMES`]' names.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// The shell a fresh pane spawns with, one of [`crate::shell::Shell`]' ids.
    #[serde(default = "default_shell")]
    pub shell: String,
    /// wgpu backend preference: `auto` probes the display driver, any other
    /// value (`dx12`, `gl`, `vulkan`) is handed to `WGPU_BACKEND` before Xilem
    /// starts. Takes effect on the next launch. `gpu_backend` is accepted as an
    /// alias so hand-written configs that use the older spelling keep working.
    #[serde(default = "default_wgpu_backend", alias = "gpu_backend")]
    pub wgpu_backend: String,
    #[serde(default)]
    pub window: WindowConfig,
    /// Later `amux` invocations forward their path to the running instance
    /// (opened as a new tab) and exit, instead of opening a second window.
    #[serde(default)]
    pub single_instance: bool,
    /// Keys this version does not know about (from a newer build, or written by
    /// hand). Keeping them means saving the file never silently deletes them.
    #[serde(default, flatten)]
    pub extra: toml::Table,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowConfig {
    #[serde(default = "default_window_width")]
    pub width: f64,
    #[serde(default = "default_window_height")]
    pub height: f64,
    #[serde(default)]
    pub position: Option<WindowPosition>,
    #[serde(default)]
    pub maximized: bool,
    /// Unknown keys inside `[window]`, preserved like [`Config::extra`].
    #[serde(default, flatten)]
    pub extra: toml::Table,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowPosition {
    pub x: f64,
    pub y: f64,
}

fn default_font_size() -> f64 {
    18.0
}
fn default_font() -> String {
    crate::fonts::DEFAULT_FONT.to_string()
}
fn default_theme() -> String {
    crate::theme::DEFAULT_NAME.to_string()
}
fn default_shell() -> String {
    crate::shell::Shell::default().id().to_string()
}
fn default_wgpu_backend() -> String {
    "auto".to_string()
}
fn default_window_width() -> f64 {
    1200.0
}
fn default_window_height() -> f64 {
    800.0
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: default_window_width(),
            height: default_window_height(),
            position: None,
            maximized: false,
            extra: toml::Table::new(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_size: default_font_size(),
            font: default_font(),
            theme: default_theme(),
            shell: default_shell(),
            wgpu_backend: default_wgpu_backend(),
            window: WindowConfig::default(),
            single_instance: false,
            extra: toml::Table::new(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let path = get_config_path();
        if path.exists() {
            load_from(&path)
        } else {
            let cfg = Config::default();
            if let Err(e) = save_to(&path, &cfg) {
                log::warn!("Failed to create config at {:?}: {e}", path);
            }
            cfg
        }
    }

    pub fn path() -> PathBuf {
        get_config_path()
    }

    /// Write the whole config atomically, leaving the previous file as
    /// `config.toml.bak`.
    pub fn save(&self) -> io::Result<()> {
        save_to(&get_config_path(), self)
    }
}

/// Read `path`, falling back to the defaults on a parse error. A corrupt file
/// is left untouched (and the `config.toml.bak` left by the last save can be
/// copied back over it).
fn load_from(path: &Path) -> Config {
    match std::fs::read_to_string(path) {
        Ok(content) => toml::from_str(&content).unwrap_or_else(|e| {
            log::warn!("Failed to parse config at {:?}: {e}", path);
            Config::default()
        }),
        Err(e) => {
            log::warn!("Failed to read config at {:?}: {e}", path);
            Config::default()
        }
    }
}

fn save_to(path: &Path, cfg: &Config) -> io::Result<()> {
    let content =
        toml::to_string_pretty(cfg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_atomic(path, &content)
}

/// Write through a temporary file and rename it over the target, so a crash
/// mid-write cannot leave a truncated config. The previous file is kept as a
/// backup. Windows refuses the rename while another process (often an
/// antivirus scanner) holds the target, so retry briefly before giving up.
fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let tmp = sibling(path, &format!(".{}.tmp", std::process::id()));
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
    }

    if path.exists() {
        let _ = std::fs::copy(path, sibling(path, ".bak"));
    }

    let mut last = None;
    for attempt in 0..3 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    let _ = std::fs::remove_file(&tmp);
    Err(last.expect("loop always records an error"))
}

/// `config.toml` + `suffix`, e.g. `config.toml.bak`.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.toml".to_string());
    path.with_file_name(format!("{name}{suffix}"))
}

/// Reveal the directory holding the config file in the OS file manager.
pub fn open_config_dir() {
    let dir = get_config_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(&dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(&dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
}

fn get_config_path() -> PathBuf {
    if let Some(config_dir) = dirs::config_dir() {
        config_dir.join("amux").join("config.toml")
    } else {
        PathBuf::from("amux.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("amux-config-{}-{name}", std::process::id()))
            .join("config.toml")
    }

    #[test]
    fn gpu_backend_accepts_both_spellings() {
        let cfg: Config = toml::from_str("wgpu_backend = \"gl\"").unwrap();
        assert_eq!(cfg.wgpu_backend, "gl");

        // Hand-written configs may use the older name; saving rewrites the
        // canonical `wgpu_backend`.
        let cfg: Config = toml::from_str("gpu_backend = \"dx12\"").unwrap();
        assert_eq!(cfg.wgpu_backend, "dx12");
        let saved = toml::to_string_pretty(&cfg).unwrap();
        assert!(saved.lines().any(|line| line.starts_with("wgpu_backend =")));
        assert!(!saved.lines().any(|line| line.starts_with("gpu_backend =")));
    }

    #[test]
    fn unknown_keys_survive_a_round_trip() {
        let source = "\
font_size = 20.0
future_option = true

[window]
width = 1000.0
future_window_option = \"keep me\"
";
        let cfg: Config = toml::from_str(source).unwrap();
        let saved = toml::to_string_pretty(&cfg).unwrap();
        assert!(saved.contains("future_option = true"), "{saved}");
        assert!(
            saved.contains("future_window_option = \"keep me\""),
            "{saved}"
        );
    }

    #[test]
    fn save_replaces_atomically_and_keeps_the_previous_file() {
        let path = test_path("atomic");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut cfg = Config::default();

        cfg.font_size = 20.0;
        save_to(&path, &cfg).unwrap();
        cfg.font_size = 21.0;
        save_to(&path, &cfg).unwrap();

        let loaded: Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(loaded.font_size, 21.0);

        let backup = std::fs::read_to_string(sibling(&path, ".bak")).unwrap();
        assert!(backup.contains("20.0"), "{backup}");
        assert!(!sibling(&path, &format!(".{}.tmp", std::process::id())).exists());
        assert!(!sibling(&path, ".tmp").exists());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_files_fall_back_to_defaults() {
        let path = test_path("corrupt");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "font_size = [not a number").unwrap();

        let cfg = load_from(&path);
        assert_eq!(cfg.font_size, default_font_size());
        // The bad file is kept so the user (or the .bak copy) can recover it.
        assert!(path.exists());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
