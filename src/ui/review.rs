use super::{jobs,App};
use crate::{detail_contacts,logging};
use eframe::egui::{self,Ui};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct DetailReview {
    job:Option<jobs::Job<String>>,
    notice:Option<String>,
    error:Option<String>,
    candidates:Option<Vec<detail_contacts::Candidate>>,
    after:i64,
    selected:BTreeSet<i64>,
}

impl App {
    pub fn show_detail_review(&mut self,ui:&mut Ui){
        let state=&mut self.detail_review;
        let was_busy=state.job.is_some();
        let busy=jobs::poll(&mut state.job,&mut state.notice,&mut state.error);
        if was_busy&&!busy {state.candidates=None;}
        ui.horizontal_wrapped(|ui|{
            for (label,restart) in [("Continue historical scan",false),("Rescan records",true)] {
                if ui.add_enabled(!busy,egui::Button::new(label)).clicked(){
                    state.notice=None;
                    let ctx=self.ctx.clone();
                    state.job=Some(jobs::spawn(&ctx,move |db|{
                        let start=std::time::Instant::now();
                        logging::event("contacts","detail_scan_started",true,None,None);
                        let mut restart=restart;
                        let mut added=0;
                        let result=(||{
                            loop {
                                let (count,done)=detail_contacts::backfill(db,500,restart)?;
                                added+=count;
                                restart=false;
                                if done {break;}
                            }
                            Ok(format!("{added} new candidates"))
                        })();
                        logging::timed_event("contacts","detail_scan_completed",result.is_ok(),Some(added),Some(start.elapsed()),None);
                        result
                    }));
                }
            }
            if ui.button("Refresh").clicked(){state.candidates=None;}
            if busy {ui.spinner();}
        });
        if let Some(n)=&state.notice{ui.label(n);}
        if let Some(e)=&state.error{ui.colored_label(egui::Color32::DARK_RED,e);}
        if state.candidates.is_none(){
            match detail_contacts::pending(&self.db,state.after){
                Ok(candidates)=>state.candidates=Some(candidates),
                Err(_)=>{ui.label("DETAIL_READ: Try refreshing the candidate list.");return;}
            }
            state.selected.clear();
        }
        let data=state.candidates.as_ref().unwrap();
        let mut decisions=Vec::new();
        let mut record=None;
        let mut refresh=false;
        ui.horizontal_wrapped(|ui|{
            if ui.button("Select page").clicked(){state.selected=data.iter().map(|candidate|candidate.id).collect();}
            if ui.button("Clear selection").clicked(){state.selected.clear();}
            for (label,buyer) in [("Approve for importers",true),("Approve for exporters",false)] {
                if ui.add_enabled(!state.selected.is_empty(),egui::Button::new(label)).clicked(){
                    decisions.extend(data.iter().filter(|candidate|state.selected.contains(&candidate.id))
                        .filter_map(|candidate|if buyer {&candidate.buyer}else{&candidate.seller}
                            .as_ref().map(|(company,_)|(candidate.id,Some(*company)))));
                }
            }
            if ui.add_enabled(state.after>0,egui::Button::new("First page")).clicked(){state.after=0;refresh=true;}
            if ui.add_enabled(data.len()==100,egui::Button::new("Next page")).clicked(){
                if let Some(last)=data.last(){state.after=last.id;refresh=true;}
            }
        });
        if data.is_empty(){ui.label("No pending contacts on this page.");}
        egui::ScrollArea::both().show(ui,|ui|{
            egui::Grid::new("detail_candidate_grid").striped(true).show(ui,|ui|{
                for title in ["","Shipment","Type","Value found in Detail","Importer","Exporter","Review"] {ui.strong(title);}
                ui.end_row();
                for candidate in data {
                    ui.push_id(candidate.id,|ui|{
                        let selected=state.selected.contains(&candidate.id);
                        let mut checked=selected;
                        if ui.checkbox(&mut checked,"").changed(){
                            if checked{state.selected.insert(candidate.id);}else{state.selected.remove(&candidate.id);}
                        }
                        if ui.link(crate::db::record_code(candidate.record)).clicked(){record=Some(candidate.record);}
                        ui.label(&candidate.kind);
                        ui.label(&candidate.value);
                        for side in [&candidate.buyer,&candidate.seller]{
                            if let Some((id,name))=side {
                                if ui.button(name).on_hover_text("Approve for this company").clicked(){
                                    decisions.push((candidate.id,Some(*id)));
                                }
                            } else {ui.label("Unavailable");}
                        }
                        if ui.button("Reject").clicked(){decisions.push((candidate.id,None));}
                        ui.end_row();
                    });
                }
            });
        });
        if !decisions.is_empty(){
            let mut saved=0;
            let mut failed=0;
            for (candidate,company) in decisions {
                match detail_contacts::review(&self.db,candidate,company) {
                    Ok(true)=>saved+=1,
                    _=>failed+=1,
                }
            }
            state.notice=Some(format!("{saved} reviewed, {failed} require another check"));
            logging::event("contacts","detail_review",failed==0,Some(saved),None);
            refresh=true;
        }
        if refresh {state.candidates=None;}
        if let Some(id)=record {self.open_record(id);}
    }
}

