//! CRM: today's follow-ups, leads, statuses, quick actions and timeline (V3).
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::{CrmData, STATUSES};
use eframe::egui::{self, RichText};
use egui_phosphor::regular as ic;

#[derive(Default)]
pub struct CrmState {
    pub data: Option<CrmData>,
    pub job: Option<Job<CrmData>>,
    pub act: Option<Job<()>>,
    pub err: Option<String>,
    pub sel: Option<i64>,
    pub dirty: bool,
    pub loaded: bool,
}

pub enum Act { Add(i64), Status(i64, String), Quick(i64, &'static str, i64), Done(i64) }

impl App {
    pub fn crm_do(&mut self, a: Act) {
        self.crm.act = Some(jobs::spawn(&self.ctx, move |db| {
            match a {
                Act::Add(id) => db.add_to_crm(id)?,
                Act::Status(id, s) => db.set_status(id, &s)?,
                Act::Quick(id, k, d) => db.quick_action(id, k, d)?,
                Act::Done(t) => db.finish_task(t)?,
            }
            Ok(())
        }));
    }

    pub fn show_crm(&mut self, ui: &mut egui::Ui) {
        let mut dummy = None;
        if !jobs::poll(&mut self.crm.act, &mut dummy, &mut self.crm.err) && dummy.is_some() { self.crm.dirty = true; self.opps.dirty = true; }
        jobs::poll(&mut self.crm.job, &mut self.crm.data, &mut self.crm.err);
        if (!self.crm.loaded || self.crm.dirty) && self.crm.job.is_none() && self.crm.act.is_none() {
            self.crm.loaded = true;
            self.crm.dirty = false;
            let sel = self.crm.sel;
            self.crm.job = Some(jobs::spawn(&self.ctx, move |db| db.crm_data(sel)));
        }
        heading(ui, "CRM");
        muted(ui, "Start from Opportunities: press the + button on a buyer. Actions record the date automatically.");
        if let Some(e) = &self.crm.err { ui.colored_label(WARN, e); }
        let mut acts: Vec<Act> = Vec::new();
        let mut open = None;
        let mut select = None;
        if let Some(d) = &self.crm.data {
            card(ui, "Today", |ui| {
                if d.today.is_empty() && d.not_contacted.is_empty() { muted(ui, "Nothing due. Add buyers from Opportunities."); }
                for t in &d.today {
                    ui.horizontal(|ui| {
                        let col = if t.overdue { WARN } else { GOOD };
                        ui.label(RichText::new(if t.overdue { "Overdue" } else { "Due today" }).color(col));
                        if ui.link(RichText::new(&t.name).strong()).clicked() { select = Some(t.company_id); }
                        ui.label(RichText::new(format!("{}  {}", t.due, t.note)).color(MUTED).size(13.0));
                        if icon_button(ui, ic::CHECK, "Mark done", "Closes this follow-up without scheduling another.", true).clicked() { acts.push(Act::Done(t.task_id)); }
                    });
                }
                for (id, n) in &d.not_contacted {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Not contacted").color(MUTED));
                        if ui.link(n).clicked() { select = Some(*id); }
                    });
                }
            });
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt("crm_scroll").show(ui, |ui| {
                for l in &d.leads {
                    let is_sel = self.crm.sel == Some(l.id);
                    card(ui, "", |ui| {
                        ui.horizontal(|ui| {
                            if ui.link(RichText::new(&l.name).strong()).clicked() { select = Some(l.id); }
                            egui::ComboBox::from_id_salt(("st", l.id)).selected_text(&l.status).show_ui(ui, |ui| {
                                for s in STATUSES { if ui.selectable_label(l.status == *s, *s).clicked() { acts.push(Act::Status(l.id, s.to_string())); } }
                            });
                            if !l.next_due.is_empty() { ui.label(RichText::new(format!("follow-up {}", l.next_due)).color(MUTED).size(13.0)); }
                        });
                        if is_sel {
                            ui.horizontal(|ui| {
                                for (icon, label, kind) in [(ic::PHONE, "Called buyer", "Called"), (ic::ENVELOPE_SIMPLE, "Sent email", "Sent email"), (ic::ARROW_BEND_UP_LEFT, "Received reply", "Received reply"), (ic::FILE_TEXT, "Sent quotation", "Sent quotation"), (ic::USERS, "Meeting completed", "Meeting")] {
                                    if icon_button(ui, icon, label, "Records it now and sets a follow-up in 3 days.", true).clicked() { acts.push(Act::Quick(l.id, kind, 3)); }
                                }
                                ui.separator();
                                for (label, d) in [("Follow up tomorrow", 1), ("Follow up in 3 days", 3), ("Follow up next week", 7)] {
                                    if icon_button(ui, ic::CALENDAR_PLUS, label, "Replaces the open follow-up.", true).clicked() { acts.push(Act::Quick(l.id, "Follow-up set", d)); }
                                }
                                if ui.button("Open profile").clicked() { open = Some(l.id); }
                            });
                            if let Some(p) = &d.profile {
                                accordion(ui, "Buyer intelligence", true, |ui| {
                                    ui.label(format!("{} shipments  |  first {}  |  last {}", int(p.shipments), p.first, p.last));
                                    ui.label(format!("Total {}  |  value {}  |  average shipment {}", weight(p.kg), money(p.value), if p.avg_kg > 0.0 { weight(p.avg_kg) } else { "n/a".into() }));
                                    if p.median_pkg > 0.0 {
                                        let rel = if p.market_pkg > 0.0 { format!("  ({:+.0}% vs market median {})", (p.median_pkg / p.market_pkg - 1.0) * 100.0, price(p.market_pkg)) } else { String::new() };
                                        ui.label(format!("Median price paid {} per kg{}", price(p.median_pkg), rel));
                                    }
                                    if !p.hs.is_empty() { ui.label(format!("HS groups: {}", p.hs.iter().map(|(h, n)| format!("{h} ({n})")).collect::<Vec<_>>().join(", "))); }
                                    if !p.ports.is_empty() { ui.label(format!("Ports: {}", p.ports.iter().map(|(h, n)| format!("{h} ({n})")).collect::<Vec<_>>().join(", "))); }
                                    ui.label(RichText::new("Suppliers").strong());
                                    for s in &p.suppliers {
                                        ui.label(RichText::new(format!("{}  {}  |  {} shipments  |  {}  |  last {}", s.name, s.country, s.shipments, s.status, s.last)).size(13.0).color(MUTED));
                                    }
                                });
                            }
                            for (at, kind, text) in &d.timeline {
                                ui.label(RichText::new(format!("{at}   {kind}   {text}")).size(13.0).color(MUTED));
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        }
        if let Some(id) = select { self.crm.sel = Some(id); self.crm.dirty = true; }
        if let Some(id) = open { self.open_company(id); }
        for a in acts { self.crm_do(a); break; }
    }
}
