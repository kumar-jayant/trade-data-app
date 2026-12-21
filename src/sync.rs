//! One Windows database paired with one Supabase user. CRM aggregates only.
//! No HTTP request runs while a SQLite write transaction is open.
use crate::db::Db;
use anyhow::{ensure,Context,Result};
use reqwest::{Client,RequestBuilder};
use rusqlite::{params, Connection};
use serde::{Serialize,Deserialize};
use serde_json::json;
use std::time::Duration;

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Default)]
struct Person { name:String, role:String, phone:String, email:String }
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
struct Task { due:String, note:String, done:bool }
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
struct Activity { at:String, kind:String, text:String }
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Default)]
pub struct Lead {
    pub name:String, status:String, notes:String, summary:String,
    people:Vec<Person>, tasks:Vec<Task>, activities:Vec<Activity>,
}
#[derive(Clone,Deserialize)]
struct Remote { key:String,rev:i64,body:Lead }

fn snapshot(c:&Connection,id:i64)->Result<Lead> {
    let mut lead=c.query_row("SELECT name,lead_status,coalesce(notes,'') FROM companies WHERE id=? AND merged_into IS NULL AND lead_status<>''",
        [id], |r|Ok(Lead{name:r.get(0)?,status:r.get(1)?,notes:r.get(2)?,..Default::default()}))?;
    lead.summary=c.query_row("SELECT count(*),coalesce(max(trade_date),''),coalesce(sum(kg),0.0) FROM records WHERE importer_co=? AND hidden=0 AND is_sample=0",[id],
        |r|Ok(format!("{} shipments • {:.1} kg • latest {}",r.get::<_,i64>(0)?,r.get::<_,f64>(2)?,r.get::<_,String>(1)?)))?;
    lead.people=c.prepare("SELECT name,role,phone,email FROM people WHERE company_id=? ORDER BY id")?
        .query_map([id],|r|Ok(Person{name:r.get(0)?,role:r.get(1)?,phone:r.get(2)?,email:r.get(3)?}))?.collect::<rusqlite::Result<_>>()?;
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
                                params![existing,self.id,p.name,p.role,p.email,p.phone])?;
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
        }
        ensure!(tx.execute("UPDATE companion SET version=?,baseline=? WHERE company_id=? AND remote_id=? AND version<?",
            params![self.remote.rev,serde_json::to_string(b)?,self.id,self.remote.key,self.remote.rev])?==1,"Stale version. Sync again.");
        tx.commit()?;
        Ok(())
    }
}

#[derive(Default)]
pub struct Session {
    pub project:String,pub api:String,pub email:String,pub password:String,
    access:String,refresh:String,owner:String,expires:i64,last_state:String,
}
impl Session {
    fn url(&self,path:&str)->String {format!("https://{}.supabase.co/{path}",self.project)}
    fn headers(&self,r:RequestBuilder)->RequestBuilder {
        r.header("apikey",&self.api).bearer_auth(&self.access)
    }
    async fn auth(&mut self,client:&Client)->Result<()> {
        ensure!(self.project.len()==20 && self.project.bytes().all(|b|b.is_ascii_lowercase() || b.is_ascii_digit()),"Invalid project reference");
        ensure!(self.api.starts_with("sb_publishable_"),"A publishable key is required");
        if chrono::Utc::now().timestamp()+120<self.expires {return Ok(())}
        let (grant,body)=if self.refresh.is_empty() {
            ("password",json!({"email":self.email,"password":self.password}))
        } else {("refresh_token",json!({"refresh_token":self.refresh}))};
        let path=format!("auth/v1/token?grant_type={grant}");
        let r=client.post(self.url(&path)).header("apikey",&self.api).json(&body).send().await?.error_for_status()?;
        self.password.clear();
        let data:serde_json::Value=r.json().await?;
        self.owner=data["user"]["id"].as_str().context("Missing user")?.to_owned();
        self.access=data["access_token"].as_str().context("Missing token")?.to_owned();
        self.refresh=data["refresh_token"].as_str().context("Missing refresh token")?.to_owned();
        self.expires=chrono::Utc::now().timestamp()+data["expires_in"].as_i64().unwrap_or(3600);
        Ok(())
    }
    pub async fn sync(&mut self,state:String)->Result<Vec<Conflict>> {
        let client=Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(20)).build()?;
        self.auth(&client).await?;
        let db=Db{conn:Connection::open(crate::settings::db_path())?};
        let c=&db.conn;
        c.busy_timeout(Duration::from_secs(6))?;
        let account=format!("{}/{}",self.project,self.owner);
        c.execute("INSERT OR IGNORE INTO pairing(singleton,owner) VALUES(1,?)",[&account])?;
        ensure!(c.query_row("SELECT owner FROM pairing WHERE singleton=1",[],|r| r.get::<_,String>(0))?==account,
            "Database paired to a different account. No data uploaded.");
        if self.last_state!=state {
            self.headers(client.post(self.url("rest/v1/trade_status?on_conflict=owner_id")))
                .header("Prefer","resolution=merge-duplicates")
                .json(&json!({"owner_id":self.owner,"state":state,"changed":chrono::Utc::now().to_rfc3339()}))
                .send().await?.error_for_status()?;
            self.last_state=state;
        }
        c.execute("INSERT OR IGNORE INTO companion(company_id) SELECT id FROM companies WHERE merged_into IS NULL AND lead_status<>''",[])?;
        let mut remote=std::collections::HashMap::new();
        loop {
            let path=format!("rest/v1/trade_leads?select=key,rev,body&order=key.asc&limit=200&offset={}",remote.len());
            let rows:Vec<Remote>=self.headers(client.get(self.url(&path))).send().await?.error_for_status()?.json().await?;
            let n=rows.len();
            for row in rows { ensure!(remote.insert(row.key.clone(),row).is_none(),"Remote list changed. Retry sync."); }
            if n<200 {break;}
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
                    let conflict=Conflict{id,local:body,remote:row};
                    if clean || same { conflict.resolve(&db,!same)?; } else {conflicts.push(conflict);}
                    continue;
                }
            } else { ensure!(version==0,"Missing remote lead. Check account and backup."); }
            if !clean {
                let rev:i64=self.headers(client.post(self.url("rest/v1/rpc/save_trade_lead")))
                    .json(&json!({"k":k,"base":version,"payload":body})).send().await?.error_for_status()?.json().await?;
                ensure!(rev>0,"Another device saved a change. Sync again for review.");
                c.execute("UPDATE companion SET version=?,baseline=? WHERE company_id=? AND version=?",
                    params![rev,serde_json::to_string(&body)?,id,version])?;
            }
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
        phone.people.push(Person{name:"A".into(),phone:"123".into(),..Default::default()});
        let change=Conflict{id:1,local:before,remote:Remote{key:"local".into(),rev:1,body:phone.clone()}};
        change.resolve(&db,true).unwrap();
        assert_eq!(snapshot(&db.conn,1).unwrap(),phone);
        db.set_status(1,"Replied").unwrap();
        assert!(change.resolve(&db,true).is_err());
        assert_eq!(snapshot(&db.conn,1).unwrap().status,"Replied");
    }
}
