use super::analysis::{self, Analysis, ShowLabels};
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::*;
use eframe::egui::{self, RichText};

pub struct CompanyDetail {
    pub info: CompanyInfo,
    pub contacts: Vec<Contact>,
    pub name: String,
    pub notes: String,
    pub tags: String,
    pub starred: bool,
}

pub struct CompaniesState {
    pub query: String,
    pub starred_only: bool,
    pub list: Vec<CompanyRow>,
    pub list_dirty: bool,
    pub page: usize,
    pub selected: Option<i64>,
    pub detail_dirty: bool,
    pub detail: Option<CompanyDetail>,
    pub data: Option<Analysis>,
    pub job: Option<Job<Analysis>>,
    pub err: Option<String>,
    pub per_kg: bool,
    pub merge_q: String,
    pub merge_res: Vec<CompanyRow>,
    pub contact_kind: String,
    pub contact_value: String,
}

impl Default for CompaniesState {
    fn default() -> Self {
        CompaniesState {
            query: String::new(),
            starred_only: false,
            list: vec![],
            list_dirty: true,
            page: 0,
            selected: None,
            detail_dirty: false,
            detail: None,
            data: None,
            job: None,
            err: None,
            per_kg: false,
            merge_q: String::new(),
            merge_res: vec![],
            contact_kind: "email".into(),
            contact_value: String::new(),
        }
    }
}

const LIST_PAGE: i64 = 40;

enum Act {
    Select(i64),
    SaveMeta,
    Rename,
    AddContact,
    DelContact(i64),
    MergeInto(i64),
    SampleAll(bool),
    ViewShipments,
    OpenRecord(i64),
    Reload,
}

impl App {
    pub fn show_companies(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.companies.job, &mut self.companies.data, &mut self.companies.err);
        if self.companies.list_dirty {
            self.companies.list_dirty = false;
            let off = self.companies.page as i64 * LIST_PAGE;
            self.companies.list = self
                .db
                .list_companies(&self.companies.query, self.companies.starred_only, LIST_PAGE, off)
                .unwrap_or_default();
        }
        if self.companies.detail_dirty {
            self.companies.detail_dirty = false;
            self.reload_company();
        }

        let mut acts: Vec<Act> = vec![];

