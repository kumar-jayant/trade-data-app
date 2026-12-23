//! Clean-up and Leads screens (V2).
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::{Change, Lead};
use egui_phosphor::regular as ic;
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
    pub plan_job: Option<Job<(String, Vec<Change>)>>,
    pub pending: Option<(String, Vec<Change>)>,
    pub prods: Vec<crate::db::Product>,
    pub prods_loaded: bool,
    pub np: crate::db::Product,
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
        let mut planned = None;
        jobs::poll(&mut self.tools.plan_job, &mut planned, &mut self.tools.err);
        if planned.is_some() {
            self.tools.pending = planned;
        }
        if !self.tools.loaded {
            self.tools.loaded = true;
            self.tools.exclude_text = self.settings.exclude_words.join(", ");
        }
        heading(ui, "Clean up");
        if ui.button("Review contacts from shipment Detail").clicked(){self.page=super::Page::DetailReview;}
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
                        let start=std::time::Instant::now();
                        crate::logging::event("cleanup","run_all_started",true,None,None);
                        let result=(||{
                        for action in ["units","price_kg","incoterm"] {
                            let plan=db.plan_action(action)?;
                            let changed=if plan.is_empty(){0}else{db.apply_action(action,&plan)?};
                            crate::logging::event("cleanup",action,true,Some(changed),None);
                        }
                        db.assign_products()?;
                        let merged = db.auto_merge_exact()?;
                        let dups = db.mark_duplicates()?;
                        let excl = db.apply_exclusions(&words)?;
                        let changed = db.reapply_sample_rules(&s)?;
                        let (contacts, fwd) = db.extract_contacts_and_forwarders()?;
                        for (action,count) in [("merge",merged),("dups",dups),("hide",excl),("samples",changed),("contacts",contacts),("forwarders",fwd)] {
                            crate::logging::event("cleanup",action,true,Some(count),None);
                        }
                        Ok(format!(
                            "{merged} companies merged, {dups} duplicate shipments hidden, {excl} irrelevant rows hidden, {changed} sample tags changed, {contacts} contacts added, {fwd} forwarders tagged."
                        ))
                        })();
                        crate::logging::timed_event("cleanup","run_all_completed",result.is_ok(),None,Some(start.elapsed()),None);
                        result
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
        ui.horizontal_wrapped(|ui| {
            let ready = self.tools.job.is_none() && self.tools.plan_job.is_none();
            if ui.add_enabled(ready,egui::Button::new("Check direction and duplicates")).clicked() {
                self.tools.job=Some(jobs::spawn(&self.ctx,|db|db.audit()));
            }
            if ui.add_enabled(ready,egui::Button::new("Preview hiding exact repeats")).clicked() {
                self.tools.plan_job=Some(jobs::spawn(&self.ctx,|db|Ok(("Hide exact repeats".into(),db.review_repeats()?))));
            }
        });
        self.tidy_toolbar(ui);
        ui.add_space(10.0);
        self.product_groups(ui);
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

const GROUPS: &[(&str, &[(&str, &str, &str, &str, bool)])] = &[
    // (action id, icon, label, description, needs preview)
    ("Names", &[
        ("merge", ic::GIT_MERGE, "Merge name variants", "Joins names that differ only by quotes, case, spaces or LLC/LTD endings.", false),
        ("unknown", ic::QUESTION, "Group unknown names", "Puts N/A importers and exporters into one Unknown group left out of rankings.", false),
    ]),
    ("Product", &[
        ("hide", ic::FUNNEL, "Hide irrelevant", "Hides rows containing your exclude words (Step 2 below).", false),
    ]),
    ("Quantity", &[
        ("units", ic::SCALES, "Normalise units", "Converts weights in kg, MT, g or lb into kilograms.", true),
        ("price_kg", ic::CURRENCY_DOLLAR, "Fill price per kg", "Calculates amount divided by kg where both are reported.", true),
    ]),
    ("Quality", &[
        ("dups", ic::COPY, "Hide duplicates", "Hides identical shipments that came from overlapping databases.", false),
        ("samples", ic::FLASK, "Mark samples and small shipments", "Applies the amount, weight and courier-word rules from Settings.", false),
        ("incoterm", ic::TAG, "Fill Incoterm", "Reads CIF, FOB, FCA and similar codes; others stay N/A.", true),
        ("outliers", ic::WARNING, "Flag price outliers", "Marks prices more than 3 times above or below the median for the same HS group.", true),
    ]),
    ("Leads", &[
        ("contacts", ic::ADDRESS_BOOK, "Pull contacts and forwarders", "Copies contact text from the data and tags freight forwarders.", false),
    ]),
];

