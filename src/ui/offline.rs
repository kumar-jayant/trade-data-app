use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::*;
use crate::export;
use eframe::egui::{self, RichText};

pub struct Detail {
    pub rec: RecordRow,
    pub raw: Vec<(String, String)>,
    pub note: String,
    pub tags: String,
    pub starred: bool,
}

pub struct OfflineState {
    pub filter: Filter,
    pub page: usize,
    pub sort: String,
    pub desc: bool,
    pub dirty: bool,
    pub job: Option<Job<(Vec<RecordRow>, i64)>>,
    pub result: Option<(Vec<RecordRow>, i64)>,
    pub rows: Vec<RecordRow>,
    pub total: i64,
    pub err: Option<String>,
    pub selected_id: Option<i64>,
    pub detail: Option<Detail>,
    pub saved: Vec<(i64, String, Filter)>,
    pub saved_dirty: bool,
    pub save_name: String,
    pub export_job: Option<Job<usize>>,
    pub export_result: Option<usize>,
}

const PAGE_SIZE: i64 = 100;

impl OfflineState {
    pub fn new() -> Self {
        OfflineState {
            filter: Filter::default(),
            page: 0,
            sort: "Date".into(),
            desc: true,
            dirty: true,
            job: None,
            result: None,
            rows: vec![],
            total: 0,
            err: None,
            selected_id: None,
            detail: None,
            saved: vec![],
            saved_dirty: true,
            save_name: String::new(),
            export_job: None,
            export_result: None,
        }
    }
}

impl App {
    fn load_detail(&mut self) {
        let Some(id) = self.offline.selected_id else {
            self.offline.detail = None;
            return;
        };
        if self.offline.detail.as_ref().map(|d| d.rec.id) == Some(id) {
            return;
        }
        self.offline.detail = match self.db.get_record(id) {
            Ok(Some(rec)) => Some(Detail {
                raw: self.db.record_raw(id).unwrap_or_default(),
                note: rec.note.clone(),
                tags: rec.tags.clone(),
                starred: rec.starred,
                rec,
            }),
            _ => None,
        };
    }

    fn start_export(&mut self, xlsx: bool) {
        let name = if xlsx { "trade_data.xlsx" } else { "trade_data.csv" };
        let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() else {
            return;
        };
        let f = self.offline.filter.clone();
        self.offline.export_job = Some(jobs::spawn(&self.ctx, move |db| {
            if xlsx {
                export::export_xlsx(db, &f, &path)
            } else {
                export::export_csv(db, &f, &path)
            }
        }));
        self.toast("Exporting...");
    }

