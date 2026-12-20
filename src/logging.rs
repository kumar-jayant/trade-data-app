//! Plain-text log file in the data folder (app.log, rotated at about 2 MB).
use std::io::Write;

const MAX: u64 = 2 * 1024 * 1024;

pub fn log_path() -> std::path::PathBuf { crate::settings::data_dir().join("app.log") }

pub fn write(level: &str, msg: &str) {
    let p = log_path();
    if std::fs::metadata(&p).map(|m| m.len() > MAX).unwrap_or(false) {
        let _ = std::fs::rename(&p, p.with_file_name("app.log.1"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {:5} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), level, msg.replace('\n', " | "));
    }
}
pub fn info(msg: &str) { write("INFO", msg) }
pub fn error(msg: &str) { write("ERROR", msg) }

/// Logs startup and any panic (with location) so a report can show what went wrong.
pub fn init() {
    write("INFO", &format!("app started, version {}, {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH));
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        write("PANIC", &i.to_string());
        prev(i);
    }));
}
