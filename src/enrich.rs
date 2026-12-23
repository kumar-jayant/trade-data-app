//! A company keeps the same identity as it moves from Opportunities to CRM.
//! Only the desktop can queue work and promote a proposal to approved data.
use crate::{contacts::{self,Value},db::Db};
use anyhow::{ensure,Result};
use rusqlite::{params,Connection,OptionalExtension};
use serde::{Serialize,Deserialize};
use serde_json::json;
use std::collections::HashMap;

#[derive(Debug,Default,Clone,Serialize)]
pub struct Row {
    pub id:i64, pub name:String, pub country:String, pub product:String, pub stage:String,
    pub reason:String, pub score:i64, pub missing:Vec<String>, pub state:String,
    pub last_run:String, pub error:String, pub active:bool, pub pages:i64
}
fn missing(c:&Connection,id:i64)->Result<Vec<String>> {
    let all=contacts::all(c,id)?;
    let people:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM people WHERE company_id=?)",[id],|r|r.get(0))?;
    let mut out=vec![];
    for k in ["website","address","email","phone"] {
        if !all.iter().any(|v|v.status=="approved" && v.kind==k){out.push(k.into());}
    }
    if !people {out.push("person".into());}
    Ok(out)
}

fn profile(c:&Connection,id:i64)->Result<Row>{
    let mut row=c.query_row("SELECT c.id,c.name,coalesce(c.lead_status,''),coalesce(j.state,'Not started'),coalesce(j.reason,''),coalesce(j.last_run,''),coalesce(j.active,1),coalesce(j.pages,0)
        FROM companies c LEFT JOIN enrichment j ON j.company=c.id WHERE c.id=? AND c.merged_into IS NULL",[id],
        |r|Ok(Row{id:r.get(0)?,name:r.get(1)?,stage:r.get(2)?,state:r.get(3)?,error:r.get(4)?,last_run:r.get(5)?,active:r.get(6)?,pages:r.get(7)?,..Default::default()}))?;
    (row.country,row.product)=c.query_row("SELECT CASE WHEN count(DISTINCT nullif(trim(importer_country),''))=1 THEN max(importer_country) ELSE '' END,
        coalesce(group_concat(DISTINCT coalesce(p.name,'')||' '||coalesce(r.hs_code,'')),'')
        FROM records r LEFT JOIN products p ON p.id=r.product_id WHERE r.importer_co IN (WITH RECURSIVE family(id) AS (SELECT ? UNION ALL SELECT c.id FROM companies c JOIN family f ON c.merged_into=f.id) SELECT id FROM family) AND r.hidden=0 AND r.is_sample=0",[id],|r|Ok((r.get(0)?,r.get(1)?)))?;
    row.missing=missing(c,id)?;
    Ok(row)
}
pub fn list(db:&Db,leads:bool)->Result<Vec<Row>> {
    let mut ranks=db.opportunities(usize::MAX,0)?;
    let crm=db.conn.prepare("SELECT id,name FROM companies WHERE merged_into IS NULL AND lead_status<>'' ORDER BY name")?
        .query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<HashMap<_,_>>>()?;
    if leads {
        let mut rows=crm.keys().map(|id|profile(&db.conn,*id)).collect::<Result<Vec<_>>>()?;
        let map:HashMap<_,_>=ranks.into_iter().map(|o|(o.id,o)).collect();
        for row in &mut rows {if let Some(o)=map.get(&row.id){row.score=o.score;row.reason=o.reason.clone();}}
        rows.sort_by_key(|r|r.name.to_lowercase());
        Ok(rows)
    } else {
        ranks.retain(|o|!crm.contains_key(&o.id));
        ranks.into_iter().map(|o|{
            let mut row=profile(&db.conn,o.id)?;
            row.score=o.score; row.reason=o.reason;
            Ok(row)
        }).collect()
    }
}

#[derive(Clone,Copy)]
pub struct Config {pub batch:usize,pub pages:i64,pub pause:i64,pub days:i64,pub force:bool}
impl Default for Config {
    fn default()->Self{Self{batch:10,pages:5,pause:3000,days:90,force:false}}
}
pub fn queue(db:&Db,ids:&[i64],cfg:Config)->Result<usize>{
    Ok(queue_batch(db,ids,cfg,"",false)?.queued)
}

#[derive(Default,Debug,Serialize)]
pub struct QueueResult {
    pub queued: usize,
    pub skipped: std::collections::BTreeMap<&'static str,usize>,
}

pub fn queue_batch(db:&Db,ids:&[i64],cfg:Config,batch:&str,retry:bool)->Result<QueueResult>{
    let tx=rusqlite::Transaction::new_unchecked(&db.conn,rusqlite::TransactionBehavior::Immediate)?;
    let mut result=QueueResult::default();
    for &id in ids {
        let eligible=tx.query_row("SELECT 1 FROM companies WHERE id=? AND merged_into IS NULL",[id],|_|Ok(())).optional()?.is_some();
        let previous=tx.query_row("SELECT state, coalesce(julianday('now')-julianday(last_run)<?2,0) FROM enrichment WHERE company=?1",
            params![id,cfg.days],|r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?))).optional()?;
        let reason=match previous.as_ref().map(|(state,_)|state.as_str()) {
            _ if !eligible => Some("Company unavailable"),
            Some("Review"|"Needs check") => Some("Awaiting review"),
            Some("Running") => Some("Already running"),
            Some("Queued") if !batch.is_empty() && eligible => {
                if result.queued>=cfg.batch {Some("Batch limit reached")}
                else {
                    let moved=tx.execute("UPDATE enrichment SET batch_id=? WHERE company=? AND batch_id='' AND active=1",params![batch,id])?;
                    if moved==1 {result.queued+=1;continue}
                    Some("Already queued")
                }
            }
            Some("Queued") => Some("Already queued"),
            Some("Paused") => Some("Paused"),
            Some("Stopped") if !retry => Some("Stopped. Select Retry"),
            Some("Failed"|"Stopped") => None,
            Some(_) if previous.as_ref().is_some_and(|(_,recent)|*recent) && !cfg.force => Some("Enriched recently"),
            _ => None,
        };
        let reason=if reason.is_some(){reason}
            else if missing(&tx,id)?.is_empty(){Some("Contact fields complete")}
            else if result.queued>=cfg.batch{Some("Batch limit reached")}
            else{None};
        if let Some(reason)=reason {
            *result.skipped.entry(reason).or_default()+=1;
            continue;
        }
        tx.execute("INSERT INTO enrichment(company,state,page_limit,pause_ms,batch_id) VALUES(?1,'Queued',?2,?3,?4)
            ON CONFLICT(company) DO UPDATE SET state='Queued',active=1,reason='',pages=0,page_limit=?2,pause_ms=?3,lease='',batch_id=?4,completed_at=NULL",
            params![id,cfg.pages,cfg.pause,batch])?;
        result.queued+=1;
    }
    tx.commit()?;
    Ok(result)
}

