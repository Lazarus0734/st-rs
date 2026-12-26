use serde::Deserialize;
use std::{env, fs, path::PathBuf};

/// Настройки из ~/.config/st-rs/config.toml.
/// Если поле (или весь файл) не задано, берётся значение из Default.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub shell: Option<String>,
    pub term: String,
    pub font: String,
    pub font_size: f32,
    pub foreground: u32,
    pub background: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            shell: None,
            term: "xterm-256color".to_string(),
            font: "Liberation Mono".to_string(),
            font_size: 14.0,
            foreground: 0xe5e5e5,
            background: 0x000000,
        }
    }
}

impl Config {
    pub fn load() -> Result<Config, String> {
        let dir = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        let Some(path) = dir.map(|d| d.join("st-rs/config.toml")) else {
            return Ok(Config::default());
        };
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}