    pub fn show_offline(&mut self, ui: &mut egui::Ui) {
        // results from the worker
        if jobs::poll(&mut self.offline.job, &mut self.offline.result, &mut self.offline.err) {
            // still running
        }
        if let Some((rows, total)) = self.offline.result.take() {
            self.offline.rows = rows;
            self.offline.total = total;
        }
        let mut export_done = None;
        let mut export_err = None;
        jobs::poll(&mut self.offline.export_job, &mut export_done, &mut export_err);
        if let Some(n) = export_done {
            self.toast(format!("Exported {} rows", int(n as i64)));
        }
        if let Some(e) = export_err {
            self.toast(format!("Export failed: {e}"));
        }
        if self.offline.saved_dirty {
            self.offline.saved_dirty = false;
            self.offline.saved = self.db.list_filters().unwrap_or_default();
        }
        if self.offline.dirty && self.offline.job.is_none() {
            self.offline.dirty = false;
            let f = self.offline.filter.clone();
            let (sort, desc) = (self.offline.sort.clone(), self.offline.desc);
            let offset = self.offline.page as i64 * PAGE_SIZE;
            self.offline.job = Some(jobs::spawn(&self.ctx, move |db| {
                let rows = db.query_records(&f, &sort, desc, PAGE_SIZE, offset)?;
                let n = db.count_records(&f)?;
                Ok((rows, n))
            }));
        }
        self.load_detail();

        ui.horizontal(|ui| {
            heading(ui, "Offline search");
            if self.offline.job.is_some() {
                ui.spinner();
            }
        });
        muted(ui, "Search everything you have saved. Nothing here needs the internet.");
        ui.add_space(6.0);

        let mut apply = false;
        let mut save_filter = false;
        let mut load_filter: Option<Filter> = None;
        let mut delete_filter = None;
        let mut export = None;
        card(ui, "", |ui| {
            let f = &mut self.offline.filter;
            ui.horizontal_wrapped(|ui| {
                ui.label("Words");
                let r = ui.add(egui::TextEdit::singleline(&mut f.text).hint_text("any column, or an ID like TR-000123").desired_width(240.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    apply = true;
                }
                if primary_button(ui, "Search").clicked() {
                    apply = true;
                }
                if ui.button("Clear").clicked() {
                    *f = Filter { include_samples: false, ..Default::default() };
                    apply = true;
                }
            });
            egui::CollapsingHeader::new(RichText::new("More filters").strong()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, field, w) in [
                    ("Exporter", &mut f.exporter, 130.0),
                    ("Importer", &mut f.importer, 130.0),
                    ("Product", &mut f.product, 130.0),
                    ("Specification", &mut f.specification, 150.0),
                    ("HS code", &mut f.hs, 70.0),
                    ("Country (either)", &mut f.country, 100.0),
                    ("Exp. country", &mut f.exporter_country, 100.0),
                    ("Imp. country", &mut f.importer_country, 100.0),
                ] {
                    ui.label(label);
                    ui.add(egui::TextEdit::singleline(field).desired_width(w));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("From");
                ui.add(egui::TextEdit::singleline(&mut f.date_from).hint_text("YYYY-MM-DD").desired_width(90.0));
                ui.label("To");
                ui.add(egui::TextEdit::singleline(&mut f.date_to).hint_text("YYYY-MM-DD").desired_width(90.0));
                egui::ComboBox::from_id_salt("off_type")
                    .selected_text(if f.trade_type.is_empty() { "Import + Export".to_string() } else { f.trade_type.clone() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut f.trade_type, String::new(), "Import + Export");
                        ui.selectable_value(&mut f.trade_type, "Import".into(), "Import");
                        ui.selectable_value(&mut f.trade_type, "Export".into(), "Export");
                    });
                ui.label("Tag");
                ui.add(egui::TextEdit::singleline(&mut f.tag).desired_width(80.0));
                ui.checkbox(&mut f.include_samples, "Include samples");
                ui.checkbox(&mut f.show_hidden, "Show hidden (irrelevant / duplicate)");
                ui.checkbox(&mut f.complete_only, "Complete records only");
                ui.checkbox(&mut f.starred_only, "Starred only");
                if let Some(s) = f.search_id {
                    if ui.small_button(format!("Search #{s} only x")).clicked() {
                        f.search_id = None;
                        apply = true;
                    }
                }
            });
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.offline.save_name).hint_text("name this filter").desired_width(140.0));
                if ui.button("Save filter").clicked() && !self.offline.save_name.trim().is_empty() {
                    save_filter = true;
                }
                egui::ComboBox::from_id_salt("saved_filters")
                    .selected_text("Saved filters")
                    .show_ui(ui, |ui| {
                        for (id, name, flt) in &self.offline.saved {
                            ui.horizontal(|ui| {
                                if ui.selectable_label(false, name).clicked() {
                                    load_filter = Some(flt.clone());
                                }
                                if ui.small_button("x").on_hover_text("Delete this saved filter").clicked() {
                                    delete_filter = Some(*id);
                                }
                            });
                        }
                        if self.offline.saved.is_empty() {
                            ui.label("None saved yet");
                        }
                    });
                ui.separator();
                if ui.button("Export CSV").clicked() {
                    export = Some(false);
                }
                if ui.button("Export Excel").clicked() {
                    export = Some(true);
                }
            });
        });
        if apply {
            self.offline.page = 0;
            self.offline.dirty = true;
        }
        if save_filter {
            let name = self.offline.save_name.clone();
            let _ = self.db.save_filter(&name, &self.offline.filter);
            self.offline.save_name.clear();
            self.offline.saved_dirty = true;
            self.toast("Filter saved");
        }
        if let Some(f) = load_filter {
            self.offline.filter = f;
            self.offline.page = 0;
            self.offline.dirty = true;
        }
        if let Some(id) = delete_filter {
            let _ = self.db.delete_filter(id);
            self.offline.saved_dirty = true;
        }
        if let Some(x) = export {
            self.start_export(x);
        }

        // pager
        let pages = ((self.offline.total + PAGE_SIZE - 1) / PAGE_SIZE).max(1) as usize;
        ui.horizontal(|ui| {
            ui.label(format!("{} records", int(self.offline.total)));
            if ui.add_enabled(self.offline.page > 0, egui::Button::new("< Prev")).clicked() {
                self.offline.page -= 1;
                self.offline.dirty = true;
            }
            ui.label(format!("Page {} of {}", self.offline.page + 1, pages));
            if ui.add_enabled(self.offline.page + 1 < pages, egui::Button::new("Next >")).clicked() {
                self.offline.page += 1;
                self.offline.dirty = true;
            }
            if let Some(e) = &self.offline.err {
                ui.colored_label(WARN, e);
            }
        });

        // detail side panel
        let mut action: Option<DetailAction> = None;
        if let Some(d) = &mut self.offline.detail {
            egui::SidePanel::right("rec_detail")
                .default_width(360.0)
                .frame(egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0_f32, BORDER)).inner_margin(12))
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("detail_scroll").show(ui, |ui| {
                        action = detail_panel(ui, d);
                    });
                });
        }

        let selected = self.offline.selected_id;
        let (clicked, sort_changed) = records_table(
            ui,
            "offline_table",
            &self.offline.rows,
            selected,
            Some(SortSpec { col: &mut self.offline.sort, desc: &mut self.offline.desc }),
            ui.available_height() - 6.0,
        );
        if sort_changed {
            self.offline.page = 0;
            self.offline.dirty = true;
        }
        if let Some(id) = clicked {
            self.offline.selected_id = Some(id);
        }

        match action {
            Some(DetailAction::Close) => {
                self.offline.selected_id = None;
                self.offline.detail = None;
            }
            Some(DetailAction::Save) => {
                if let Some(d) = &self.offline.detail {
                    let _ = self.db.set_record_meta(d.rec.id, &d.note, &d.tags, d.starred);
                    let id = d.rec.id;
                    if let Some(r) = self.offline.rows.iter_mut().find(|r| r.id == id) {
                        r.note = d.note.clone();
                        r.tags = d.tags.clone();
                        r.starred = d.starred;
                    }
                    self.toast("Saved");
                }
            }
            Some(DetailAction::Sample(v)) => {
                if let Some(d) = &self.offline.detail {
                    let id = d.rec.id;
                    let _ = self.db.set_manual_sample(&[id], v);
                    self.offline.detail = None; // reload
                    self.offline.dirty = true;
                    self.dash.dirty = true;
                }
            }
            Some(DetailAction::Company(id)) => self.open_company(id),
            Some(DetailAction::ReviewContacts(id))=>{
                if crate::detail_contacts::index_record(&self.db.conn,id).is_err(){
                    self.toast("Could not scan this shipment. Try again.");
                }else{
                    self.detail_review.set_scope(crate::detail_contacts::Scope::Record(id));
                    self.page=super::Page::DetailReview;
                }
            }
            None => {}
        }
    }
}