        egui::SidePanel::left("companies_list")
            .exact_width(300.0)
            .frame(egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0_f32, BORDER)).inner_margin(10))
            .show_inside(ui, |ui| {
                heading(ui, "Companies");
                let r = ui.add(egui::TextEdit::singleline(&mut self.companies.query).hint_text("search names and aliases").desired_width(f32::INFINITY));
                let mut changed = r.changed();
                changed |= ui.checkbox(&mut self.companies.starred_only, "Starred only").changed();
                if changed {
                    self.companies.page = 0;
                    self.companies.list_dirty = true;
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.companies.page > 0, egui::Button::new("<")).clicked() {
                        self.companies.page -= 1;
                        self.companies.list_dirty = true;
                    }
                    ui.label(format!("Page {}", self.companies.page + 1));
                    if ui.add_enabled(self.companies.list.len() as i64 == LIST_PAGE, egui::Button::new(">")).clicked() {
                        self.companies.page += 1;
                        self.companies.list_dirty = true;
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt("co_list_scroll").show(ui, |ui| {
                    for c in &self.companies.list {
                        let sel = self.companies.selected == Some(c.id);
                        let label = format!("{}{}", if c.starred { "* " } else { "" }, c.name);
                        let resp = ui.add_sized([ui.available_width(), 38.0], egui::SelectableLabel::new(sel, ""));
                        ui.painter().text(
                            resp.rect.left_top() + egui::vec2(6.0, 4.0),
                            egui::Align2::LEFT_TOP,
                            label,
                            egui::FontId::proportional(13.0),
                            TEXT,
                        );
                        ui.painter().text(
                            resp.rect.left_top() + egui::vec2(6.0, 21.0),
                            egui::Align2::LEFT_TOP,
                            format!("{} shipments | {} | {} spelling(s)", int(c.shipments), money(c.amount), c.aliases),
                            egui::FontId::proportional(11.0),
                            MUTED,
                        );
                        if resp.clicked() {
                            acts.push(Act::Select(c.id));
                        }
                    }
                    if self.companies.list.is_empty() {
                        muted(ui, "No companies yet. Collect some data first.");
                    }
                });
            });

        if let Some(d) = &mut self.companies.detail {
            egui::ScrollArea::vertical().id_salt("co_detail_scroll").show(ui, |ui| {
                // header
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut d.name).font(egui::TextStyle::Heading).desired_width(420.0));
                    if ui.button("Rename").clicked() {
                        acts.push(Act::Rename);
                    }
                });
                muted(ui, &format!("Company #{}", d.info.id));
                ui.add_space(6.0);

                ui.columns(2, |c| {
                    card(&mut c[0], "Spellings (aliases) merged into this profile", |ui| {
                        egui::ScrollArea::vertical().id_salt("alias_scroll").max_height(120.0).show(ui, |ui| {
                            for a in &d.info.aliases {
                                ui.label(a);
                            }
                        });
                    });
                    card(&mut c[1], "Notes and tags", |ui| {
                        ui.checkbox(&mut d.starred, "Starred");
                        ui.add(egui::TextEdit::singleline(&mut d.tags).hint_text("tags, comma separated").desired_width(f32::INFINITY));
                        ui.add(egui::TextEdit::multiline(&mut d.notes).hint_text("notes").desired_rows(3).desired_width(f32::INFINITY));
                        if ui.button("Save").clicked() {
                            acts.push(Act::SaveMeta);
                        }
                    });
                });
                ui.add_space(8.0);
                ui.columns(2, |c| {
                    card(&mut c[0], "Contacts", |ui| {
                        if ui.button("Manage people and values").clicked(){self.desk.open(d.info.id);}
                        if ui.button("Review contacts from Detail").clicked(){
                            self.detail_review.set_scope(crate::detail_contacts::Scope::Company(d.info.id));
                            self.page=super::Page::DetailReview;
                        }
                        for ct in &d.contacts {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&ct.kind).color(MUTED));
                                ui.label(&ct.value);
                                if ui.small_button("x").clicked() {
                                    acts.push(Act::DelContact(ct.id));
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("contact_kind")
                                .selected_text(self.companies.contact_kind.clone())
                                .width(80.0)
                                .show_ui(ui, |ui| {
                                    for k in ["email", "phone", "address", "website", "other"] {
                                        ui.selectable_value(&mut self.companies.contact_kind, k.to_string(), k);
                                    }
                                });
                            ui.add(egui::TextEdit::singleline(&mut self.companies.contact_value).desired_width(180.0));
                            if ui.button("Add").clicked() && !self.companies.contact_value.trim().is_empty() {
                                acts.push(Act::AddContact);
                            }
                        });
                    });
                    card(&mut c[1], "Actions", |ui| {
                        if ui.button("View all shipments in Offline search").clicked() {
                            acts.push(Act::ViewShipments);
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Tag all its shipments as samples").clicked() {
                                acts.push(Act::SampleAll(true));
                            }
                            if ui.button("Tag all as normal").clicked() {
                                acts.push(Act::SampleAll(false));
                            }
                        });
                        ui.label("Merge this company into another (can be undone):");
                        let r = ui.add(egui::TextEdit::singleline(&mut self.companies.merge_q).hint_text("search target company").desired_width(f32::INFINITY));
                        if r.changed() {
                            self.companies.merge_res = self.db.list_companies(&self.companies.merge_q, false, 6, 0).unwrap_or_default();
                        }
                        for co in &self.companies.merge_res {
                            if co.id != d.info.id && ui.button(format!("Merge into: {}", co.name)).clicked() {
                                acts.push(Act::MergeInto(co.id));
                            }
                        }
                    });
                });
                ui.add_space(8.0);
                if ui.checkbox(&mut self.companies.per_kg, "Price per kg").changed() {
                    acts.push(Act::Reload);
                }
                if self.companies.job.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Loading profile...");
                    });
                }
                if let Some(e) = &self.companies.err {
                    ui.colored_label(WARN, e);
                }
                if let Some(a) = &self.companies.data {
                    if let Some(id) = analysis::show(ui, a, "company", false, ShowLabels { exp: "Suppliers (exporters selling to it)", imp: "Customers (importers buying from it)" }) {
                        acts.push(Act::OpenRecord(id));
                    }
                }
            });
        } else {
            muted(ui, "Pick a company on the left to see its profile.");
        }

        for a in acts {
            self.apply_company_act(a);
        }
    }

    fn reload_company(&mut self) {
        let Some(id) = self.companies.selected else {
            self.companies.detail = None;
            return;
        };
        match self.db.company_info(id) {
            Ok(info) => {
                self.companies.detail = Some(CompanyDetail {
                    contacts: self.db.list_contacts(id).unwrap_or_default(),
                    name: info.name.clone(),
                    notes: info.notes.clone(),
                    tags: info.tags.clone(),
                    starred: info.starred,
                    info,
                });
                let inc = self.settings.include_samples;
                let per_kg = self.companies.per_kg;
                self.companies.data = None;
                self.companies.job = Some(jobs::spawn(&self.ctx, move |db| analysis::compute_company(db, id, inc, per_kg)));
            }
            Err(_) => {
                // merged away or removed
                self.companies.detail = None;
                self.companies.selected = None;
            }
        }
    }

    fn apply_company_act(&mut self, a: Act) {
        let Some(id) = self.companies.selected else {
            if let Act::Select(i) = a {
                self.companies.selected = Some(i);
                self.companies.detail_dirty = true;
            }
            return;
        };
        match a {
            Act::Select(i) => {
                self.companies.selected = Some(i);
                self.companies.detail_dirty = true;
                self.companies.merge_res.clear();
                self.companies.merge_q.clear();
            }
            Act::SaveMeta => {
                if let Some(d) = &self.companies.detail {
                    let _ = self.db.set_company_meta(id, &d.notes, &d.tags, d.starred);
                }
                self.companies.list_dirty = true;
                self.toast("Saved");
            }
            Act::Rename => {
                if let Some(d) = &self.companies.detail {
                    if !d.name.trim().is_empty() {
                        let _ = self.db.rename_company(id, &d.name);
                    }
                }
                self.companies.list_dirty = true;
                self.companies.detail_dirty = true;
                self.toast("Renamed (the original spellings are kept as aliases)");
            }
            Act::AddContact => {
                let (k, v) = (self.companies.contact_kind.clone(), self.companies.contact_value.clone());
                match self.db.add_contact(id, &k, &v) {
                    Ok(())=>self.companies.contact_value.clear(),
                    Err(e)=>self.toast(e.to_string()),
                }
                if let Some(d) = &mut self.companies.detail {
                    d.contacts = self.db.list_contacts(id).unwrap_or_default();
                }
            }
            Act::DelContact(cid) => {
                let _ = self.db.delete_contact(cid);
                if let Some(d) = &mut self.companies.detail {
                    d.contacts = self.db.list_contacts(id).unwrap_or_default();
                }
            }
            Act::MergeInto(to) => match self.db.merge_companies(id, to) {
                Ok(_) => {
                    self.toast("Merged. You can undo it in 'Merge companies'.");
                    self.companies.selected = Some(to);
                    self.companies.merge_q.clear();
                    self.companies.merge_res.clear();
                    self.data_changed();
                }
                Err(e) => self.toast(format!("Merge failed: {e}")),
            },
            Act::SampleAll(v) => {
                let n = self.db.set_company_sample(id, v).unwrap_or(0);
                self.toast(format!("{} shipments updated", int(n as i64)));
                self.data_changed();
            }
            Act::ViewShipments => {
                self.open_filter(Filter { company_id: Some(id), include_samples: true, ..Default::default() });
            }
            Act::OpenRecord(rid) => self.open_record(rid),
            Act::Reload => self.companies.detail_dirty = true,
        }
    }
}

