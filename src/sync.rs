//! One Windows database paired with a private Cloudflare Worker. CRM sync and filtered SQLite snapshots.
//! No HTTP request runs while a SQLite write transaction is open.
use crate::{db::Db,contacts::{self,Value}};
use anyhow::{ensure,Context,Result};
use reqwest::{Client,RequestBuilder};
use rusqlite::{params, Connection};
use serde::{Serialize,Deserialize};
use serde_json::json;
use std::time::Duration;

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Default)]
struct Person { #[serde(default)] values:Vec<Value>, name:String, role:String, phone:String, email:String }
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
struct Task { due:String, note:String, done:bool }
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
struct Activity { at:String, kind:String, text:String }
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Default)]
pub struct Lead {
    #[serde(default)] schema:u32, #[serde(default)] general:Vec<Value>,
    pub name:String, status:String, notes:String, summary:String,
    people:Vec<Person>, tasks:Vec<Task>, activities:Vec<Activity>,
}
#[derive(Clone,Deserialize)]
struct Remote { key:String,rev:i64,body:Lead }

fn prepare_backup(copy:&Connection)->Result<()>{
    copy.execute_batch("PRAGMA journal_mode=DELETE;
        CREATE TEMP TABLE keep_leads AS SELECT id FROM companies WHERE lead_status<>'' AND merged_into IS NULL;
        DELETE FROM contacts WHERE status<>'approved' OR company_id NOT IN (SELECT id FROM keep_leads);
        DELETE FROM people WHERE company_id NOT IN (SELECT id FROM keep_leads);
        DELETE FROM activities WHERE company_id NOT IN (SELECT id FROM keep_leads);
        DELETE FROM tasks WHERE company_id NOT IN (SELECT id FROM keep_leads);
        DELETE FROM companion WHERE company_id NOT IN (SELECT id FROM keep_leads);
        DELETE FROM agent_requests; DELETE FROM enrichment; DELETE FROM detail_contact_candidate;
        UPDATE detail_contact_scan SET last_record=0; DROP TABLE keep_leads; VACUUM;")?;
    Ok(())
}
fn restore_value(c:&Connection,co:i64,pid:i64,v:&Value)->Result<()>{
    ensure!(v.status=="approved" && matches!(v.source.as_str(),"manual"|"web"|"trade"),"Invalid contact");
    ensure!(contacts::put(c,co,pid,v,0)?,"Duplicate contact");
    Ok(())
}
fn snapshot(c:&Connection,id:i64)->Result<Lead> {
    let mut lead=c.query_row("SELECT name,lead_status,coalesce(notes,'') FROM companies WHERE id=? AND merged_into IS NULL AND lead_status<>''",
        [id], |r|Ok(Lead{name:r.get(0)?,status:r.get(1)?,notes:r.get(2)?,..Default::default()}))?;
    lead.summary=c.query_row("SELECT count(*),coalesce(max(trade_date),''),coalesce(sum(kg),0.0) FROM records WHERE importer_co=? AND hidden=0 AND is_sample=0",[id],
        |r|Ok(format!("{} shipments • {:.1} kg • latest {}",r.get::<_,i64>(0)?,r.get::<_,f64>(2)?,r.get::<_,String>(1)?)))?;
    lead.schema=2;
    let values=contacts::all(c,id)?;
    let approved=|pid| values.iter().filter(|v|v.person==pid && v.status=="approved")
        .map(|v|Value{id:0,person:0,candidate:String::new(),designation:String::new(),..v.clone()}).collect::<Vec<_>>();
    lead.general=approved(0);
    lead.people=c.prepare("SELECT id,name,role FROM people WHERE company_id=? ORDER BY id")?
        .query_map([id],|r|{
            let values=approved(r.get::<_,i64>(0)?);
            let first=|k:&str|values.iter().find(|v|v.kind==k).map(|v|v.value.clone()).unwrap_or_default();
            Ok(Person{name:r.get(1)?,role:r.get(2)?,phone:first("phone"),email:first("email"),values})
        })?.collect::<rusqlite::Result<_>>()?;
    lead.tasks=c.prepare("SELECT due,note,done FROM tasks WHERE company_id=? ORDER BY id")?
        .query_map([id],|r|Ok(Task{due:r.get(0)?,note:r.get(1)?,done:r.get(2)?}))?.collect::<rusqlite::Result<_>>()?;
    lead.activities=c.prepare("SELECT at,kind,text FROM activities WHERE company_id=? ORDER BY id")?
        .query_map([id],|r|Ok(Activity{at:r.get(0)?,kind:r.get(1)?,text:r.get(2)?}))?.collect::<rusqlite::Result<_>>()?;
    Ok(lead)
}

#[derive(Clone)]
pub struct Conflict { id:i64, pub local:Lead, remote:Remote }
impl Conflict {
    pub fn compare(&self)->String {
        format!("Windows\n{}\n\nCloud\n{}",serde_json::to_string_pretty(&self.local).unwrap_or_default(),
            serde_json::to_string_pretty(&self.remote.body).unwrap_or_default())
    }
    pub fn resolve(&self,db:&Db,use_cloud:bool)->Result<()> {
        let tx=db.conn.unchecked_transaction()?;
        ensure!(snapshot(&tx,self.id)?==self.local,"Local changes detected. Sync again.");
        let b=&self.remote.body;
        if use_cloud {
            ensure!(crate::db::STATUSES.contains(&b.status.as_str()) && !b.name.trim().is_empty(),"Invalid CRM data");
            tx.execute("UPDATE companies SET name=?1,lead_status=?2,notes=?3 WHERE id=?4",params![b.name,b.status,b.notes,self.id])?;
            ensure!(b.schema==2,"Older cloud edit. Compare versions and merge on Windows first.");
            tx.execute("DELETE FROM contacts WHERE company_id=? AND status='approved'",[self.id])?;
            // Keep row IDs on edits. The companion appends, and never reorders, child rows.
            for (table,count) in [("people",b.people.len()),("tasks",b.tasks.len()),("activities",b.activities.len())] {
                let ids=tx.prepare(&format!("SELECT id FROM {table} WHERE company_id=? ORDER BY id"))?
                    .query_map([self.id],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                for id in ids.iter().skip(count) { tx.execute(&format!("DELETE FROM {table} WHERE id=?"),[id])?; }
                for i in 0..count {
                    let existing=ids.get(i);
                    match table {
                        "people" => {
                            let p=&b.people[i];
                            tx.execute("INSERT INTO people(id,company_id,name,role,email,phone) VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET name=excluded.name,role=excluded.role,email=excluded.email,phone=excluded.phone",
                                params![existing,self.id,p.name,p.role,"",""])?;
                            let pid=existing.copied().unwrap_or_else(||tx.last_insert_rowid());
                            for v in &p.values {restore_value(&tx,self.id,pid,v)?;}
                        },
                        "tasks" => {
                            let t=&b.tasks[i];
                            chrono::NaiveDate::parse_from_str(&t.due,"%Y-%m-%d")?;
                            tx.execute("INSERT INTO tasks(id,company_id,due,note,done) VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET due=excluded.due,note=excluded.note,done=excluded.done",
                                params![existing,self.id,t.due,t.note,t.done])?;
                        },
                        _ => {
                            let a=&b.activities[i];
                            tx.execute("INSERT INTO activities(id,company_id,at,kind,text) VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET at=excluded.at,kind=excluded.kind,text=excluded.text",
                                params![existing,self.id,a.at,a.kind,a.text])?;
                        }
                    }
                }
            }
            for v in &b.general {
                if v.kind!="person" || b.people.iter().any(|p|p.name.eq_ignore_ascii_case(&v.value)){
                    restore_value(&tx,self.id,0,v)?;
                }
            }
        }
        ensure!(tx.execute("UPDATE companion SET version=?,baseline=? WHERE company_id=? AND remote_id=? AND version<?",
            params![self.remote.rev,serde_json::to_string(b)?,self.id,self.remote.key,self.remote.rev])?==1,"Stale version. Sync again.");
        tx.commit()?;
        Ok(())
    }
}

#[derive(Default)]
pub struct Session {
    pub project:String, pub password:String, pub backup_now:bool, pub backup_status:String,
    owner:String, source:String,last_state:String, last_backup_try:i64,
}
impl Session {
    fn url(&self,path:&str)->String {format!("{}/v1/{path}",self.project)}
    fn headers(&self,r:RequestBuilder)->RequestBuilder {
        r.header("X-Trade-Schema","2").header("X-Workspace",&self.owner).header("X-Source",&self.source).bearer_auth(&self.password)
    }
    pub async fn sync(&mut self,state:String)->Result<Vec<Conflict>> {
        self.project=self.project.trim().trim_end_matches('/').to_string();
        self.password=self.password.trim().to_string();
        ensure!(regex::Regex::new(r"^https://[a-z0-9-]+[.][a-z0-9-]+[.]workers[.]dev$")?.is_match(&self.project),"Enter the HTTPS workers.dev URL");
        ensure!(regex::Regex::new("^[a-f0-9]{64}$")?.is_match(&self.password),"Enter the Windows pairing key");
        let client=Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(30)).build()?;
        if self.owner.is_empty() {
            let v:serde_json::Value=client.get(self.url("session")).bearer_auth(&self.password).send().await?.error_for_status()?.json().await?;
            ensure!(v["contacts"]==2,"Upgrade the Cloudflare Worker to 3.2 first");
            ensure!(v["role"]=="windows","Use the Windows pairing key");
            self.owner=v["owner"].as_str().context("Missing workspace")?.to_owned();
        }
        let db=Db{conn:Connection::open(crate::settings::db_path())?};
        let c=&db.conn;
        c.busy_timeout(Duration::from_secs(6))?;
        let account=format!("{}/{}",self.project,self.owner);
        let (source,existing):(String,Option<String>)=c.query_row("SELECT source,workspace FROM td_local WHERE id=1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(existing.as_ref().is_none_or(|x|x==&account),"Database paired to a different account. No data uploaded.");
        self.source=source;
        let bound:serde_json::Value=self.headers(client.post(self.url("bind"))).json(&json!({"source":self.source})).send().await?.error_for_status()?.json().await?;
        if existing.is_none() {
            let tx=c.unchecked_transaction()?;
            tx.execute("UPDATE td_local SET workspace=? WHERE id=1",[&account])?;
            // Legacy revision numbers belong to the previous service only.
            tx.execute("UPDATE companion SET version=0,baseline='{}'",[])?;
            tx.commit()?;
        }
        if self.last_state!=state {
            self.headers(client.post(self.url("status")))
                .json(&json!({"state":state})).send().await?.error_for_status()?;
            self.last_state.clone_from(&state);
        }
        c.execute("INSERT OR IGNORE INTO companion(company_id) SELECT id FROM companies WHERE merged_into IS NULL AND lead_status<>''",[])?;
        let mut remote=std::collections::HashMap::new();
        loop {
            let path=format!("leads?offset={}",remote.len());
            let rows:Vec<Remote>=self.headers(client.get(self.url(&path))).send().await?.error_for_status()?.json().await?;
            let n=rows.len();
            for row in rows { ensure!(remote.insert(row.key.clone(),row).is_none(),"Remote list changed. Retry sync."); }
            if n<40 {break;}
        }
        let local=c.prepare("SELECT company_id,remote_id,version,baseline FROM companion JOIN companies ON companies.id=company_id WHERE merged_into IS NULL AND lead_status<>''")?
            .query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut conflicts=vec![];
        for (id,k,version,baseline) in local {
            let tx=c.unchecked_transaction()?;
            let body=snapshot(&tx,id)?;
            tx.commit()?;
            let clean=version>0 && serde_json::from_str::<Lead>(&baseline)?==body;
            if let Some(row)=remote.remove(&k) {
                ensure!(row.rev>=version,"Cloud version rolled back. Check backup.");
                if row.rev>version {
                    let same=body==row.body;
                    let current=row.body.schema==2;
                    let conflict=Conflict{id,local:body,remote:row};
                    if (clean && current) || same { conflict.resolve(&db,!same)?; } else {conflicts.push(conflict);}
                    continue;
                }
            } else { ensure!(version==0,"Missing remote lead. Check account and backup."); }
            if !clean {
                let rev:i64=self.headers(client.post(self.url("leads")))
                    .json(&json!({"k":k,"base":version,"payload":body})).send().await?.error_for_status()?.json().await?;
                ensure!(rev>0,"Another device saved a change. Sync again for review.");
                c.execute("UPDATE companion SET version=?,baseline=? WHERE company_id=? AND version=?",
                    params![rev,serde_json::to_string(&body)?,id,version])?;
            }
        }
        let now=chrono::Utc::now().timestamp();
        let saved=bound["saved_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok());
        let due=saved.as_ref().is_none_or(|v|now-v.timestamp()>=86400);
        if self.backup_now || (due && now-self.last_backup_try>=1800 && !state.starts_with("Page ") && state!="Collecting") {
            self.backup_now=false;
            self.last_backup_try=now;
            self.backup_status=match self.backup(&client,&db).await {
                Ok(rows)=>format!("D1 backup complete • {rows} trade records • {}",chrono::Local::now().format("%F %R")),
                Err(e)=>format!("Backup failed. CRM sync remains enabled. {e}"),
            };
        } else if self.backup_status.is_empty() {
            self.backup_status=format!("Last D1 backup: {}",bound["saved_at"].as_str().unwrap_or("pending"));
        }
        Ok(conflicts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_edit_and_racing_desktop_change() {
        let db=Db::open_memory().unwrap();
        db.conn.execute_batch("INSERT INTO companies(id,name,norm,lead_status) VALUES(1,'Buyer','buyer','New prospect');
        INSERT INTO companion(company_id,remote_id) VALUES(1,'local')").unwrap();
        let before=snapshot(&db.conn,1).unwrap();
        let mut phone=before.clone();
        phone.general.push(Value::manual("website","https://buyer.example"));
        phone.people.push(Person{name:"A".into(),email:"owner@buyer.example".into(),values:vec![Value::manual("phone","+12025550101"),Value::manual("email","owner@buyer.example"),Value::manual("email","second@buyer.example")],phone:"+12025550101".into(),..Default::default()});
        let change=Conflict{id:1,local:before,remote:Remote{key:"local".into(),rev:1,body:phone.clone()}};
        change.resolve(&db,true).unwrap();
        assert_eq!(snapshot(&db.conn,1).unwrap(),phone);
        db.set_status(1,"Replied").unwrap();
        assert!(change.resolve(&db,true).is_err());
        assert_eq!(snapshot(&db.conn,1).unwrap().status,"Replied");
    }
}

impl Session {
    async fn backup(&self,client:&Client,db:&Db)->Result<i64> {
        use std::io::Read;
        let generation=format!("{:032x}",rand::random::<u128>());
        let file=crate::settings::data_dir().join(format!(".snapshot-{generation}.sqlite"));
        struct Clean(std::path::PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) { let _=std::fs::remove_file(&self.0); }
        }
        let _cleanup=Clean(file.clone());
        db.backup_to(&file)?;
        {
            let copy=Connection::open(&file)?;
            prepare_backup(&copy)?;
        }
        let url=|p:&str|self.url(&format!("backup/{p}?generation={generation}"));
        let send=|p:&str|self.headers(client.post(url(p)));
        let mut f=std::fs::File::open(&file)?;
        let bytes=f.metadata()?.len();
        send("start").send().await?.error_for_status()?;
        let mut parts=0;
        let mut buf=vec![0u8;512*1024];
        loop {
            let n=f.read(&mut buf)?;
            if n==0 {break;}
            self.headers(client.post(format!("{}&part={parts}",url("part"))))
                .body(buf[..n].to_vec()).send().await?.error_for_status()?;
            parts+=1;
        }
        // Derive the queryable trade table from exactly the same point-in-time copy.
        let c=Connection::open_with_flags(&file,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let count:i64=c.query_row("SELECT count(*) FROM records",[],|r|r.get(0))?;
        let mut q=c.prepare("SELECT * FROM records ORDER BY id")?;
        let names=q.column_names().iter().map(|x|x.to_string()).collect::<Vec<_>>();
        let mut rows=q.query([])?;
        let mut batch=String::from("[");
        while let Some(row)=rows.next()? {
            use rusqlite::types::ValueRef;
            let mut record=serde_json::Map::new();
            for (i,key) in names.iter().enumerate() {
                let v=match row.get_ref(i)? {
                    ValueRef::Integer(n)=>json!(n),
                    ValueRef::Real(n)=>json!(n),
                    ValueRef::Text(v)=>json!(std::str::from_utf8(v)?),
                    ValueRef::Null=>serde_json::Value::Null,
                    ValueRef::Blob(_)=>anyhow::bail!("Unexpected binary shipment column"),
                };
                record.insert(key.clone(),v);
            }
            let line=serde_json::to_string(&record)?;
            ensure!(line.len()<1_500_000,"Shipment exceeds the cloud row limit");
            if batch.len()>1 && batch.len()+line.len()>512*1024 {
                batch.push(']');
                send("shipments").body(batch).send().await?.error_for_status()?;
                batch="[".into();
            }
            if batch.len()>1 {batch.push(',');}
            batch.push_str(&line);
        }
        if batch.len()>1 {
            batch.push(']');
            send("shipments").body(batch).send().await?.error_for_status()?;
        }
        send("finish").json(&json!({"rows":count,"parts":parts,"bytes":bytes})).send().await?.error_for_status()?;
        Ok(count)
    }
}
impl Session { pub fn owner_missing(&self)->bool { self.owner.is_empty() } }

#[test]
fn backup_excludes_local_enrichment(){
    let db=Db::open_memory().unwrap();
    db.conn.execute_batch("INSERT INTO companies(id,name,norm,lead_status) VALUES(1,'Lead','lead','New prospect'),(2,'Local','local','');
        INSERT INTO people(company_id,name) VALUES(2,'Private');
        INSERT INTO contacts(company_id,kind,value,status) VALUES(1,'address','Visible','approved'),(1,'address','Pending','pending'),(2,'address','Private','approved');
        INSERT INTO enrichment(company,state) VALUES(2,'Running');
        INSERT INTO activities(company_id,text) VALUES(2,'Private');
        INSERT INTO agent_requests(action) VALUES('export');").unwrap();
    prepare_backup(&db.conn).unwrap();
    for table in ["people","enrichment","agent_requests","activities"]{
        assert_eq!(db.conn.query_row(&format!("SELECT count(*) FROM {table}"),[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    assert_eq!(contacts::all(&db.conn,1).unwrap().len(),1);
    assert!(contacts::all(&db.conn,2).unwrap().is_empty());
}
