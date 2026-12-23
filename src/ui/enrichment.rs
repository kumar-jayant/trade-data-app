use super::{App,jobs};
use crate::{contacts,db::{Db,Person},enrich::{self,Row}};
use eframe::egui::{self,Ui};
use rusqlite::{params,OptionalExtension};
use std::{collections::BTreeSet,time::{Duration,Instant}};
use std::sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}};

#[derive(Default)]
pub struct Desk {
    opportunities:bool, country:String, product:String, stage:String, find:String, min:i64,
    need:[bool;3], config:enrich::Config, chosen:BTreeSet<i64>,
    rows:Option<Vec<Row>>, task:Option<jobs::Job<Vec<Row>>>, error:Option<String>,
    loaded:Option<Instant>, notice:String, pub editor:Option<Editor>,
    request:Option<(i64,String,String)>, checked:Option<Instant>,
    ai_job:Option<jobs::Job<String>>,
    ai_result:Option<String>,
    ai_error:Option<String>,
    ai_progress:Arc<Mutex<String>>,
    ai_cancel:Arc<AtomicBool>,
    diagnostics:bool,
    queue_report:Option<serde_json::Value>,
}
impl Drop for Desk {
    fn drop(&mut self){self.ai_cancel.store(true,Ordering::Relaxed);}
}
impl Desk {
    pub fn open(&mut self,id:i64){
        self.editor=Some(Editor{id,kind:"email".into(),..Default::default()});
    }
    fn selection(&self)->Vec<i64>{self.chosen.iter().copied().collect()}
    pub(super) fn ai_running(&self)->bool{self.ai_job.is_some()}
}
#[derive(Default)]
pub struct Editor {
    id:i64, person:Person, pid:i64, field:i64, kind:String, text:String, error:String,
}
impl App {
    pub fn show_enrichment(&mut self,ui:&mut Ui){
        let mut export=None;
        let s=&mut self.desk;
        let was_running=s.ai_job.is_some();
        jobs::poll(&mut s.ai_job,&mut s.ai_result,&mut s.ai_error);
        if was_running && s.ai_job.is_none(){s.loaded=None;s.queue_report=None;}
        jobs::poll(&mut s.task,&mut s.rows,&mut s.error);
        ui.horizontal_wrapped(|ui|{
            ui.heading("Enrichment");
            for (op,label) in [(false,"Leads"),(true,"Opportunities")]{
                if ui.add_enabled(s.task.is_none(),egui::Button::new(label).selected(s.opportunities==op)).clicked(){
                    s.opportunities=op;s.chosen.clear();s.rows=None;s.loaded=None;s.notice.clear();
                    crate::logging::event("enrichment",if op{"opportunities_opened"}else{"leads_opened"},true,None,None);
                }
            }
            if ui.button("Refresh").clicked(){
                s.loaded=None;
                s.queue_report=None;
                crate::logging::event("enrichment","refresh_requested",true,None,None);
            }
            if ui.button("Queue diagnostics").clicked(){s.diagnostics=!s.diagnostics;}
            if ui.button("Review Detail contacts").clicked(){self.page=super::Page::DetailReview;}
            if s.task.is_some(){ui.spinner();}
        });
        if s.diagnostics {
            ui.label(format!("Database {}",crate::settings::db_path().display()));
            if s.queue_report.is_none(){s.queue_report=enrich::diagnostics(&self.db).ok();}
            match &s.queue_report {
                Some(stats)=>{
                    ui.label(format!("Desktop database schema {}",stats["desktop_schema"]));
                    if let Some(timestamp)=stats["last_success"].as_i64().and_then(|value|chrono::DateTime::from_timestamp(value,0)){
                        ui.label(format!("Last completed research {}",timestamp.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")));
                    }
                    if let Some(code)=stats["last_error"].as_str(){ui.label(format!("Last error {code}"));}
                    for scope in ["lead","opportunity"] {
                        if let Some(counts)=stats[scope].as_object() {
                            let summary=counts.iter().map(|(state,n)|format!("{state} {n}")).collect::<Vec<_>>().join(" · ");
                            let label=if scope=="lead"{"Leads"}else{"Opportunities"};
                            ui.label(format!("{label} {}",if summary.is_empty(){"No jobs"}else{&summary}));
                        }
                    }
                }
                None=>{ui.label("QUEUE_READ: Refresh after checking database access.");}
            }
        }
        if s.ai_job.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(700));
            ui.horizontal(|ui|{
                ui.spinner();
                if let Ok(progress)=s.ai_progress.lock(){ui.label(progress.as_str());}
                if ui.button("Pause batch").clicked(){s.ai_cancel.store(true,Ordering::Relaxed);}
            });
        }
        if let Some(msg)=&s.ai_result {ui.label(msg);}
        if let Some(msg)=&s.ai_error {ui.colored_label(egui::Color32::DARK_RED,msg);}
        let busy=s.rows.as_ref().is_some_and(|v|v.iter().any(|r|r.active && matches!(r.state.as_str(),"Running"|"Queued")));
        if busy {ui.ctx().request_repaint_after(Duration::from_secs(2));}
        if s.task.is_none() && s.loaded.is_none_or(|t|t.elapsed().as_secs()>=if busy{3}else{30}){
            let leads=!s.opportunities;
            s.task=Some(jobs::spawn(&self.ctx,move |db|enrich::list(db,leads)));
            s.loaded=Some(Instant::now());
        }
        ui.horizontal_wrapped(|ui|{
            for (field,hint) in [(&mut s.find,"Company"),(&mut s.country,"Country"),(&mut s.product,"Product or HS"),(&mut s.stage,"CRM stage")]{
                ui.add(egui::TextEdit::singleline(field).hint_text(hint).desired_width(120.0));
            }
            ui.add(egui::DragValue::new(&mut s.min).range(0..=100).prefix("Min score "));
            ui.label("Missing");
            for (f,k) in s.need.iter_mut().zip(["email","phone","person"]){ui.checkbox(f,k);}
        });
        ui.collapsing("Batch settings",|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.add(egui::DragValue::new(&mut s.config.batch).range(1..=100).suffix(" companies"));
                ui.add(egui::DragValue::new(&mut s.config.pages).range(1..=30).suffix(" pages each"));
                ui.add(egui::DragValue::new(&mut s.config.pause).range(1000..=60000).suffix(" ms pause"));
                ui.add(egui::DragValue::new(&mut s.config.days).range(1..=730).suffix(" days before repeat"));
                ui.checkbox(&mut s.config.force,"Force recent");
            });
            ui.label("Use trade-agent enrich next for queued jobs. Resume requeues interrupted work and invalidates old job IDs.");
        });
        if let Some(e)=&s.error{ui.colored_label(egui::Color32::DARK_RED,e);}
        let Some(data)=s.rows.as_ref() else{return};
        let visible=data.iter().filter(|r|{
            let has=|a:&str,b:&str|a.to_lowercase().contains(&b.to_lowercase());
            has(&r.name,&s.find) && has(&r.country,&s.country) && has(&r.stage,&s.stage) && has(&r.product,&s.product) &&
            r.score>=s.min && s.need.iter().zip(["email","phone","person"]).all(|(need,k)|!*need || r.missing.iter().any(|m|m==k))
        }).map(|r|r.id).collect::<BTreeSet<_>>();
        s.chosen.retain(|id|visible.contains(id));
        let total=data.iter().filter(|r|r.state!="Not started").count();
        let queued=data.iter().filter(|r|matches!(r.state.as_str(),"Queued"|"Running")).count();
        if total>0 {
            ui.add(egui::ProgressBar::new((total-queued) as f32/total as f32).text(format!("{} of {total} processed   •   {queued} queued or running",total-queued)));
        }
        ui.horizontal_wrapped(|ui|{
            if ui.button(format!("Select next {}",s.config.batch)).clicked(){
                s.chosen=data.iter().filter(|r|visible.contains(&r.id) && !r.missing.is_empty() &&
                    (s.config.force || matches!(r.state.as_str(),"Not started"|"Failed") ||
                    chrono::NaiveDate::parse_from_str(&r.last_run,"%Y-%m-%d").is_ok_and(|date|(chrono::Utc::now().date_naive()-date).num_days()>=s.config.days)))
                    .take(s.config.batch).map(|r|r.id).collect();
            }
            if ui.button("Clear").clicked(){s.chosen.clear();}
            ui.label(format!("{} selected",s.chosen.len()));
        });
        let ids=s.selection();
        let leads=!s.opportunities;
        let mut action="";
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(!ids.is_empty() && self.settings.ai.enabled && s.ai_job.is_none(),egui::Button::new("Run AI"))
                .on_disabled_hover_text("Enable AI Enrichment in Settings, then select companies.").clicked(){
                let config=self.settings.ai.clone();
                let queue=s.config;
                let targets=ids.clone();
                let progress=Arc::clone(&s.ai_progress);
                let cancel=Arc::clone(&s.ai_cancel);
                cancel.store(false,Ordering::Relaxed);
                if let Ok(mut text)=progress.lock(){*text="Starting batch".into();}
                s.ai_result=None;
                s.ai_error=None;
                s.ai_job=Some(jobs::spawn(&self.ctx,move |db|{
                    crate::ai::run_batch(&config,db,&targets,leads,queue,||!cancel.load(Ordering::Relaxed),|message|{
                        if let Ok(mut text)=progress.lock(){*text=message;}
                    })
                }));
            }
            for cmd in ["Enrich selected","Pause","Resume","Stop","Retry","Add to CRM","Export"]{
                if leads && cmd=="Add to CRM"{continue}
                if ui.add_enabled(!ids.is_empty() || (cmd=="Export" && !visible.is_empty()),egui::Button::new(cmd)).clicked(){action=cmd;}
            }
        });
        if !action.is_empty() {
            let result=match action{
                "Enrich selected"|"Retry"=>{
                    let targets=ids.iter().filter(|id|action!="Retry" || data.iter().any(|r|r.id==**id && matches!(r.state.as_str(),"Failed"|"Stopped"))).copied().collect::<Vec<_>>();
                    enrich::queue_batch(&self.db,&targets,s.config,"",action=="Retry").map(|result|{
                        let skips=result.skipped.iter().map(|(reason,n)|format!("{reason} {n}")).collect::<Vec<_>>().join(" · ");
                        crate::logging::event("enrichment","queue_created",true,Some(result.queued),None);
                        format!("Queued {}. {skips}",result.queued)
                    })
                }
                "Export"=>{export=Some((leads,if ids.is_empty(){visible.iter().copied().collect()}else{ids.clone()}));Ok(String::new())}
                "Add to CRM"=>self.db.add_selected(&ids).map(|_|{s.chosen.clear();self.crm.dirty=true;self.opps.dirty=true;"Added to CRM".into()}),
                _=>enrich::control(&self.db,&ids,action).map(|_|format!("{action} applied to active jobs")),
            };
            let event=match action {
                "Pause"=>"pause_requested","Resume"=>"resume_requested","Stop"=>"stop_requested",
                "Retry"=>"retry_requested","Export"=>"export_requested","Add to CRM"=>"promote_requested",_=>"queue_requested",
            };
            crate::logging::event("enrichment",event,result.is_ok(),Some(ids.len()),None);
            s.notice=result.unwrap_or_else(|e|e.to_string());
            s.loaded=None;
            s.queue_report=None;
        }
        if !s.notice.is_empty(){ui.label(&s.notice);}
        ui.separator();
        let mut open=None;
        egui::ScrollArea::both().show(ui,|ui|{
            egui::Grid::new("enrichment-grid").striped(true).min_col_width(42.0).show(ui,|ui|{
                for title in ["","Company","Country","Score / stage","Missing fields","Status","Last run","Pages","Review / contacts","Details"]{ui.strong(title);}
                ui.end_row();
                for r in data.iter().filter(|r|visible.contains(&r.id)){
                    ui.push_id(r.id,|ui|{
                        let mut chosen=s.chosen.contains(&r.id);
                        if ui.checkbox(&mut chosen,"").changed(){
                            if chosen{s.chosen.insert(r.id);}else{s.chosen.remove(&r.id);}
                            crate::logging::event("enrichment","selection_changed",true,Some(s.chosen.len()),None);
                        }
                    });
                    if ui.link(&r.name).on_hover_text(&r.product).clicked(){open=Some(r.id);}
                    ui.label(&r.country);ui.label(format!("{} {}",r.score,r.stage));ui.label(r.missing.join(", "));
                    ui.label(if !r.active && r.state=="Queued"{"Paused"}else{&r.state}); ui.label(&r.last_run);
                    ui.label(r.pages.to_string());
                    if ui.button(if matches!(r.state.as_str(),"Review"|"Needs check"){"Review"}else{"Contacts"}).clicked(){open=Some(r.id);}
                    ui.label(&r.error);ui.end_row();
                }
            });
        });
        if let Some(id)=open{s.open(id);}
        if let Some((leads,ids))=export{self.export_directory(leads,&ids);}
    }

    pub fn desk_windows(&mut self,ctx:&egui::Context){
        let s=&mut self.desk;
        if let Some(e)=s.editor.as_mut(){
            let mut open=true;
            let mut changed=false;
            egui::Window::new("Company contacts and review").open(&mut open).resizable(true).default_width(760.0).vscroll(true).show(ctx,|ui|{
                match e.show(ui,&self.db){
                    Ok(true)=>{changed=true;e.error.clear();}
                    Err(err)=>e.error=err.to_string(),
                    _=>{}
                }
                if !e.error.is_empty(){ui.colored_label(egui::Color32::DARK_RED,&e.error);}
            });
            if changed{s.loaded=None;self.crm.dirty=true;self.companies.detail_dirty=true;}
            if !open{s.editor=None;}
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        if s.checked.is_none_or(|t|t.elapsed().as_secs()>=2) {
            s.checked=Some(Instant::now());
            s.request=self.db.conn.query_row("SELECT id,action,payload FROM agent_requests WHERE decision='pending' AND created>unixepoch()-600 ORDER BY id LIMIT 1",[],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().unwrap_or_default();
        }
        let Some((id,cmd,kind))=s.request.clone() else{return};
        let mut decision=None;
        egui::Window::new("Local agent request").collapsible(false).show(ctx,|ui|{
            ui.heading(format!("{cmd} {kind}"));
            let mut enabled=true;
            if cmd=="collection start" {
                let p=&self.collect.params;
                ui.label(format!("{}  {} → {}\nProduct {}   HS {}\nImporter {} {}   Exporter {} {}",p.trade_type,p.date_from,p.date_to,p.product,p.hs_code,p.importer,p.importer_country,p.exporter,p.exporter_country));
                enabled=!self.collect.running() && self.collect.manual.is_none() && [&p.product,&p.hs_code,&p.importer,&p.exporter,&p.importer_country,&p.exporter_country].iter().any(|x|!x.trim().is_empty());
                ui.label("Check the current Collect form before approving.");
            }
            if cmd=="export"{ui.label("Choose the destination for all approved contacts in this list.");}
            if cmd=="collection stop"{enabled=self.collect.running();}
            ui.horizontal(|ui|{
                if ui.add_enabled(enabled,egui::Button::new("Approve")).clicked(){decision=Some(true);}
                if ui.button("Deny").clicked(){decision=Some(false);}
            });
        });
        if let Some(ok)=decision{
            s.request=None;
            let n=self.db.conn.execute("UPDATE agent_requests SET decision=? WHERE id=? AND decision='pending' AND created>unixepoch()-600",params![if ok{"approved"}else{"denied"},id]);
            if ok && matches!(n,Ok(1)){
                match cmd.as_str(){
                    "export"=>self.export_directory(kind=="lead",&[]),
                    "collection start"=>self.start_run(None,self.collect.params.clone()),
                    "collection stop"=>if let Some(r)=&self.collect.run{let _=r.tx.send(crate::scraper::Cmd::Stop);},
                    _=>{}
                }
            }
        }
    }
}

impl Editor {
    fn show(&mut self,ui:&mut Ui,db:&Db)->anyhow::Result<bool>{
        let id=self.id;
        let (name,evidence):(String,String)=db.conn.query_row("SELECT c.name,coalesce(j.reason,'') FROM companies c LEFT JOIN enrichment j ON c.id=j.company WHERE c.id=? AND c.merged_into IS NULL",[id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ui.heading(name);
        let people=db.list_people(id)?;
        let values=contacts::all(&db.conn,id)?;
        let mut changed=false;
        let pending=values.iter().filter(|v|v.status=="pending").collect::<Vec<_>>();
        if !pending.is_empty(){
            ui.group(|ui|{
                ui.strong("Review proposed contacts");
                ui.label(evidence);
                ui.label("Check the company and source before saving. Approval sends no message.");
            });
            if pending.iter().any(|v|v.confidence=="High") && ui.button("Approve all High confidence").clicked(){
                let count=enrich::review(db,id,None,true)?;
                crate::logging::event("enrichment","review_approved",true,Some(count),None);
                return Ok(true)
            }
            for v in pending {
                let existing=values.iter().filter(|x|x.status=="approved" && x.kind==v.kind).map(|x|x.value.as_str()).collect::<Vec<_>>().join("  •  ");
                ui.label(format!("Existing {}   {}",v.kind,if existing.is_empty(){"—"}else{&existing}));
                let mut accept=None;
                ui.horizontal_wrapped(|ui|{
                    ui.strong(format!("Found   {}  {}  {}",v.value,v.candidate,v.designation));
                    ui.hyperlink_to(format!("{} • {}",v.confidence,v.date),&v.url).on_hover_text(&v.url);
                    if ui.button("Approve").clicked(){accept=Some(true);}
                    if ui.button("Reject").clicked(){accept=Some(false);}
                });
                if let Some(yes)=accept{
                    let count=enrich::review(db,id,Some(v.id),yes)?;
                    crate::logging::event("enrichment",if yes{"review_approved"}else{"review_rejected"},true,Some(count),None);
                    return Ok(true)
                }
                ui.separator();
            }
        }
        let mut delete=None;
        let mut remove=None;
        let mut add=false;
        for pid in std::iter::once(0).chain(people.iter().map(|p|p.id)){
            ui.separator();
            ui.horizontal_wrapped(|ui|{
                if let Some(p)=people.iter().find(|x|x.id==pid){
                    ui.strong(format!("{}   {}",p.name,p.role));
                    if ui.small_button("Edit person").clicked(){self.person=p.clone();}
                    if ui.small_button("Remove person").clicked(){remove=Some(pid);}
                }else{ui.strong("Company");}
                if ui.small_button("+ Value").clicked(){self.pid=pid;self.field=0;self.text.clear();self.kind="email".into();}
            });
            for v in values.iter().filter(|v|v.status=="approved" && v.person==pid && v.kind!="person"){
                ui.horizontal_wrapped(|ui|{
                    ui.label(format!("{}   {}",v.kind,v.value));
                    ui.weak(format!("{} {} {}",v.source,v.date,v.confidence));
                    if !v.url.is_empty(){ui.hyperlink_to("Source",&v.url);}
                    if v.kind=="phone"{
                        let digits:String=v.value.chars().filter(char::is_ascii_digit).collect();
                        ui.hyperlink_to("Call",format!("tel:{}",v.value));
                        ui.hyperlink_to("WhatsApp",format!("https://wa.me/{}",digits.strip_prefix("00").unwrap_or(&digits)));
                    }
                    if v.kind=="email"{ui.hyperlink_to("Email",format!("mailto:{}",crate::db::pct_encode(&v.value)));}
                    if ui.small_button("Edit").clicked(){self.pid=pid;self.field=v.id;self.kind=v.kind.clone();self.text=v.value.clone();}
                    if ui.small_button("Delete").clicked(){delete=Some(v.id);}
                });
            }
        }
        if let Some(pid)=remove{db.delete_person(pid)?;self.pid=0;self.field=0;self.text.clear();self.person=Person::default();return Ok(true)}
        if let Some(cid)=delete{db.delete_contact(cid)?;self.field=0;self.text.clear();return Ok(true)}
        ui.separator();
        let who=people.iter().find(|p|p.id==self.pid).map(|p|p.name.as_str()).unwrap_or("Company");
        ui.strong(format!("{} value for {who}",if self.field==0{"New"}else{"Edit"}));
        ui.horizontal_wrapped(|ui|{
            for kind in ["email","phone","website","address"]{
                if self.pid==0 || matches!(kind,"email"|"phone"){ui.selectable_value(&mut self.kind,kind.into(),kind);}
            }
            ui.text_edit_singleline(&mut self.text);
            if ui.button("Save value").clicked(){add=true;}
            if ui.button("Clear").clicked(){self.text.clear();self.field=0;}
        });
        if add{db.manual_value(id,self.pid,self.field,&self.kind,&self.text)?;self.field=0;self.text.clear();changed=true;}
        ui.separator();
        ui.strong(if self.person.id==0{"Add person"}else{"Edit person"});
        ui.horizontal_wrapped(|ui|{
            ui.add(egui::TextEdit::singleline(&mut self.person.name).hint_text("Name"));
            ui.add(egui::TextEdit::singleline(&mut self.person.role).hint_text("Designation"));
            if ui.button("Cancel edit").clicked(){self.person=Person::default();}
        });
        if ui.button("Save person").clicked(){db.save_person(id,&self.person)?;self.person=Person::default();changed=true;}
        Ok(changed)
    }
}