// ------------------------------------------------------------------ Merge center

pub struct MergesState {
    pub suggestions: Option<Vec<Suggestion>>,
    pub job: Option<Job<Vec<Suggestion>>>,
    pub err: Option<String>,
    pub dirty: bool,
    pub history: Vec<MergeRow>,
    pub qa: String,
    pub qb: String,
    pub ra: Vec<CompanyRow>,
    pub rb: Vec<CompanyRow>,
    pub a: Option<(i64, String)>,
    pub b: Option<(i64, String)>,
}

impl Default for MergesState {
    fn default() -> Self {
        MergesState {
            suggestions: None,
            job: None,
            err: None,
            dirty: true,
            history: vec![],
            qa: String::new(),
            qb: String::new(),
            ra: vec![],
            rb: vec![],
            a: None,
            b: None,
        }
    }
}

impl App {
    pub fn show_merges(&mut self, ui: &mut egui::Ui) {
        jobs::poll(&mut self.merges.job, &mut self.merges.suggestions, &mut self.merges.err);
        if self.merges.dirty && self.merges.job.is_none() {
            self.merges.dirty = false;
            self.merges.history = self.db.list_merges().unwrap_or_default();
            self.merges.job = Some(jobs::spawn(&self.ctx, |db| db.merge_suggestions(200)));
        }

        heading(ui, "Merge companies");
        muted(ui, "Two spellings of one company? Merge them into one profile. Every original spelling stays as an alias and a merge can be undone.");
        ui.add_space(6.0);

        let mut merge_all = false;
    let mut do_merge: Option<(i64, i64)> = None;
        let mut dismiss: Option<(i64, i64)> = None;
        let mut undo: Option<i64> = None;
        let mut open: Option<i64> = None;

        egui::ScrollArea::vertical().id_salt("merge_scroll").show(ui, |ui| {
            card(ui, "Merge two companies yourself", |ui| {
                ui.columns(2, |c| {
                    for (side, ui) in c.iter_mut().enumerate() {
                        let (q, sel, res) = if side == 0 {
                            (&mut self.merges.qa, &self.merges.a, &mut self.merges.ra)
                        } else {
                            (&mut self.merges.qb, &self.merges.b, &mut self.merges.rb)
                        };
                        ui.label(RichText::new(if side == 0 { "Keep this one (master)" } else { "Merge this one into it" }).strong());
                        if let Some((_, n)) = sel {
                            ui.label(RichText::new(n.as_str()).color(ACCENT));
                        }
                        let r = ui.add(egui::TextEdit::singleline(q).hint_text("search by name").desired_width(f32::INFINITY));
                        if r.changed() {
                            *res = self.db.list_companies(q, false, 6, 0).unwrap_or_default();
                        }
                        for co in res.iter() {
                            if ui.button(format!("{}  ({} shipments)", co.name, int(co.shipments))).clicked() {
                                if side == 0 {
                                    self.merges.a = Some((co.id, co.name.clone()));
                                } else {
                                    self.merges.b = Some((co.id, co.name.clone()));
                                }
                            }
                        }
                    }
                });
                if let (Some((a, _)), Some((b, _))) = (&self.merges.a, &self.merges.b) {
                    if ui.button("Merge").clicked() && a != b {
                        do_merge = Some((*b, *a));
                    }
                }
            });
            ui.add_space(8.0);
            card(ui, "Suggested duplicates (you confirm each one)", |ui| {
                if self.merges.job.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Looking for likely duplicates...");
                    });
                }
                if let Some(e) = &self.merges.err {
                    ui.colored_label(WARN, e);
                }
                match &self.merges.suggestions {
                    Some(list) if list.is_empty() => muted(ui, "No suggestions right now."),
                    Some(list) => {
                        let cid = egui::Id::new("confirm_all_merge");
                        let asking = ui.ctx().memory(|m| m.data.get_temp::<bool>(cid)).unwrap_or(false);
                        ui.horizontal(|ui| {
                            if !asking {
                                if ui.button(format!("Confirm all ({})", list.len())).clicked() {
                                    ui.ctx().memory_mut(|m| m.data.insert_temp(cid, true));
                                }
                            } else {
                                ui.label(format!("Merge all {} pairs? Each merge can be undone in the history below.", list.len()));
                                if ui.button("Yes, merge all").clicked() {
                                    merge_all = true;
                                    ui.ctx().memory_mut(|m| m.data.insert_temp(cid, false));
                                }
                                if ui.button("Cancel").clicked() {
                                    ui.ctx().memory_mut(|m| m.data.insert_temp(cid, false));
                                }
                            }
                        });
                        for s in list {
                            ui.group(|ui| {
                                ui.horizontal(|ui| {
                                    if ui.link(&s.a_name).clicked() {
                                        open = Some(s.a);
                                    }
                                    ui.label("  vs  ");
                                    if ui.link(&s.b_name).clicked() {
                                        open = Some(s.b);
                                    }
                                });
                                muted(ui, &s.reason);
                                ui.horizontal(|ui| {
                                    if ui.small_button(format!("Keep \"{}\"", short(&s.a_name))).clicked() {
                                        do_merge = Some((s.b, s.a));
                                    }
                                    if ui.small_button(format!("Keep \"{}\"", short(&s.b_name))).clicked() {
                                        do_merge = Some((s.a, s.b));
                                    }
                                    if ui.small_button("Not the same").clicked() {
                                        dismiss = Some((s.a, s.b));
                                    }
                                });
                            });
                        }
                    }
                    None => {}
                }
            });
            ui.add_space(8.0);
            card(ui, "Merge history", |ui| {
                if self.merges.history.is_empty() {
                    muted(ui, "No merges yet.");
                }
                for m in &self.merges.history {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}  \"{}\" into \"{}\"", m.at, m.from_name, m.to_name));
                        if m.undone {
                            muted(ui, "(undone)");
                        } else if ui.small_button("Undo").clicked() {
                            undo = Some(m.id);
                        }
                    });
                }
            });
        });

        if merge_all {
            let pairs: Vec<(i64, i64)> = self.merges.suggestions.as_ref().map(|l| l.iter().map(|s| (s.b, s.a)).collect()).unwrap_or_default();
            let mut ok = 0;
            for (from, to) in pairs { if self.db.merge_companies(from, to).is_ok() { ok += 1; } }
            self.toast(format!("{ok} pairs merged"));
            self.merges.dirty = true;
            self.data_changed();
        }
        if let Some((from, to)) = do_merge {
            match self.db.merge_companies(from, to) {
                Ok(_) => {
                    self.toast("Merged");
                    self.merges.a = None;
                    self.merges.b = None;
                    self.merges.qa.clear();
                    self.merges.qb.clear();
                    self.merges.ra.clear();
                    self.merges.rb.clear();
                    self.data_changed();
                }
                Err(e) => self.toast(format!("Merge failed: {e}")),
            }
        }
        if let Some((a, b)) = dismiss {
            let _ = self.db.dismiss_suggestion(a, b);
            if let Some(list) = &mut self.merges.suggestions {
                list.retain(|s| !(s.a == a && s.b == b));
            }
            self.dash.dirty = true;
        }
        if let Some(id) = undo {
            match self.db.undo_merge(id) {
                Ok(_) => {
                    self.toast("Merge undone");
                    self.data_changed();
                }
                Err(e) => self.toast(format!("Undo failed: {e}")),
            }
        }
        if let Some(id) = open {
            self.open_company(id);
        }
    }
}

fn short(s: &str) -> String {
    if s.chars().count() > 28 {
        format!("{}...", s.chars().take(28).collect::<String>())
    } else {
        s.to_string()
    }
}
