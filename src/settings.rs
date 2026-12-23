use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// User-editable settings, stored as JSON next to the database.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// Search page of the trade-data website.
    pub alert_volume: u8,
    pub base_url: String,
    /// A record with a reported amount below this (USD) is tagged as a sample.
    pub amount_threshold: f64,
    /// A record with a reported weight below this (kg) is tagged as a sample.
    pub weight_threshold: f64,
    /// Text clues (matched at the start of a word, case-insensitive).
    pub keywords: Vec<String>,
    /// Random pause between pages, in seconds.
    pub min_delay_s: f64,
    pub max_delay_s: f64,
    /// Optional path to an existing Chrome/Chromium. Empty = the app downloads its own.
    pub chromium_path: String,
    /// 0 = all pages.
    pub max_pages: u32,
    /// Show sample / low-value records in charts and totals.
    pub include_samples: bool,
    /// Run Chromium without a window (only for automated tests).
    pub headless: bool,
    /// Interface zoom (1.0 = normal).
    pub zoom: f32,
    /// Records whose product/exporter/importer text contains one of these are hidden as irrelevant.
    pub exclude_words: Vec<String>,
    pub ai: crate::commands::Browser,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            alert_volume: 65,
            base_url: "https://www.bloominglobal.com/search-transaction-data".into(),
            amount_threshold: 50.0,
            weight_threshold: 5.0,
            keywords: vec!["SAMPLE".into(), "DHL".into(), "COURIER".into(), "FEDEX".into()],
            min_delay_s: 2.0,
            max_delay_s: 5.0,
            chromium_path: String::new(),
            max_pages: 0,
            include_samples: false,
            headless: false,
            zoom: 1.1,
            exclude_words: vec![],
            ai: crate::commands::Browser::default(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    // TDA_DATA_DIR lets tests and portable installs choose another folder
    let dir = std::env::var_os("TDA_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            directories::ProjectDirs::from("com", "TradeData", "TradeDataApp").map(|d| d.data_dir().to_path_buf())
        })
        .unwrap_or_else(|| PathBuf::from("trade_data_app_data"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn db_path() -> PathBuf {
    data_dir().join("trade_data.sqlite")
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read_to_string(settings_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(settings_path(), s);
        }
    }
}