pub fn diagnostics(db:&Db)->Result<serde_json::Value>{
    let schema:Option<i64>=db.conn.query_row("SELECT max(version) FROM desktop_schema",[],|r|r.get(0))?;
    let mut stmt=db.conn.prepare("SELECT CASE WHEN coalesce(c.lead_status,'')<>'' THEN 'lead' ELSE 'opportunity' END,
        CASE WHEN c.merged_into IS NOT NULL THEN 'Merged company'
             WHEN j.state='Running' AND touched<=unixepoch()-1800 THEN 'Expired'
             ELSE j.state END, count(*) FROM enrichment j JOIN companies c ON c.id=j.company GROUP BY 1,2")?;
    let mut lead=std::collections::BTreeMap::new();
    let mut opp=std::collections::BTreeMap::new();
    for row in stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))? {
        let (scope,state,n)=row?;
        if scope=="lead" {lead.insert(state,n);} else {opp.insert(state,n);}
    }
    let last_success:Option<i64>=db.conn.query_row(
        "SELECT max(completed_at) FROM enrichment WHERE state IN ('Completed','Review','Needs check','Partial','Not found')",[],|r|r.get(0))?;
    let last_error:Option<String>=db.conn.query_row(
        "SELECT CASE WHEN reason IN ('CAPTCHA','LOGIN','BLOCKED','TIMEOUT','NETWORK','TERMS','AI_LIMIT','AI_AUTH','INVALID_RESULT','AI_PROCESS','TLS_UNKNOWN_ISSUER')
            THEN reason ELSE 'ERROR' END FROM enrichment WHERE state='Failed' ORDER BY completed_at DESC,id DESC LIMIT 1",[],|r|r.get(0)).optional()?;
    Ok(json!({"desktop_schema":schema,"lead":lead,"opportunity":opp,"last_success":last_success,"last_error":last_error}))
}
pub fn control(db:&Db,ids:&[i64],cmd:&str)->Result<()> {
    let (set,states)=match cmd {
        "Pause"=>("active=0,state='Paused',lease='',reason='Paused'","'Queued','Running'"),
        "Resume"=>("active=1,state='Queued',lease='',reason='',batch_id=''","'Paused','Running'"),
        "Stop"=>("active=0,state='Stopped',lease='',reason='Stopped',completed_at=unixepoch()","'Queued','Running','Paused'"),
        _=>anyhow::bail!("Invalid action")
    };
    let tx=db.conn.unchecked_transaction()?;
    for id in ids {
        tx.execute(&format!("UPDATE enrichment SET {set} WHERE company=? AND state IN ({states})"),[id])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn next(db:&Db,lead:bool,limit:usize)->Result<Vec<serde_json::Value>> {
    next_in_batch(db,lead,limit,"")
}

pub fn next_in_batch(db:&Db,lead:bool,limit:usize,batch:&str)->Result<Vec<serde_json::Value>> {
    let tx=rusqlite::Transaction::new_unchecked(&db.conn,rusqlite::TransactionBehavior::Immediate)?;
    let ids=tx.prepare("SELECT j.company FROM enrichment j JOIN companies c ON c.id=j.company
        WHERE c.merged_into IS NULL AND (coalesce(c.lead_status,'')<>'')=? AND active=1
        AND j.batch_id=? AND (state='Queued' OR (state='Running' AND touched<=unixepoch()-1800)) ORDER BY j.id")?
        .query_map(params![lead,batch],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out=vec![];
    for id in ids {
        if out.len()>=limit {break}
        let row=profile(&tx,id)?;
        if row.missing.is_empty(){
            tx.execute("UPDATE enrichment SET state='Completed',last_run=date('now'),lease='',active=0,completed_at=unixepoch() WHERE company=?",[id])?;
            continue;
        }
        let (job,pages,pause,queue_id):(String,i64,i64,i64)=tx.query_row("UPDATE enrichment SET state='Running',lease=lower(hex(randomblob(16))),touched=unixepoch(),attempt=attempt+1
            WHERE company=? RETURNING lease,page_limit-pages,pause_ms,id",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        let known=contacts::all(&tx,id)?.into_iter().filter(|v|v.status=="approved").map(|v|json!([v.kind,v.value])).collect::<Vec<_>>();
        let people=tx.prepare("SELECT name,role FROM people WHERE company_id=?")?.query_map([id],|r|Ok([r.get::<_,String>(0)?,r.get::<_,String>(1)?]))?.collect::<rusqlite::Result<Vec<_>>>()?;
        out.push(json!({"job_id":job,"queue_id":queue_id,"company_id":id,"name":row.name,"country":row.country,"product":row.product,
            "known":known,"people":people,"missing":row.missing,"pages":pages,"pause_ms":pause}));
    }
    tx.commit()?;
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    company_id:i64,name:String,country:String,match_by:String,evidence:String,values:Vec<Found>
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Found {
    kind:String,value:String,source_url:String,source_type:String,
    #[serde(default)] person:String,#[serde(default)] designation:String
}
fn key(s:&str)->String{s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()}
fn domain(s:&str)->Option<String>{
    let url=if s.contains("://"){s.to_string()}else{format!("https://{s}")};
    reqwest::Url::parse(&url).ok()?.domain().map(|d|d.trim_start_matches("www.").to_lowercase())
}
pub fn submit(db:&Db,lease:&str,b:Submission)->Result<String>{
    let tx=db.conn.unchecked_transaction()?;
    let (job,id,max):(i64,i64,usize)=tx.query_row("SELECT id,company,page_limit FROM enrichment WHERE lease=? AND active=1 AND state='Running' AND lease<>''",[lease],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    ensure!(id==b.company_id && b.values.len()<=64,"Wrong job or too many values");
    let row=profile(&tx,id)?;
    let known=contacts::all(&tx,id)?.into_iter().filter(|v|v.status=="approved").collect::<Vec<_>>();
    let proof=key(&b.evidence);
    let corroborated=match b.match_by.as_str(){
        "address"=>proof.len()>=8 && known.iter().any(|v|v.kind=="address" && key(&v.value)==proof),
        "domain"=>proof.contains('.') && known.iter().any(|v|v.kind=="website" && domain(&v.value).as_deref()==Some(proof.as_str())),
        "product"=>proof.len()>=4 && row.product.split(',').any(|p|key(p)==proof),
        "unknown"=>false,
        _=>anyhow::bail!("Invalid match_by")
    };
    let verified=corroborated && !row.country.is_empty() && key(&row.name)==key(&b.name) && key(&row.country)==key(&b.country);
    let mut sources=std::collections::HashSet::new();
    let mut added=0;
    let mut unclear=!verified;
    for f in &b.values {
        ensure!(matches!(f.kind.as_str(),"website"|"address"|"email"|"phone"|"person") && contacts::public_link(&f.source_url),"Missing source or invalid field");
        ensure!(f.person.len()<=150 && f.designation.len()<=150 && (f.person.is_empty() || matches!(f.kind.as_str(),"email"|"phone")),"Invalid person");
        contacts::normalize(&f.kind,&f.value)?;
        sources.insert(&f.source_url);
        ensure!(sources.len()<=max,"Page limit exceeded");
        let category=match f.source_type.as_str(){
            "official"=>"High","directory"=>"Medium","weak"=>"Low",_=>anyhow::bail!("Invalid source type")
        };
        let site=domain(&f.source_url);
        let consistent=!known.iter().any(|v|v.kind=="website") || known.iter().any(|v|v.kind=="website" && domain(&v.value)==site);
        let uncertain=!verified || category=="Low" || (category=="High" && (!consistent || (f.kind=="website" && domain(&f.value)!=site)));
        if !row.missing.contains(&f.kind) && !(row.missing.iter().any(|k|k=="person") && !f.person.is_empty()){continue}
        let v=Value{kind:f.kind.clone(),value:f.value.clone(),source:"web".into(),url:f.source_url.clone(),date:contacts::today(),
            confidence:if uncertain{"Low"}else{category}.into(),status:"pending".into(),candidate:f.person.trim().into(),
            designation:f.designation.trim().into(),..Default::default()};
        if contacts::put(&tx,id,0,&v,job)?{added+=1;unclear|=uncertain;}
    }
    let state=if b.values.is_empty(){"Not found"}else if added==0{"Partial"}else if unclear{"Needs check"}else{"Review"};
    let reason=if added>0 {format!("Reported {} / {} • {} {}",b.name,b.country,b.match_by,b.evidence)}else{String::new()};
    tx.execute("UPDATE enrichment SET state=?,reason=?,last_run=date('now'),lease='',active=0,completed_at=unixepoch() WHERE id=?",params![state,reason,job])?;
    tx.commit()?;
    Ok(state.into())
}

pub fn review(db:&Db,id:i64,selected:Option<i64>,approve:bool)->Result<usize>{
    let tx=db.conn.unchecked_transaction()?;
    let mut n=0;
    for v in contacts::all(&tx,id)?.into_iter().filter(|v|v.status=="pending") {
        if let Some(key)=selected {if key!=v.id{continue}}
        else if !approve || v.confidence!="High" {continue}
        let mut person=0;
        if approve {
            let name=if v.kind=="person"{v.value.as_str()}else{v.candidate.as_str()};
            if !name.trim().is_empty(){
                let mut pid:i64=tx.query_row("SELECT coalesce(min(id),0) FROM people WHERE company_id=? AND lower(trim(name))=lower(trim(?))",params![id,name],|r|r.get(0))?;
                if pid==0{
                    tx.execute("INSERT INTO people(company_id,name,role) VALUES(?,?,?)",params![id,name,v.designation])?;
                    pid=tx.last_insert_rowid();
                }
                if v.kind!="person"{person=pid;}
            }
            let mut saved=v.clone();
            saved.status="approved".into();
            saved.candidate.clear();saved.designation.clear();
            tx.execute("DELETE FROM contacts WHERE id=?",[v.id])?;
            ensure!(contacts::put(&tx,id,person,&saved,0)?,"Already saved. Reject the duplicate.");
        }else{
            tx.execute("UPDATE contacts SET status='rejected' WHERE id=?",[v.id])?;
        }
        n+=1;
    }
    let all=contacts::all(&tx,id)?;
    if !all.iter().any(|v|v.status=="pending"){
        let state=if missing(&tx,id)?.is_empty(){"Completed"}else{"Partial"};
        tx.execute("UPDATE enrichment SET state=?,reason='' WHERE company=? AND state IN ('Review','Needs check')",params![state,id])?;
    }
    tx.commit()?;
    Ok(n)
}

#[cfg(test)]
mod tests{
    use super::*;

    #[test]
    fn queue_diagnostics_distinguish_stopped_and_scopes_without_claiming() {
        let db=buyer();
        assert_eq!(queue(&db,&[1],Config::default()).unwrap(),1);
        control(&db,&[1],"Stop").unwrap();
        let diagnostics=diagnostics(&db).unwrap();
        assert_eq!(diagnostics["opportunity"]["Stopped"],1);
        assert!(next(&db,false,10).unwrap().is_empty());
        assert!(next(&db,true,10).unwrap().is_empty());
        let stopped=queue_batch(&db,&[1],Config::default(),"",false).unwrap();
        assert_eq!(stopped.skipped["Stopped. Select Retry"],1);
        let queued=queue_batch(&db,&[1],Config::default(),"batch",true).unwrap();
        assert_eq!(queued.queued,1);
        assert!(next(&db,false,10).unwrap().is_empty());
        assert_eq!(next_in_batch(&db,false,10,"batch").unwrap().len(),1);
    }
    fn buyer()->Db{
        let d=Db::open_memory().unwrap();
        d.conn.execute_batch("INSERT INTO companies(id,name,norm) VALUES(1,'Buyer','BUYER');
            INSERT INTO records(importer_co,importer_country,hs_code,trade_date) VALUES(1,'India','1006','2026-01-02');").unwrap();
        d.manual_value(1,0,0,"website","https://buyer.example").unwrap();
        d
    }
    fn submission(name:&str)->Submission{
        serde_json::from_value(json!({"company_id":1,"name":name,"country":"India","match_by":"domain","evidence":"buyer.example",
            "values":[{"kind":"email","value":"person@buyer.example","source_url":"https://buyer.example/team","source_type":"official","person":"Person","designation":"Owner"}]})).unwrap()
    }
    #[test]
    fn resume_review_promote_and_export(){
        let db=buyer();
        assert_eq!(queue(&db,&[1,1],Config::default()).unwrap(),1);
        let old=next(&db,false,10).unwrap();
        assert_eq!(old.len(),1);
        assert!(next(&db,false,10).unwrap().is_empty());
        control(&db,&[1],"Pause").unwrap();
        assert!(next(&db,false,10).unwrap().is_empty());
        control(&db,&[1],"Resume").unwrap();
        let new=next(&db,false,10).unwrap();
        assert!(submit(&db,old[0]["job_id"].as_str().unwrap(),submission("Buyer")).is_err());
        let lease=new[0]["job_id"].as_str().unwrap();
        assert_eq!(submit(&db,lease,submission("Buyer")).unwrap(),"Review");
        assert!(submit(&db,lease,submission("Buyer")).is_err());
        assert!(db.list_people(1).unwrap().is_empty());
        assert_eq!(review(&db,1,None,true).unwrap(),1);
        assert_eq!(db.list_people(1).unwrap()[0].email,"person@buyer.example");
        db.add_selected(&[1]).unwrap();
        assert!(list(&db,false).unwrap().is_empty());
        assert_eq!(list(&db,true).unwrap().len(),1);
        assert_eq!(queue(&db,&[1],Config::default()).unwrap(),0);
        assert_eq!(queue(&db,&[1],Config{force:true,..Default::default()}).unwrap(),1);
        let again=next(&db,true,1).unwrap();
        submit(&db,again[0]["job_id"].as_str().unwrap(),submission("Buyer")).unwrap();
        assert_eq!(contacts::all(&db.conn,1).unwrap().len(),2);
        assert_eq!(db.list_contacts(1).unwrap()[0].value,"https://buyer.example");
        for ext in ["csv","xlsx"]{
            let file=std::env::temp_dir().join(format!("td-directory-{}.{ext}",std::process::id()));
            assert_eq!(crate::export::directory(&db,true,&[],&file).unwrap(),1);
            assert!(file.metadata().unwrap().len()>100);
            std::fs::remove_file(file).unwrap();
        }
    }
    #[test]
    fn wrong_company_stays_out_of_approved_contacts(){
        let db=buyer();
        queue(&db,&[1],Config::default()).unwrap();
        let jobs=next(&db,false,10).unwrap();
        let lease=jobs[0]["job_id"].as_str().unwrap();
        let mut b=submission("Buyer");
        b.values[0].source_url.clear();
        assert!(submit(&db,lease,b).is_err());
        assert_eq!(submit(&db,lease,submission("Wrong company")).unwrap(),"Needs check");
        assert_eq!(review(&db,1,None,true).unwrap(),0);
        assert!(db.list_people(1).unwrap().is_empty());
        assert_eq!(db.list_contacts(1).unwrap().len(),1);
    }
}
