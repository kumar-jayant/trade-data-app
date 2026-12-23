use super::widgets::*;
use super::{theme::*, App};
use crate::db::{Filter, SearchRow};
use crate::scraper::{self, Cmd, Event, SearchParams};
use eframe::egui::{self, RichText};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

// A short generated WAV avoids a runtime audio dependency or external files.
pub fn alert(volume: u8) {
    #[cfg(windows)]
    if volume > 0 {
        std::thread::spawn(move || {
            #[link(name="winmm")]
            extern "system" { fn PlaySoundW(data: *const u8, module: usize, flags: u32) -> i32; }
            let mut wave = Vec::from(&b"RIFF"[..]);
            wave.extend(4036u32.to_le_bytes());
            wave.extend(b"WAVEfmt ");
            wave.extend(16u32.to_le_bytes());
            wave.extend([1,0,1,0]);
            wave.extend(8000u32.to_le_bytes());
            wave.extend(8000u32.to_le_bytes());
            wave.extend([1,0,8,0]);
            wave.extend(b"data");
            wave.extend(4000u32.to_le_bytes());
            for i in 0..4000 {
                let level = if (1500..2000).contains(&i) { 0.0 } else { volume.min(100) as f32 };
                wave.push((128.0 + level * (i as f32 * 0.69).sin()) as u8);
            }
            // SND_MEMORY | SND_SYNC. The buffer stays alive through playback.
            unsafe { PlaySoundW(wave.as_ptr(), 0, 4); }
        });
    }
    #[cfg(not(windows))]
    let _ = volume;
}

pub struct RunState {
    pub started: std::time::Instant,
    pub initial: u32,
    pub tx: Sender<Cmd>,
    pub rx: Receiver<Event>,
    pub search_id: i64,
    pub page: u32,
    pub total: u32,
    pub rows: i64,
    pub prompt: Option<String>,
}

pub struct CollectState {
    pub manual: Option<Receiver<String>>,
    pub status: String,
    pub params: SearchParams,
    pub run: Option<RunState>,
    pub logs: Vec<String>,
    pub searches: Vec<SearchRow>,
    pub searches_dirty: bool,
    pub result: Option<(bool, String)>,
}

impl CollectState {
    pub fn new() -> Self {
        let today = chrono::Local::now().date_naive();
        let params = SearchParams {
            trade_type: "Import".into(),
            date_from: (today - chrono::Duration::days(180)).format("%Y-%m-%d").to_string(),
            date_to: today.format("%Y-%m-%d").to_string(),
            ..Default::default()
        };
        CollectState { manual: None, status:"Idle".into(), params, run: None, logs: vec![], searches: vec![], searches_dirty: true, result: None }
    }

    pub fn running(&self) -> bool {
        self.run.is_some()
    }
}

impl App {
    /// Drains events from the scraper thread.
    pub fn poll_collect(&mut self) {
        if let Some(rx) = &self.collect.manual {
            if let Ok(msg) = rx.try_recv() { self.collect.manual = None; self.toast(msg); }
        }
        let mut finished: Option<(bool, String)> = None;
        if let Some(run) = &mut self.collect.run {
            while let Ok(ev) = run.rx.try_recv() {
                match ev {
                    Event::Log(l) => {
                        if l.starts_with("Verification complete") {
                            run.prompt = None;
                            self.collect.status = "Collecting".into();
                            crate::logging::event("collection","manual_verification_completed",true,None,None);
                        }
                        self.collect.logs.push(l);
                    },
                    Event::Progress { search_id, page, total, rows } => {
                        if page!=run.page {
                            crate::logging::event("collection","page_stored",true,usize::try_from(rows).ok(),None);
                        }
                        run.search_id = search_id;
                        self.collect.status = format!("Page {page} of {total}");
                        run.page = page;
                        run.total = total;
                        run.rows = rows;
                        run.prompt = None;
                    }
                    Event::NeedUser(m) => {
                        crate::logging::event("collection","manual_action_required",false,None,Some(if m.contains("CAPTCHA"){"CAPTCHA"}else{"COLLECTION_PAUSED"}));
                        alert(self.settings.alert_volume);
                        self.collect.status = if m.contains("CAPTCHA") { "CAPTCHA" } else { "Paused" }.into();
                        self.collect.logs.push(format!("Paused: {m}"));
                        run.prompt = Some(m);
                    }
                    Event::Finished { search_id, ok, msg } => {
                        run.search_id = search_id;
                        finished = Some((ok, msg));
                    }
                }
            }
        }
        if let Some((ok, msg)) = finished {
            let duration=self.collect.run.as_ref().map(|run|run.started.elapsed());
            let rows=self.collect.run.as_ref().and_then(|run|usize::try_from(run.rows).ok());
            crate::logging::timed_event("collection","search_finished",ok,rows,duration,(!ok).then_some("COLLECTION_INTERRUPTED"));
            self.collect.status = if ok { "Finished" } else if msg == "stopped" { "Stopped" } else { "Error" }.into();
            if !ok && msg != "stopped" { alert(self.settings.alert_volume); }
            self.collect.logs.push(msg.clone());
            self.collect.run = None;
            self.collect.result = Some((ok, msg.clone()));
            self.collect.searches_dirty = true;
            self.data_changed();
            self.toast(if ok { msg } else { format!("Collection stopped: {msg}") });
        }
    }