impl App {
    fn tidy_toolbar(&mut self, ui: &mut egui::Ui) {
        let mut clicked: Option<(&'static str, bool)> = None;
        let mut undo = false;
        let (mut apply, mut cancel) = (false, false);
        let pend_info = self.tools.pending.as_ref().map(|(n, c)| (n.clone(), c.len()));
        let busy = self.tools.job.is_some() || self.tools.plan_job.is_some();
        card(ui, "Tidy actions (do them one by one, left to right)", |ui| {
            ui.horizontal_wrapped(|ui| {
                for (group, items) in GROUPS {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(*group).small().weak());
                        ui.horizontal(|ui| {
                            for (id, icon, label, desc, plan) in items.iter() {
                                if icon_button(ui, icon, label, desc, !busy).clicked() {
                                    clicked = Some((id, *plan));
                                }
                            }
                        });
                    });
                    ui.add_space(14.0);
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new("Safety").small().weak());
                    if icon_button(ui, ic::ARROW_COUNTER_CLOCKWISE, "Undo last action", "Reverses the most recent Quantity or Quality action.", !busy).clicked() {
                        undo = true;
                    }
                });
            });
            if let Some((name, n)) = &pend_info {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(format!("'{name}': {n} rows will change."));
                    if ui.button("Apply").clicked() { apply = true; }
                    if ui.button("Cancel").clicked() { cancel = true; }
                });
            }
        });
        if apply {
            if let Some((n, c)) = self.tools.pending.take() {
                self.tools.job = Some(jobs::spawn(&self.ctx, move |db| {
                    let start=std::time::Instant::now();
                    let result=db.apply_action(&n,&c);
                    crate::logging::timed_event("cleanup","preview_applied",result.is_ok(),
                        result.as_ref().ok().copied(),Some(start.elapsed()),None);
                    let k=result?;
                    Ok(format!("{n}: {k} rows updated. Use Undo to reverse."))
                }));
            }
        }
        if cancel {
            self.tools.pending = None;
            crate::logging::event("cleanup","preview_cancelled",true,None,None);
        }
        if undo {
            self.tools.job = Some(jobs::spawn(&self.ctx, |db| {
                let start=std::time::Instant::now();
                let result=db.undo_last_action();
                crate::logging::timed_event("cleanup","undo",result.is_ok(),None,Some(start.elapsed()),None);
                Ok(match result? { Some(n) => format!("Undone: {n}."), None => "Nothing to undo.".into() })
            }));
        }
        if let Some((id, plan)) = clicked {
            self.tools.pending = None;
            self.tools.result = None;
            if plan {
                self.tools.plan_job = Some(jobs::spawn(&self.ctx, move |db| {
                    let start=std::time::Instant::now();
                    let result=db.plan_action(id);
                    crate::logging::timed_event("cleanup","preview_ready",result.is_ok(),result.as_ref().ok().map(Vec::len),Some(start.elapsed()),None);
                    Ok((id.to_string(),result?))
                }));
            } else {
                let words = self.settings.exclude_words.clone();
                let s = self.settings.clone();
                self.tools.job = Some(jobs::spawn(&self.ctx, move |db| {
                    let start=std::time::Instant::now();
                    let result=(||Ok(match id {
                        "merge" => format!("{} companies merged.", db.auto_merge_exact()?),
                        "unknown" => format!("{} unknown-name groups marked.", db.mark_unknown_companies()?),
                        "hide" => format!("{} irrelevant rows hidden.", db.apply_exclusions(&words)?),
                        "dups" => format!("{} duplicate shipments hidden.", db.mark_duplicates()?),
                        "samples" => format!("{} sample tags changed.", db.reapply_sample_rules(&s)?),
                        _ => { let (c, f) = db.extract_contacts_and_forwarders()?; format!("{c} contacts added, {f} forwarders tagged.") }
                    }))();
                    crate::logging::timed_event("cleanup",id,result.is_ok(),None,Some(start.elapsed()),None);
                    result
                }));
            }
        }
    }
}

impl App {
    fn product_groups(&mut self, ui: &mut egui::Ui) {
        if !self.tools.prods_loaded {
            self.tools.prods_loaded = true;
            self.tools.prods = self.db.list_products().unwrap_or_default();
        }
        let mut save = false;
        let mut del = None;
        let mut assign = false;
        accordion(ui, "Product groups (one product = HS codes + words)", true, |ui| {
            muted(ui, "Example: Citric acid, HS 2918, words CITRIC, exclude SHOE. Then press 'Assign'. Opportunities and prices can then be filtered per product.");
            for p in &self.tools.prods {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&p.name).strong());
                    ui.label(RichText::new(format!("HS {}  |  words {}  |  exclude {}", p.hs_prefixes, p.include_words, p.exclude_words)).color(MUTED).size(13.0));
                    if icon_button(ui, ic::TRASH, "Delete group", "Removes the group and untags its rows. Shipments are kept.", true).clicked() { del = Some(p.id); }
                });
            }
            ui.add_space(6.0);
            egui::Grid::new("np_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Name"); ui.text_edit_singleline(&mut self.tools.np.name); ui.end_row();
                ui.label("HS codes starting with"); ui.text_edit_singleline(&mut self.tools.np.hs_prefixes); ui.end_row();
                ui.label("Words (any)"); ui.text_edit_singleline(&mut self.tools.np.include_words); ui.end_row();
                ui.label("Exclude words"); ui.text_edit_singleline(&mut self.tools.np.exclude_words); ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.tools.np.name.trim().is_empty(), egui::Button::new("Save group")).clicked() { save = true; }
                if icon_button(ui, ic::TAG, "Assign products", "Tags every shipment with the first group it matches.", self.tools.job.is_none()).clicked() { assign = true; }
            });
        });
        if save {
            let _ = self.db.save_product(&self.tools.np);
            self.tools.np = Default::default();
            self.tools.prods = self.db.list_products().unwrap_or_default();
        }
        if let Some(id) = del {
            let _ = self.db.delete_product(id);
            self.tools.prods = self.db.list_products().unwrap_or_default();
            self.data_changed();
        }
        if assign {
            self.tools.job = Some(jobs::spawn(&self.ctx, |db| Ok(format!("{} shipments tagged with a product group.", db.assign_products()?))));
        }
    }
}