enum DetailAction {
    Close,
    Save,
    Sample(Option<bool>),
    Company(i64),
    ReviewContacts(i64),
}

fn detail_panel(ui: &mut egui::Ui, d: &mut Detail) -> Option<DetailAction> {
    let mut act = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(record_code(d.rec.id)).size(18.0).strong());
        if ui.small_button("Review Detail contacts").clicked(){act=Some(DetailAction::ReviewContacts(d.rec.id));}
        if ui.small_button("Close").clicked() {
            act = Some(DetailAction::Close);
        }
    });
    let r = &d.rec;
    ui.label(format!("{} | {} | search #{}", r.trade_date, r.trade_type, r.search_id));
    ui.add_space(4.0);
    egui::Grid::new("detail_grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
        let mut row = |k: &str, v: String| {
            ui.label(RichText::new(k).color(MUTED));
            ui.label(v);
            ui.end_row();
        };
        row("Exporter", r.exporter.clone());
        row("Importer", r.importer.clone());
        row("Specification hints", crate::detail::parse(&r.detail).join(" • "));
        row("Detail", r.detail.clone());
        row("HS code", r.hs_code.clone());
        row("Qty", format!("{}", r.qty));
        row("Gross weight", format!("{}", r.gross_weight));
        row("Net weight", format!("{}", r.net_weight));
        row("Amount ($)", format!("{:.2}", r.amount));
        row("Unit price ($)", if r.unit_price > 0.0 { price(r.unit_price) } else { "-".into() });
        row("Route", format!("{} > {}", r.exporter_country, r.importer_country));
        row("Ports", format!("{} / {}", r.local_port, r.foreign_port));
        row("Mode", r.transaction_mode.clone());
        row("Database", r.db_name.clone());
        row("Completeness", r.completeness.clone());
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if r.is_sample {
            ui.label(RichText::new("Sample / low value").color(WARN).strong());
            if !r.sample_reason.is_empty() {
                ui.label(RichText::new(&r.sample_reason).color(MUTED).size(12.0));
            }
        } else {
            ui.label(RichText::new("Counted as a normal shipment").color(GOOD));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("Mark as sample").clicked() {
            act = Some(DetailAction::Sample(Some(true)));
        }
        if ui.small_button("Not a sample").clicked() {
            act = Some(DetailAction::Sample(Some(false)));
        }
        if ui.small_button("Use automatic rule").clicked() {
            act = Some(DetailAction::Sample(None));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if r.exporter_co != 0 && ui.small_button("Exporter profile").clicked() {
            act = Some(DetailAction::Company(r.exporter_co));
        }
        if r.importer_co != 0 && ui.small_button("Importer profile").clicked() {
            act = Some(DetailAction::Company(r.importer_co));
        }
    });
    ui.add_space(8.0);
    ui.separator();
    ui.checkbox(&mut d.starred, "Starred");
    ui.label("Tags (comma separated)");
    ui.add(egui::TextEdit::singleline(&mut d.tags).desired_width(f32::INFINITY));
    ui.label("Note");
    ui.add(egui::TextEdit::multiline(&mut d.note).desired_rows(3).desired_width(f32::INFINITY));
    if ui.button("Save note, tags and star").clicked() {
        act = Some(DetailAction::Save);
    }
    ui.add_space(8.0);
    egui::CollapsingHeader::new(format!("All original columns ({})", d.raw.len())).show(ui, |ui| {
        egui::Grid::new("raw_grid").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
            for (k, v) in &d.raw {
                if v.is_empty() {
                    continue;
                }
                ui.label(RichText::new(k).color(MUTED).size(12.0));
                ui.label(RichText::new(v).size(12.0));
                ui.end_row();
            }
        });
    });
    act
}