#[derive(Default)]
pub struct Activity {
    events:Option<Vec<logging::Event>>,
    search:String,
    module:String,
    from:String,
    to:String,
    session:String,
    outcome:u8,
    confirm_clear:bool,
    notice:String,
}

impl App {
    pub fn show_activity(&mut self,ui:&mut Ui){
        let state=&mut self.activity;
        let mut export=None;
        ui.horizontal_wrapped(|ui|{
            if ui.button("Refresh").clicked(){state.events=None;}
            if ui.button("Export CSV").clicked(){export=Some("csv");}
            if ui.button("Export JSON").clicked(){export=Some("json");}
            if ui.button("Open log folder").clicked(){
                let program=if cfg!(windows){"explorer"}else if cfg!(target_os="macos"){"open"}else{"xdg-open"};
                let _=std::process::Command::new(program).arg(crate::settings::data_dir()).spawn();
            }
            if ui.button("Clear rotated logs").clicked(){state.confirm_clear=true;}
        });
        if state.confirm_clear {
            ui.horizontal(|ui|{
                ui.label("Delete the rotated activity log?");
                if ui.button("Delete").clicked(){
                    state.notice=match logging::clear_old_activity(){Ok(())=>"Rotated activity log removed.",Err(_)=>"Could not remove the rotated activity log."}.into();
                    state.events=None;
                    state.confirm_clear=false;
                }
                if ui.button("Cancel").clicked(){state.confirm_clear=false;}
            });
        }
        ui.horizontal_wrapped(|ui|{
            for (field,hint) in [(&mut state.search,"Action or error code"),(&mut state.module,"Module"),(&mut state.from,"From YYYY-MM-DD"),
                (&mut state.to,"To YYYY-MM-DD"),(&mut state.session,"Session")] {
                ui.add(egui::TextEdit::singleline(field).hint_text(hint).desired_width(130.));
            }
            for (value,label) in [(0,"All"),(1,"Success"),(2,"Failure")]{ui.selectable_value(&mut state.outcome,value,label);}
        });
        let search=state.search.trim().to_ascii_lowercase();
        let filtered=state.events.get_or_insert_with(logging::activity).iter().filter(|event|{
            let date=event.time.get(..10).unwrap_or("");
            (state.from.is_empty()||date>=state.from.as_str()) && (state.to.is_empty()||date<=state.to.as_str()) &&
                event.module.contains(state.module.trim()) && event.session.contains(state.session.trim()) &&
                (state.outcome==0||(state.outcome==1)==event.success) &&
                (event.action.contains(&search)||event.code.as_deref().unwrap_or("").to_ascii_lowercase().contains(&search))
        }).collect::<Vec<_>>();
        let succeeded=filtered.iter().filter(|event|event.success).count();
        ui.label(format!("{} events · {succeeded} successful · {} failed",filtered.len(),filtered.len()-succeeded));
        if let Some(extension)=export{
            if let Some(path)=rfd::FileDialog::new().set_file_name(format!("trade-activity.{extension}")).save_file(){
                let result=(||->anyhow::Result<()>{
                    if extension=="csv" {
                        let mut csv=csv::Writer::from_path(path)?;
                        for event in &filtered {csv.serialize(*event)?;}
                        csv.flush()?;
                    } else {std::fs::write(path,serde_json::to_vec_pretty(&filtered)?)?;}
                    Ok(())
                })();
                state.notice=if result.is_ok(){"Activity exported."}else{"Could not export the activity log."}.into();
            }
        }
        if !state.notice.is_empty(){ui.label(&state.notice);}
        egui::ScrollArea::vertical().show_rows(ui,28.,filtered.len(),|ui,range|{
            for event in &filtered[range]{
                ui.horizontal(|ui|{
                    ui.label(&event.time);
                    ui.label(format!("{} · {}",event.module,event.action));
                    if let Some(count)=event.count {ui.label(count.to_string());}
                    if let Some(duration)=event.duration_ms {ui.label(format!("{duration} ms"));}
                    if let Some(code)=&event.code {ui.label(code);}
                    if ui.small_button("Copy").clicked(){
                        if let Ok(text)=serde_json::to_string_pretty(event){ui.ctx().copy_text(text);}
                    }
                });
            }
        });
    }
}
