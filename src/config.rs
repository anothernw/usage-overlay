use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Letak pojok jangkar panel dalam piksel layar; `None` berarti pojok kanan
    /// bawah area kerja. Pojok jangkar tidak bergeser saat ukuran panel berubah.
    pub position: Option<(i32, i32)>,
    pub anchor_right: bool,
    pub anchor_bottom: bool,
    /// Ringkas: satu baris per agent, hanya limit 5 jam.
    pub compact: bool,
    pub opacity_percent: u8,
    pub click_through: bool,
    pub interval_minutes: u64,
    pub hidden: Vec<String>,
    /// Isi hanya bila executable tidak terdeteksi otomatis.
    pub claude_path: Option<PathBuf>,
    pub codex_path: Option<PathBuf>,
    pub gemini_path: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            position: None,
            anchor_right: false,
            anchor_bottom: false,
            compact: false,
            opacity_percent: 90,
            click_through: false,
            interval_minutes: 5,
            hidden: Vec::new(),
            claude_path: None,
            codex_path: None,
            gemini_path: None,
        }
    }
}

pub fn dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("UsageOverlay")
}

impl Config {
    pub fn load() -> Self {
        let _ = std::fs::create_dir_all(dir());
        let path = dir().join("config.json");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|_| {
            // Jangan sampai salah ketik pengguna hilang tertimpa saat menyimpan.
            let _ = std::fs::copy(&path, dir().join("config.rusak.json"));
            Self::default()
        })
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(dir().join("config.json"), text);
        }
    }
}
