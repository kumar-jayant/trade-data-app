//! CRM: today's follow-ups, leads, statuses, quick actions and timeline (V3).
use super::jobs::{self, Job};
use super::widgets::*;
use super::{theme::*, App};
use crate::db::{CrmData, STATUSES};
use crate::gmail::{GCmd, GEvent};
use eframe::egui::{self, RichText};
use std::sync::mpsc::{Receiver, Sender};
use egui_phosphor::regular as ic;

#[derive(Default)]
pub struct CrmState {
    pub stage: String,
    pub date: String,
    pub note: String,
    pub quote: String,
    pub signals: String,
    pub data: Option<CrmData>,
    pub job: Option<Job<CrmData>>,
    pub act: Option<Job<()>>,
    pub err: Option<String>,
    pub sel: Option<i64>,
    pub dirty: bool,
    pub loaded: bool,
    pub np: crate::db::Person,
    pub gmail: Option<GSession>,
    pub tmpl: usize,
    pub recipient: String,
}

pub struct GSession {
    pub rx: Receiver<GEvent>,
    pub tx: Sender<GCmd>,
    pub company: i64,
    pub name: String,
    pub status: String,
    pub preview: Option<(String, String, String)>,
    pub finished: bool,
}

pub enum Act { Schedule(i64,String,String), Quote(i64,String), AddPerson(i64, crate::db::Person), DelPerson(i64), Email(i64), Add(i64), Status(i64, String), Quick(i64, &'static str, i64), Done(i64) }

impl App {
    pub fn crm_do(&mut self, a: Act) {
        self.crm.act = Some(jobs::spawn(&self.ctx, move |db| {
            match a {
                Act::Schedule(id,due,note) => db.schedule(id,&due,&note)?,
                Act::Quote(id,text) => db.log_activity(id,"Quotation",&text)?,
                Act::Add(id) => db.add_to_crm(id)?,
                Act::Status(id, s) => db.set_status(id, &s)?,
                Act::Quick(id, k, d) => db.quick_action(id, k, d)?,
                Act::Done(t) => db.finish_task(t)?,
                Act::AddPerson(c,p) => db.save_person(c,&p)?,
                Act::DelPerson(i) => db.delete_person(i)?,
                Act::Email(c) => db.quick_action(c, "Email opened in mail app", 3)?,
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
            self.crm.signals = sel.map(|id|format!("{}   {}",self.db.signals(id).unwrap_or_default(),crate::detail::buyer(&self.db.conn,id).unwrap_or_default())).unwrap_or_default();
            self.crm.job = Some(jobs::spawn(&self.ctx, move |db| db.crm_data(sel)));
        }
        let mut finished_sent: Option<i64> = None;
        if let Some(g) = &mut self.crm.gmail {
            while let Ok(e) = g.rx.try_recv() {
                match e {
                    GEvent::Log(m) => g.status = m,
                    GEvent::NeedSignIn => g.status = "Sign in to Gmail in the browser window. I will continue automatically.".into(),
                    GEvent::Ready { to, subject, body } => { g.status = "Draft is ready in Gmail. Check it, then approve here.".into(); g.preview = Some((to, subject, body)); }
                    GEvent::Sent => { g.status = "Sent after your approval.".into(); g.finished = true; finished_sent = Some(g.company); }
                    GEvent::Drafted => { g.status = "Saved as a Gmail draft. Nothing was sent.".into(); g.finished = true; }
                    GEvent::Cancelled => { g.status = "Cancelled. Nothing was sent.".into(); g.finished = true; }
                    GEvent::Failed(m) => { g.status = format!("Failed: {m}. You can use 'Compose email' (mail app) instead."); g.finished = true; }
                }
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        if let Some(c) = finished_sent { self.crm_do(Act::Quick(c, "Email sent via Gmail", 3)); }
        heading(ui, "CRM");
        if ui.button("Export Leads").clicked(){self.export_directory(true,&[]);}
        muted(ui, "Start from Opportunities: press the + button on a buyer. Actions record the date automatically.");
        if let Some(e) = &self.crm.err { ui.colored_label(WARN, e); }
        let mut acts: Vec<Act> = Vec::new();
        let mut gcmd: Option<GCmd> = None;
        let mut start_gmail: Option<(i64, String, String, String, String)> = None;
        let mut close_panel = false;
        if let Some(g) = &self.crm.gmail {
            card(ui, &format!("Gmail draft for {}", g.name), |ui| {
                ui.label(&g.status);
                if let Some((to, subject, body)) = &g.preview {
                    ui.label(RichText::new(format!("To: {to}")).strong());
                    ui.label(RichText::new(format!("Subject: {subject}")).strong());
                    egui::ScrollArea::vertical().max_height(140.0).id_salt("gbody").show(ui, |ui| { ui.label(body); });
                }
                ui.horizontal(|ui| {
                    if !g.finished && g.preview.is_some() {
                        if primary_button(ui, "Approve and send").clicked() { gcmd = Some(GCmd::Send); }
                        if ui.button("Save as draft only").clicked() { gcmd = Some(GCmd::SaveDraft); }
                    }
                    if !g.finished && ui.button("Cancel").clicked() { gcmd = Some(GCmd::Cancel); }
                    if g.finished && ui.button("Close").clicked() { close_panel = true; }
                });
            });
            ui.add_space(8.0);
        }
        let mut open = None;
        let mut select = None;
        if let Some(d) = &self.crm.data {
            ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut self.crm.stage,String::new(),format!("All ({})",d.leads.len()));
                for status in STATUSES {
                    let count=d.leads.iter().filter(|l| l.status==*status).count();
                    if count>0 { ui.selectable_value(&mut self.crm.stage,status.to_string(),format!("{status} ({count})")); }
                }
            });
            ui.collapsing("Follow-up calendar",|ui|{
                let mut due:Vec<_>=d.leads.iter().filter(|l|!l.next_due.is_empty()).collect();
                due.sort_by_key(|l|&l.next_due);
                for l in due { if ui.link(format!("{}   {}",l.next_due,l.name)).clicked() { select=Some(l.id); } }
            });
            egui::ScrollArea::vertical().max_height(124.0).id_salt("due_today").show(ui,|ui|{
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
            });
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt("crm_scroll").show(ui, |ui| {
                for l in &d.leads {
                    if !self.crm.stage.is_empty() && l.status!=self.crm.stage { continue; }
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
                                if ui.button("All contacts").clicked(){self.desk.open(l.id);}
                                if ui.button("Open profile").clicked() { open = Some(l.id); }
                            });
                            ui.label(&self.crm.signals);
                            ui.horizontal_wrapped(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.crm.date).desired_width(110.0).hint_text("YYYY-MM-DD"));
                                ui.add(egui::TextEdit::singleline(&mut self.crm.note).hint_text("Follow-up note"));
                                if ui.button("Schedule").clicked() { acts.push(Act::Schedule(l.id,self.crm.date.clone(),self.crm.note.clone())); }
                            });
                            ui.horizontal_wrapped(|ui|{
                                ui.add(egui::TextEdit::singleline(&mut self.crm.quote).hint_text("Quote reference, currency, price, terms and expiry").desired_width(380.0));
                                if ui.add_enabled(!self.crm.quote.trim().is_empty(),egui::Button::new("Record quote")).clicked() {
                                    acts.push(Act::Quote(l.id,std::mem::take(&mut self.crm.quote)));
                                }
                            });
                            accordion(ui, "People and email", true, |ui| {
                                for p in &d.people {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&p.name).strong());
                                        ui.label(RichText::new(format!("{}  {}  {}", p.role, p.email, p.phone)).color(MUTED).size(13.0));
                                        let phone:String=p.phone.chars().filter(char::is_ascii_digit).collect();
                                        if !phone.is_empty() {
                                            ui.hyperlink_to("Call", format!("tel:+{phone}"));
                                            ui.hyperlink_to("WhatsApp", format!("https://wa.me/{phone}"));
                                        }
                                        if !p.email.is_empty() { ui.hyperlink_to("Email",format!("mailto:{}",crate::db::pct_encode(&p.email))); }
                                        if ui.button("Edit").clicked() { self.crm.np=p.clone(); }
                                        if icon_button(ui, ic::TRASH, "Delete contact", "Removes this person from the company.", true).clicked() { acts.push(Act::DelPerson(p.id)); }
                                    });
                                }
                                ui.horizontal(|ui| {
                                    ui.add(egui::TextEdit::singleline(&mut self.crm.np.name).hint_text("Name").desired_width(120.0));
                                    ui.add(egui::TextEdit::singleline(&mut self.crm.np.role).hint_text("Role").desired_width(100.0));
                                    ui.add(egui::TextEdit::singleline(&mut self.crm.np.email).hint_text("Email").desired_width(170.0));
                                    ui.add(egui::TextEdit::singleline(&mut self.crm.np.phone).hint_text("Phone").desired_width(110.0));
                                    if icon_button(ui, ic::USER_PLUS, if self.crm.np.id>0 {"Save contact"} else {"Add contact person"}, "Saves this person under the company.", !self.crm.np.name.trim().is_empty()).clicked() {
                                        acts.push(Act::AddPerson(l.id, std::mem::take(&mut self.crm.np)));
                                    }
                                });
                                if let Some(t) = d.templates.get(self.crm.tmpl.min(d.templates.len().saturating_sub(1))) {
                                    ui.horizontal(|ui| {
                                        egui::ComboBox::from_id_salt("tmpl").selected_text(&t.name).show_ui(ui, |ui| {
                                            for (i, x) in d.templates.iter().enumerate() { if ui.selectable_label(self.crm.tmpl == i, &x.name).clicked() { self.crm.tmpl = i; } }
                                        });
                                        let recipients=crate::contacts::all(&self.db.conn,l.id).unwrap_or_default().into_iter()
                                            .filter(|v|v.status=="approved" && v.kind=="email")
                                            .map(|v|crate::db::Person{email:v.value,name:d.people.iter().find(|p|p.id==v.person).map(|p|p.name.clone()).unwrap_or_default(),..Default::default()}).collect::<Vec<_>>();
                                        if !recipients.iter().any(|p|p.email==self.crm.recipient){
                                            self.crm.recipient=recipients.first().map(|p|p.email.clone()).unwrap_or_default();
                                        }
                                        egui::ComboBox::from_id_salt(("recipient",l.id)).selected_text(&self.crm.recipient).show_ui(ui,|ui|{
                                            for p in &recipients{ui.selectable_value(&mut self.crm.recipient,p.email.clone(),format!("{} {}",p.name,p.email));}
                                        });
                                        let who=recipients.iter().find(|p|p.email==self.crm.recipient);
                                        let tip = if who.is_some() { "Opens a pre-filled email in your mail app. You review and press Send there. The app logs it and sets a 3-day follow-up." } else { "Add a contact person with an email first." };
                                        if icon_button(ui, ic::ENVELOPE, "Draft in Gmail", "Opens Gmail in the app's browser window and fills the email. You sign in yourself. Nothing is sent until you press Approve and send here.", who.is_some() && self.crm.gmail.as_ref().map(|g| g.finished).unwrap_or(true)).clicked() {
                                            if let Some(w) = who {
                                                let (su, bo) = crate::db::fill_template(t, &l.name, &w.name);
                                                start_gmail = Some((l.id, l.name.clone(), w.email.clone(), su, bo));
                                            }
                                        }
                                        if icon_button(ui, ic::PAPER_PLANE_TILT, "Compose email", tip, who.is_some()).clicked() {
                                            if let Some(w) = who {
                                                let url = crate::db::mailto(t, &l.name, &w.name, &w.email);
                                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                                acts.push(Act::Email(l.id));
                                            }
                                        }
                                    });
                                }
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
        if let Some(cmd) = gcmd { if let Some(g) = &self.crm.gmail { let _ = g.tx.send(cmd); } }
        if close_panel { self.crm.gmail = None; }
        if let Some((company, name, to, su, bo)) = start_gmail {
            let (etx, erx) = std::sync::mpsc::channel();
            let (ctx_tx, crx) = std::sync::mpsc::channel();
            let rc = self.ctx.clone();
            crate::gmail::start(to, su, bo, self.settings.clone(), etx, crx, std::sync::Arc::new(move || rc.request_repaint()));
            self.crm.gmail = Some(GSession { rx: erx, tx: ctx_tx, company, name, status: "Opening Gmail...".into(), preview: None, finished: false });
        }
        if let Some(id) = select.filter(|_| self.crm.job.is_none()) {
            self.crm.np=Default::default();
            self.crm.quote.clear(); self.crm.note.clear(); self.crm.date.clear(); self.crm.stage.clear();
            self.crm.data=None;
            self.crm.np=Default::default();self.crm.recipient.clear();self.crm.sel = Some(id); self.crm.dirty = true; }
        if let Some(id) = open { self.open_company(id); }
        for a in acts { self.crm_do(a); break; }
    }
}