    pub(super) fn start_run(&mut self, resume: Option<(i64, u32)>, params: SearchParams) {
        crate::logging::event("collection",if resume.is_some(){"search_resumed"}else{"search_started"},true,None,None);
        let (etx, erx) = std::sync::mpsc::channel();
        let (ctx_tx, crx) = std::sync::mpsc::channel();
        let repaint_ctx = self.ctx.clone();
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(move || repaint_ctx.request_repaint());
        scraper::start(params, resume, self.settings.clone(), etx, crx, repaint);
        self.collect.run = Some(RunState { started: std::time::Instant::now(), initial: resume.map(|x|x.1).unwrap_or(0), tx: ctx_tx, rx: erx, search_id: resume.map(|r| r.0).unwrap_or(0), page: 0, total: 0, rows: 0, prompt: None });
        self.collect.status = "Collecting".into();
        self.collect.logs.clear();
        self.collect.result = None;
    }

    pub fn show_collect(&mut self, ui: &mut egui::Ui) {
        if self.collect.searches_dirty {
            self.collect.searches_dirty = false;
            self.collect.searches = self.db.list_searches().unwrap_or_default();
        }
        heading(ui, "Collect data");
        muted(ui, "Fill the fields below. The app opens a browser window, searches the website for you and saves every result page.");
        ui.add_space(6.0);

        let running = self.collect.running() || self.collect.manual.is_some();
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!running, egui::Button::new("Launch Chromium")).clicked() {
                let (tx,rx) = std::sync::mpsc::channel();
                self.collect.manual = Some(rx);
                let settings = self.settings.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let msg = scraper::manual(settings).map(|_| "Chromium closed".to_string()).unwrap_or_else(|e| e.to_string());
                    let _ = tx.send(msg);
                    ctx.request_repaint();
                });
            }
            if self.collect.manual.is_some() { ui.label("Close Chromium before starting collection."); }
            if ui.add(egui::Slider::new(&mut self.settings.alert_volume,0..=100).text("Alert volume")).changed() { self.settings.save(); }
            if ui.button("Test sound").clicked() { alert(self.settings.alert_volume); }
        });
        let mut start = false;
        card(ui, "New search", |ui| {
            ui.add_enabled_ui(!running, |ui| {
                let p = &mut self.collect.params;
                ui.horizontal(|ui| {
                    ui.label("Type");
                    ui.selectable_value(&mut p.trade_type, "Import".to_string(), "Import");
                    ui.selectable_value(&mut p.trade_type, "Export".to_string(), "Export");
                });
                egui::Grid::new("collect_grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    let w = 360.0;
                    ui.label("Product / keyword");
                    ui.add(egui::TextEdit::singleline(&mut p.product).hint_text("several: separate with commas").desired_width(w));
                    ui.end_row();
                    ui.label("HS code");
                    ui.add(egui::TextEdit::singleline(&mut p.hs_code).hint_text("digits only, several separated by commas").desired_width(w));
                    ui.end_row();
                });
                egui::CollapsingHeader::new(RichText::new("More filters: importer, exporter, countries, dates").strong()).show(ui, |ui| {
                egui::Grid::new("collect_grid2").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    let w = 360.0;
                    ui.label("Importer");
                    ui.add(egui::TextEdit::singleline(&mut p.importer).desired_width(w));
                    ui.end_row();
                    ui.label("Exporter");
                    ui.add(egui::TextEdit::singleline(&mut p.exporter).desired_width(w));
                    ui.end_row();
                    ui.label("Importer country");
                    ui.add(egui::TextEdit::singleline(&mut p.importer_country).hint_text("e.g. India").desired_width(w));
                    ui.end_row();
                    ui.label("Exporter country");
                    ui.add(egui::TextEdit::singleline(&mut p.exporter_country).hint_text("e.g. Vietnam").desired_width(w));
                    ui.end_row();
                    ui.label("Date from / to");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut p.date_from).hint_text("YYYY-MM-DD").desired_width(110.0));
                        ui.add(egui::TextEdit::singleline(&mut p.date_to).hint_text("YYYY-MM-DD").desired_width(110.0));
                    });
                    ui.end_row();
                });
                });
            });
            ui.add_space(6.0);
            let p = &self.collect.params;
            let has_term = ![&p.product, &p.hs_code, &p.importer, &p.exporter, &p.importer_country, &p.exporter_country]
                .iter()
                .all(|s| s.trim().is_empty());
            ui.horizontal(|ui| {
                if ui.add_enabled_ui(!running && has_term, |ui| primary_button(ui, "Start collecting")).inner.clicked() {
                    start = true;
                }
                if !has_term {
                    muted(ui, "Enter at least one search term.");
                }
                muted(ui, &format!("Pages are collected with a {:.0}-{:.0} s pause between them (change in Settings).", self.settings.min_delay_s, self.settings.max_delay_s));
            });
        });
        if start {
            let params = self.collect.params.clone();
            self.start_run(None, params);
        }

        // live status
        let mut cont = false;
        let mut stop = false;
        if let Some(run) = &self.collect.run {
            ui.add_space(8.0);
            card(ui, "Running", |ui| {
                if run.total > 0 {
                    let target = if self.settings.max_pages == 0 { run.total } else { run.total.min(self.settings.max_pages) };
                    let eta = run.started.elapsed().as_secs_f64() / run.page.saturating_sub(run.initial).max(1) as f64 * target.saturating_sub(run.page) as f64;
                    ui.label(format!("Collecting through page {target}   •   Estimated {eta:.0} s remaining"));
                    ui.add(egui::ProgressBar::new(run.page as f32 / target as f32).text(format!("Page {} of {}  |  {} rows saved", run.page, run.total, int(run.rows))));
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Starting...");
                    });
                }
                if let Some(msg) = &run.prompt {
                    ui.add_space(6.0);
                    egui::Frame::new().fill(egui::Color32::from_rgb(253, 246, 233)).corner_radius(6).inner_margin(10).show(ui, |ui| {
                        ui.label(RichText::new(msg).color(WARN));
                        ui.horizontal(|ui| {
                            if !msg.contains("CAPTCHA") && ui.button("Continue").clicked() {
                                cont = true;
                            }
                            if ui.button("Stop and keep what was collected").clicked() {
                                stop = true;
                            }
                        });
                    });
                } else if ui.button("Stop after this page").clicked() {
                    stop = true;
                }
            });
        }
        if let Some(run) = &mut self.collect.run {
            if cont {
                let _ = run.tx.send(Cmd::Continue);
                run.prompt = None;
            }
            if stop {
                let _ = run.tx.send(Cmd::Stop);
            }
        }
        if let Some((ok, msg)) = &self.collect.result {
            ui.add_space(6.0);
            ui.colored_label(if *ok { GOOD } else { WARN }, msg);
        }

        ui.add_space(8.0);
        let mut open_search = None;
        let mut resume = None;
        let mut delete = None;
        card(ui, "Log", |ui| {
            egui::ScrollArea::vertical().id_salt("collect_log").max_height(110.0).stick_to_bottom(true).show(ui, |ui| {
                if self.collect.logs.is_empty() {
                    muted(ui, "Nothing yet.");
                }
                for l in &self.collect.logs {
                    ui.label(RichText::new(l).size(12.0).color(MUTED));
                }
            });
        });
        ui.add_space(8.0);
        card(ui, "Saved searches", |ui| {
            egui::ScrollArea::vertical().id_salt("collect_hist").max_height(260.0).show(ui, |ui| {
                if self.collect.searches.is_empty() {
                    muted(ui, "No searches saved yet.");
                }
                for s in &self.collect.searches {
                    let params: SearchParams = serde_json::from_str(&s.params_json).unwrap_or_default();
                    let desc = [&params.product, &params.hs_code, &params.importer, &params.exporter, &params.importer_country, &params.exporter_country]
                        .iter()
                        .filter(|x| !x.trim().is_empty())
                        .map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(" / ");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("#{}", s.id)).strong());
                        ui.label(format!("{}  {}  {}", s.created_at, s.trade_type, desc));
                        ui.label(RichText::new(format!("{} rows, page {}/{}, {}", int(s.rows), s.pages_done, s.pages_total, s.status)).color(MUTED));
                        if ui.small_button("View data").clicked() {
                            open_search = Some(s.id);
                        }
                        let unfinished = s.status != "done";
                        if unfinished && !running && ui.small_button("Resume").on_hover_text("Continue from the page after the last saved one").clicked() {
                            resume = Some((s.id, s.pages_done as u32, params.clone()));
                        }
                        if !running && ui.small_button("Delete").on_hover_text("Deletes this search and its records").clicked() {
                            delete = Some(s.id);
                        }
                    });
                }
            });
        });
        if let Some(id) = open_search {
            self.open_filter(Filter { search_id: Some(id), include_samples: true, ..Default::default() });
        }
        if let Some((id, done, params)) = resume {
            self.start_run(Some((id, done)), params);
        }
        if let Some(id) = delete {
            let _ = self.db.delete_search(id);
            self.collect.searches_dirty = true;
            self.data_changed();
        }
    }
}
