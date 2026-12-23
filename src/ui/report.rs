//! Report page: tick what to include, export one zip to share (V3).
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::report::Items;
use eframe::egui;

pub struct ReportState {
    pub items: Items,
    pub job: Option<Job<String>>,
    pub msg: Option<String>,
    pub err: Option<String>,
    confirm_private: bool,
}
impl Default for ReportState {
    fn default() -> Self {
        Self { items: Items { summary: true, logs: true, searches: true, usage: true, settings: true, system: true, hide_contacts: true, ..Default::default() }, job: None, msg: None, err: None, confirm_private:false }
    }
}

fn kb(b: u64) -> String { if b > 1_048_576 { format!("{:.1} MB", b as f64 / 1_048_576.0) } else { format!("{} KB", b / 1024) } }

impl App {
    pub fn show_report(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.report.job, &mut self.report.msg, &mut self.report.err);
        heading(ui, "Report");
        muted(ui, "Export diagnostic information as a ZIP.");
        ui.add_space(8.0);
        let (dbsize, logsize) = crate::report::sizes();
        let busy = self.report.job.is_some();
        card(ui, "What to include", |ui| {
            let it = &mut self.report.items;
            ui.horizontal(|ui|{
                if ui.selectable_label(!it.anonymized&&!it.private,"Standard").clicked(){it.anonymized=false;it.private=false;}
                if ui.selectable_label(it.anonymized,"Anonymized").clicked(){it.anonymized=true;it.private=false;it.database=false;}
                if ui.selectable_label(it.private,"Private").clicked(){it.private=true;it.anonymized=false;}
            });
            ui.checkbox(&mut it.summary, "Data summary: counts, completeness, duplicates, flagged prices (small, no company names)");
            ui.checkbox(&mut it.logs, format!("Logs: errors and steps ({})", kb(logsize)));
            ui.checkbox(&mut it.searches, "Search history: status, pages and rows of every search");
            ui.checkbox(&mut it.usage, "Features used: which actions and CRM steps you used");
            ui.checkbox(&mut it.settings, "Settings (folder paths removed)");
            ui.checkbox(&mut it.system, "System info: app version, operating system");
            ui.separator();
            ui.add_enabled_ui(!it.anonymized,|ui|{
                ui.checkbox(&mut it.database, format!("Database copy ({}). Contains your shipments and companies", kb(dbsize)));
            });
            ui.add_enabled_ui(it.database && it.private, |ui| {
                ui.checkbox(&mut it.hide_contacts, "Hide contacts and emails in the database copy (recommended)");
            });
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let any = { let i = &self.report.items; i.summary || i.logs || i.searches || i.usage || i.settings || i.system || i.database };
            let mut export=ui.add_enabled_ui(!busy && any, |ui| primary_button(ui, "Export report")).inner.clicked();
            if export && self.report.items.private {self.report.confirm_private=true;export=false;}
            if self.report.confirm_private {
                ui.label("Private reports may contain contacts, shipment details, and full logs.");
                if ui.button("Confirm private export").clicked(){self.report.confirm_private=false;export=true;}
                if ui.button("Cancel").clicked(){self.report.confirm_private=false;}
            }
            if export {
                if let Some(path) = rfd::FileDialog::new().set_file_name(format!("trade_data_report_{}.zip", chrono::Local::now().format("%Y%m%d_%H%M"))).save_file() {
                    let it = self.report.items.clone();
                    let s = self.settings.clone();
                    self.report.msg = None;
                    crate::logging::event("report","export_requested",true,None,None);
                    self.report.job = Some(jobs::spawn(&self.ctx, move |db| {
                        let result=crate::report::export(db, &path, &it, &s);
                        if result.is_err(){crate::logging::event("report","export_failed",false,None,Some("EXPORT_FAILED"));}
                        result
                    }));
                }
            }
            if busy { ui.spinner(); }
        });
        if let Some(m) = &self.report.msg { ui.colored_label(GOOD, m); }
        if let Some(e) = &self.report.err { ui.colored_label(WARN, e); }
    }
}
