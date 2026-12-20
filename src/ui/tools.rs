//! Clean-up and Leads screens (V2).
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::Lead;
use eframe::egui::{self, RichText};

#[derive(Default)]
pub struct ToolsState {
    pub exclude_text: String,
    pub loaded: bool,
    pub job: Option<Job<String>>,
    pub result: Option<String>,
    pub err: Option<String>,
    pub leads: Option<Vec<Lead>>,
    pub leads_job: Option<Job<Vec<Lead>>>,
    pub leads_err: Option<String>,
    pub with_forwarders: bool,
    pub leads_dirty: bool,
}

impl App {
    pub fn show_cleanup(&mut self, ui: &mut egui::Ui) {
        let mut res = None;
        jobs::poll(&mut self.tools.job, &mut res, &mut self.tools.err);
        if let Some(r) = res {
            self.tools.result = Some(r);
            self.data_changed();
            self.tools.leads_dirty = true;
        }
        if !self.tools.loaded {
            self.tools.loaded = true;
            self.tools.exclude_text = self.settings.exclude_words.join(", ");
        }
        heading(ui, "Clean up");
        muted(ui, "One click tidies everything you have collected. Nothing is deleted; hidden rows can be shown again.");
        ui.add_space(10.0);
        card(ui, "Step 1  Run the clean-up", |ui| {
            ui.label("Merges names that differ only by case or punctuation, hides duplicate shipments from two databases, hides irrelevant rows (your exclude words), re-tags samples and small shipments, and collects contacts and freight forwarders.");
            ui.add_space(8.0);
            let busy = self.tools.job.is_some();
            ui.horizontal(|ui| {
                if ui.add_enabled_ui(!busy, |ui| primary_button(ui, "Run clean-up")).inner.clicked() {
                    let words = self.settings.exclude_words.clone();
                    let s = self.settings.clone();
                    self.tools.job = Some(jobs::spawn(&self.ctx, move |db| {
                        let merged = db.auto_merge_exact()?;
                        let dups = db.mark_duplicates()?;
                        let excl = db.apply_exclusions(&words)?;
                        let changed = db.reapply_sample_rules(&s)?;
                        let (contacts, fwd) = db.extract_contacts_and_forwarders()?;
                        Ok(format!(
                            "{merged} companies merged, {dups} duplicate shipments hidden, {excl} irrelevant rows hidden, {changed} sample tags changed, {contacts} contacts added, {fwd} forwarders tagged."
                        ))
                    }));
                }
                if busy {
                    ui.spinner();
                    ui.label("Working...");
                }
            });
            if let Some(r) = &self.tools.result {
                ui.add_space(6.0);
                ui.colored_label(GOOD, r);
            }
            if let Some(e) = &self.tools.err {
                ui.colored_label(WARN, e);
            }
        });
        ui.add_space(10.0);
        accordion(ui, "Step 2  Exclude words (hide irrelevant products)", true, |ui| {
            muted(ui, "Example: your search 'egg shell' also found shoes and paint. Enter words like: footwear, paint, shoe. Rows containing them are hidden.");
            if ui.add(egui::TextEdit::singleline(&mut self.tools.exclude_text).hint_text("comma separated").desired_width(f32::INFINITY)).changed() {
                self.settings.exclude_words = self.tools.exclude_text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                self.settings.save();
            }
            muted(ui, "Press 'Run clean-up' to apply. Tick 'Show hidden' in Offline search to see hidden rows.");
        });
        ui.add_space(10.0);
        accordion(ui, "How samples and small shipments are decided", false, |ui| {
            ui.label("Sample: a reported amount below the limit, or courier text (SAMPLE, DHL, COURIER, FEDEX), or tagged by you.");
            ui.label("Small shipment: a reported weight below the limit. It is only a tag and still counts in totals.");
            muted(ui, "Change the limits and words in Settings.");
        });
    }

    pub fn show_leads(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.tools.leads_job, &mut self.tools.leads, &mut self.tools.leads_err);
        if (self.tools.leads.is_none() || self.tools.leads_dirty) && self.tools.leads_job.is_none() {
            self.tools.leads_dirty = false;
            let wf = self.tools.with_forwarders;
            self.tools.leads_job = Some(jobs::spawn(&self.ctx, move |db| db.list_leads(wf, 500)));
        }
        heading(ui, "Leads");
        muted(ui, "Companies that have contact details in your data. Run 'Clean up' first to collect them.");
        ui.add_space(8.0);
        let mut open = None;
        let mut export = false;
        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.tools.with_forwarders, "Include freight forwarders").changed() {
                self.tools.leads_dirty = true;
            }
            if ui.button("Export CSV").clicked() {
                export = true;
            }
            if self.tools.leads_job.is_some() {
                ui.spinner();
            }
        });
        if let Some(e) = &self.tools.leads_err {
            ui.colored_label(WARN, e);
        }
        if let Some(list) = &self.tools.leads {
            if list.is_empty() {
                card(ui, "", |ui| muted(ui, "No leads yet. Run 'Clean up' after collecting data; contacts appear only when the database includes them."));
            }
            egui::ScrollArea::vertical().id_salt("leads_scroll").show(ui, |ui| {
                for l in list {
                    card(ui, "", |ui| {
                        ui.horizontal(|ui| {
                            if ui.link(RichText::new(&l.name).strong()).clicked() {
                                open = Some(l.id);
                            }
                            if l.forwarder {
                                ui.label(RichText::new("forwarder").color(WARN).size(12.0));
                            }
                            ui.label(RichText::new(format!("{} shipments", int(l.shipments))).color(MUTED));
                        });
                        ui.label(RichText::new(l.contacts.clone()).size(13.0));
                    });
                    ui.add_space(4.0);
                }
            });
        }
        if export {
            if let (Some(path), Some(list)) = (rfd::FileDialog::new().set_file_name("leads.csv").save_file(), &self.tools.leads) {
                let r = (|| -> anyhow::Result<()> {
                    let mut w = csv::Writer::from_path(path)?;
                    w.write_record(["Company", "Forwarder", "Shipments", "Contacts"])?;
                    for l in list {
                        w.write_record([l.name.clone(), if l.forwarder { "yes".to_string() } else { "no".to_string() }, l.shipments.to_string(), l.contacts.clone()])?;
                    }
                    w.flush()?;
                    Ok(())
                })();
                self.toast(match r { Ok(_) => "Leads exported".to_string(), Err(e) => format!("Export failed: {e}") });
            }
        }
        if let Some(id) = open {
            self.open_company(id);
        }
    }
}
