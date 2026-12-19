use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App, Page};
use crate::db::*;
use anyhow::Result;
use eframe::egui::{self, RichText};

pub struct DashData {
    pub overview: Overview,
    pub top_imp: Vec<(String, f64)>,
    pub top_exp: Vec<(String, f64)>,
    pub top_hs: Vec<(String, f64)>,
    pub top_prod: Vec<(String, f64)>,
    pub top_cty: Vec<(String, f64)>,
    pub monthly: Vec<(String, f64, i64, f64)>,
    pub recent: Vec<SearchRow>,
}

pub struct DashState {
    pub data: Option<DashData>,
    pub job: Option<Job<DashData>>,
    pub err: Option<String>,
    pub quick: String,
    pub dirty: bool,
}

impl Default for DashState {
    fn default() -> Self {
        DashState { data: None, job: None, err: None, quick: String::new(), dirty: true }
    }
}

fn load(db: &Db, include_samples: bool) -> Result<DashData> {
    let f = Filter { include_samples, ..Default::default() };
    let mut overview = db.overview()?;
    overview.pending_suggestions = db.merge_suggestions(100)?.len();
    Ok(DashData {
        overview,
        top_imp: db.top(&f, Dim::Importer, Metric::Amount, 10)?,
        top_exp: db.top(&f, Dim::Exporter, Metric::Amount, 10)?,
        top_hs: db.top(&f, Dim::Hs, Metric::Amount, 8)?,
        top_prod: db.top(&f, Dim::Product, Metric::Amount, 8)?,
        top_cty: db.top(&f, Dim::ImporterCountry, Metric::Amount, 8)?,
        monthly: db.monthly(&f)?,
        recent: db.list_searches()?.into_iter().take(6).collect(),
    })
}

impl App {
    pub fn show_dashboard(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.dash.job, &mut self.dash.data, &mut self.dash.err);
        if self.dash.dirty && self.dash.job.is_none() {
            self.dash.dirty = false;
            let inc = self.settings.include_samples;
            self.dash.job = Some(jobs::spawn(&self.ctx, move |db| load(db, inc)));
        }

        ui.horizontal(|ui| {
            heading(ui, "Dashboard");
            if ui.button("Refresh").clicked() {
                self.dash.dirty = true;
            }
            if self.dash.job.is_some() {
                ui.spinner();
            }
        });
        ui.add_space(6.0);

        // quick search
        let mut go = false;
        card(ui, "", |ui| {
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.dash.quick)
                        .hint_text("Search everything: company, product, HS code, country - or an ID like TR-000123")
                        .desired_width(ui.available_width() - 90.0),
                );
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = true;
                }
                if ui.button("Search").clicked() {
                    go = true;
                }
            });
        });
        if go {
            let t = self.dash.quick.trim().to_string();
            if let Some(id) = parse_record_code(&t).filter(|_| t.to_uppercase().starts_with("TR-")) {
                self.open_record(id);
            } else {
                self.open_filter(Filter { text: t, include_samples: self.settings.include_samples, ..Default::default() });
            }
            return;
        }
        if let Some(e) = &self.dash.err {
            ui.colored_label(WARN, e);
        }

        let mut goto = None;
        let mut reopen_search = None;
        let Some(d) = &self.dash.data else {
            if self.dash.job.is_none() {
                muted(ui, "No data yet. Open 'Collect data' to run your first search.");
            }
            return;
        };
        egui::ScrollArea::vertical().id_salt("dash_scroll").show(ui, |ui| {
            ui.add_space(6.0);
            let o = &d.overview;
            ui.horizontal_wrapped(|ui| {
                tile(ui, "Records", &int(o.records));
                tile(ui, "Companies", &int(o.companies));
                tile(ui, "Searches", &int(o.searches));
                tile(ui, "Samples / low value", &int(o.samples));
                egui::Frame::new()
                    .fill(PANEL)
                    .stroke(egui::Stroke::new(1.0_f32, if o.pending_suggestions > 0 { WARN } else { BORDER }))
                    .corner_radius(8)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_min_width(120.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Merge suggestions waiting").color(MUTED).size(12.0));
                            ui.label(RichText::new(if o.pending_suggestions >= 100 { "100+".into() } else { o.pending_suggestions.to_string() }).size(22.0).strong());
                            if ui.small_button("Review").clicked() {
                                goto = Some(Page::Merges);
                            }
                        });
                    });
            });
            ui.add_space(8.0);

            ui.columns(2, |c| {
                card(&mut c[0], "Top importers", |ui| {
                    bar_list(ui, &d.top_imp, Fmt::Money);
                });
                card(&mut c[1], "Top exporters", |ui| {
                    bar_list(ui, &d.top_exp, Fmt::Money);
                });
            });
            ui.add_space(8.0);
            ui.columns(3, |c| {
                card(&mut c[0], "Top HS codes", |ui| {
                    bar_list(ui, &d.top_hs, Fmt::Money);
                });
                card(&mut c[1], "Top products", |ui| {
                    bar_list(ui, &d.top_prod, Fmt::Money);
                });
                card(&mut c[2], "Top importing countries", |ui| {
                    bar_list(ui, &d.top_cty, Fmt::Money);
                });
            });
            ui.add_space(8.0);
            card(ui, "Monthly value", |ui| {
                let pts: Vec<(String, f64)> = d.monthly.iter().map(|m| (m.0.clone(), m.1)).collect();
                line_chart(ui, "dash_monthly", &pts, Fmt::Money, 180.0);
            });
            ui.add_space(8.0);
            ui.columns(2, |c| {
                card(&mut c[0], "Data quality", |ui| {
                    let total = o.records.max(1) as f64;
                    let items = vec![
                        ("Full (amount, weight, qty and HS code)".to_string(), o.full as f64),
                        ("Partial".to_string(), o.partial as f64),
                        ("Minimal".to_string(), o.minimal as f64),
                        ("Tagged as sample / low value".to_string(), o.samples as f64),
                    ];
                    bar_list(ui, &items, Fmt::Count);
                    ui.add_space(4.0);
                    muted(
                        ui,
                        &format!(
                            "{:.0}% of records are complete. Blank numbers count as 0 and blank text as N/A; samples are kept but left out of charts unless you include them.",
                            o.full as f64 * 100.0 / total
                        ),
                    );
                });
                card(&mut c[1], "Recent searches", |ui| {
                    if d.recent.is_empty() {
                        muted(ui, "No searches yet.");
                    }
                    for s in &d.recent {
                        ui.horizontal(|ui| {
                            if ui.link(format!("#{} {}", s.id, s.created_at)).clicked() {
                                reopen_search = Some(s.id);
                            }
                            ui.label(format!("{} | {} rows | {}", s.trade_type, int(s.rows), s.status));
                        });
                    }
                });
            });
        });
        if let Some(p) = goto {
            self.page = p;
        }
        if let Some(id) = reopen_search {
            self.open_filter(Filter { search_id: Some(id), include_samples: true, ..Default::default() });
        }
    }
}
