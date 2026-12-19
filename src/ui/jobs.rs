//! Heavy queries run on a worker thread with their own database connection,
//! so the window stays responsive even with millions of records.

use crate::db::Db;
use crate::settings::db_path;
use eframe::egui;
use std::sync::mpsc::{channel, Receiver};

pub struct Job<T> {
    rx: Receiver<Result<T, String>>,
}

pub fn spawn<T: Send + 'static>(
    ctx: &egui::Context,
    f: impl FnOnce(&Db) -> anyhow::Result<T> + Send + 'static,
) -> Job<T> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let r = Db::open(&db_path()).and_then(|db| f(&db)).map_err(|e| format!("{e:#}"));
        let _ = tx.send(r);
        ctx.request_repaint();
    });
    Job { rx }
}

/// Moves a finished job's result into `slot` (or its error into `err`). Returns true while still running.
pub fn poll<T>(job: &mut Option<Job<T>>, slot: &mut Option<T>, err: &mut Option<String>) -> bool {
    if let Some(j) = job {
        match j.rx.try_recv() {
            Ok(Ok(v)) => {
                *slot = Some(v);
                *err = None;
                *job = None;
            }
            Ok(Err(e)) => {
                *err = Some(e);
                *job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            Err(_) => {
                *err = Some("background task stopped unexpectedly".into());
                *job = None;
            }
        }
    }
    false
}
