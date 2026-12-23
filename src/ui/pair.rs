use super::{App,widgets::*};
use crate::sync::{Conflict,Session};
use eframe::egui;
use std::time::{Duration,Instant};

type Reply = (Session,anyhow::Result<Vec<Conflict>>);
#[derive(Default)]
pub struct Pair {
    session:Session,
    active:bool,
    consent:bool,
    next:Option<Instant>,
    last:String,
    message:String,
    worker:Option<std::sync::mpsc::Receiver<Reply>>,
    conflicts:Vec<Conflict>,
}

impl App {
    pub fn poll_pair(&mut self) {
        if !self.pair.active {return;}
        self.ctx.request_repaint_after(Duration::from_secs(1));
        let p=&mut self.pair;
        if let Some(rx)=&p.worker {
            match rx.try_recv() {
                Ok((session,result)) => {
                    p.worker=None;
                    p.session=session;
                    p.next=Some(Instant::now()+Duration::from_secs(30));
                    match result {
                        Ok(conflicts) => {
                            p.conflicts=conflicts;
                            p.message=format!("Synced at {}   •   {} conflicts",chrono::Local::now().format("%H:%M:%S"),p.conflicts.len());
                            self.crm.dirty=true;
                            self.companies.detail_dirty=true;
                            self.dash.dirty=true;
                        }
                        Err(e) => {
                            p.message=format!("Sync paused. {e}");
                            if p.session.owner_missing() || e.downcast_ref::<reqwest::Error>().and_then(|x|x.status()).is_some_and(|s|s.is_client_error()) || e.to_string().contains("different account") {
                                p.active=false;
                                p.session=Session::default();
                                p.consent=false;
                            }
                        }
                    }
                },
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    p.worker=None;
                    p.active=false;
                    p.message="Sync interrupted. Sign in again.".into();
                }
                _=>{}
            }
            return;
        }
        if p.next.is_some_and(|when|Instant::now()<when) && p.last==self.collect.status {return;}
        let state=self.collect.status.clone();
        p.last=state.clone();
        let (tx,rx)=std::sync::mpsc::channel();
        let mut session=std::mem::take(&mut p.session);
        p.worker=Some(rx);
        let ctx=self.ctx.clone();
        std::thread::spawn(move||{
            let result=tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(anyhow::Error::from).and_then(|rt|rt.block_on(session.sync(state)));
            let _=tx.send((session,result));
            ctx.request_repaint();
        });
    }

    pub fn show_pair(&mut self,ui:&mut egui::Ui) {
        heading(ui,"Android companion");
        let p=&mut self.pair;
        muted(ui,"Cloudflare • Private Windows database and Android companion. Browser sessions stay local.");
        ui.add_space(14.0);
        if !p.message.is_empty() { ui.label(&p.message); }
        if !p.active {
            card(ui,"Connect to Cloudflare",|ui|{
                ui.label("Use your own workers.dev URL. The first connection pairs this database with one Worker.");
                egui::Grid::new("pair").spacing([16.0,10.0]).show(ui,|ui|{
                    ui.label("Worker URL");ui.text_edit_singleline(&mut p.session.project);ui.end_row();
                    ui.label("Windows pairing key");ui.add(egui::TextEdit::singleline(&mut p.session.password).password(true));ui.end_row();
                });
                ui.checkbox(&mut p.consent,"Upload trade records including original source fields, approved lead contacts, CRM activity and collection status to my Cloudflare account. Opportunity contacts and review jobs stay local.");
                if ui.add_enabled(p.consent && !p.session.password.is_empty(),egui::Button::new("Connect and enable sync")).clicked() {
                    p.active=true;
                    p.next=None;
                    p.message="Connecting…".into();
                }
            });
            return;
        }
        if p.worker.is_none() { ui.label(&p.session.backup_status); }
        ui.horizontal(|ui|{
            if p.worker.is_some(){ui.spinner();ui.label("Synchronising…");}
            else {
                if ui.button("Sync now").clicked() {p.next=None;}
                if ui.button("Back up to D1 now").clicked() { p.session.backup_now=true;p.next=None; }
                if ui.button("Disconnect").clicked() {*p=Pair::default();}
            }
        });
        if !p.conflicts.is_empty() && p.worker.is_none() {
            ui.label("Both devices edited a buyer. Review the complete versions before choosing which to keep.");
            let mut decision=None;
            egui::ScrollArea::vertical().show(ui,|ui|{
                for (i,conflict) in p.conflicts.iter().enumerate() {
                    ui.push_id(i,|ui|{
                        ui.collapsing(&conflict.local.name,|ui|{
                            ui.monospace(conflict.compare());
                            ui.horizontal(|ui|{
                                if ui.button("Keep Windows version").clicked() {decision=Some((i,false));}
                                if ui.button("Use cloud version").clicked() {decision=Some((i,true));}
                            });
                        });
                    });
                }
            });
            if let Some((i,cloud))=decision {
                match p.conflicts[i].resolve(&self.db,cloud) {
                    Ok(())=>{p.conflicts.remove(i);p.next=None;self.crm.dirty=true;}
                    Err(e)=>p.message=e.to_string(),
                }
            }
        }
    }
}
impl Pair { pub fn enabled(&self)->bool { self.active || self.worker.is_some() } }
