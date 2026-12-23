//! contacts is the single value store. Legacy people.email and phone are retained
//! for upgrade recovery only. All readers use approved contact rows.
use crate::db::{Db,Person};
use anyhow::{ensure,bail,Result};
use rusqlite::{Connection,params};
use serde::{Serialize,Deserialize};
use std::sync::LazyLock;
use regex::Regex;

#[derive(Debug,Clone,Default,PartialEq,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct Value {
    #[serde(skip)] pub id:i64,
    #[serde(skip)] pub person:i64,
    pub kind:String, pub value:String, pub source:String, pub url:String, pub date:String,
    pub confidence:String, pub status:String,
    #[serde(skip)] pub candidate:String, #[serde(skip)] pub designation:String,
}
pub fn today()->String {chrono::Local::now().format("%F").to_string()}
impl Value {
    pub fn manual(k:&str,v:&str)->Self {
        Self{kind:k.into(),value:v.trim().into(),source:"manual".into(),date:today(),status:"approved".into(),..Self::default()}
    }
}
static MAIL:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i)^[a-z0-9_+.%'-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,63}$").unwrap());
pub fn public_link(v:&str)->bool {
    reqwest::Url::parse(v).is_ok_and(|u|matches!(u.scheme(),"http"|"https") && u.username().is_empty() && u.password().is_none()
        && u.domain().is_some_and(|d|d.contains('.') && !d.ends_with(".local") && !d.ends_with(".localhost")))
}
pub fn normalize(k:&str,v:&str)->Result<String>{
    let s=v.trim();
    ensure!(!s.is_empty() && s.len()<=2000 && !s.eq_ignore_ascii_case("N/A") && !s.chars().any(char::is_control),"Empty or invalid value");
    match k {
        "email"=>ensure!(s.len()<=254 && MAIL.is_match(s) && !s.contains("..") && !s.starts_with('.') && !s.contains(".@"),"Invalid email"),
        "phone"=>{
            let digits:String=s.chars().filter(char::is_ascii_digit).collect();
            ensure!((7..=15).contains(&digits.len()) && s.trim_start_matches('+').chars().all(|c|c.is_ascii_digit() || " ()-.".contains(c)) && !s.starts_with("++") && digits.bytes().any(|b|b!=b'0'),"Invalid phone number");
            return Ok(digits.strip_prefix("00").unwrap_or(&digits).to_owned())
        }
        "website"=>ensure!(public_link(s) || public_link(&format!("https://{s}")) && !s.contains("://"),"Invalid website"),
        "address"|"person"|"other"=>{},
        _=>bail!("Unsupported contact field")
    }
    let folded=s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    Ok(if k=="website"{folded.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').into()}else{folded})
}

pub fn all(c:&Connection,co:i64)->Result<Vec<Value>> {
    let mut q=c.prepare("SELECT id,person_id,kind,value,source,url,observed,confidence,status,candidate,designation FROM contacts WHERE company_id=? ORDER BY source='manual' DESC,id")?;
    let out=q.query_map([co],|r|Ok(Value{id:r.get(0)?,person:r.get(1)?,kind:r.get(2)?,value:r.get(3)?,source:r.get(4)?,url:r.get(5)?,date:r.get(6)?,confidence:r.get(7)?,status:r.get(8)?,candidate:r.get(9)?,designation:r.get(10)?}))?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}
pub fn put(c:&Connection,co:i64,pid:i64,v:&Value,job:i64)->Result<bool>{
    let norm=normalize(&v.kind,&v.value)?;
    ensure!(co>0 && c.query_row("SELECT EXISTS(SELECT 1 FROM companies WHERE id=? AND merged_into IS NULL)",[co],|r|r.get::<_,bool>(0))?,"Company missing or merged");
    if pid!=0 {
        ensure!(c.query_row("SELECT EXISTS(SELECT 1 FROM people WHERE company_id=? AND id=?)",params![co,pid],|r|r.get::<_,bool>(0))?,"Wrong company");
        ensure!(matches!(v.kind.as_str(),"email"|"phone"),"Only emails and phones belong to a person");
    }
    if v.source=="web"{ensure!(public_link(&v.url),"Missing public source link");}
    let duplicate:i64=c.query_row("SELECT count(*) FROM contacts WHERE company_id=?1 AND kind=?2 AND norm=?3 AND (person_id=?4 OR ?5='trade' OR ?6='pending') AND (status='approved' OR ?6='pending')",params![co,v.kind,norm,pid,v.source,v.status],|r|r.get(0))?;
    if duplicate>0 {return Ok(false)}
    if pid>0 && v.status=="approved" {
        let count:i64=c.query_row("SELECT count(*) FROM contacts WHERE person_id=? AND kind=? AND status='approved'",params![pid,v.kind],|r|r.get(0))?;
        ensure!(count<if v.kind=="email"{4}else{3},"Limit is four emails or three phones per person");
    }
    c.execute("INSERT INTO contacts(company_id,person_id,kind,value,norm,source,url,observed,confidence,status,candidate,designation,job) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![co,pid,v.kind,v.value.trim(),norm,v.source,v.url,v.date,v.confidence,v.status,v.candidate,v.designation,job])?;
    Ok(true)
}

pub fn migrate(c:&Connection)->Result<()> {
    if c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='contact_schema')",[],|r|r.get::<_,bool>(0))?{return Ok(())}
    let tx=c.unchecked_transaction()?;
    tx.execute_batch(include_str!("v320.sql"))?;
    let old=tx.prepare("SELECT id,coalesce(kind,'other'),coalesce(value,'') FROM contacts")?.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (id,k,s) in old {
        let key=normalize(&k,&s).unwrap_or_else(|_|s.to_lowercase());
        tx.execute("UPDATE contacts SET norm=?,observed=?,source='manual' WHERE id=?",params![key,today(),id])?;
    }
    tx.execute_batch("INSERT INTO people(company_id,name) SELECT company_id,trim(value) FROM contacts v
        WHERE kind='person' AND trim(value)<>'' AND NOT EXISTS(SELECT 1 FROM people p WHERE p.company_id=v.company_id AND lower(p.name)=lower(trim(v.value)))
        GROUP BY company_id,lower(trim(value))")?;
    let people=tx.prepare("SELECT id,company_id,coalesce(email,''),coalesce(phone,'') FROM people")?.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (id,co,email,phone) in people {
        for (k,v) in [("email",email),("phone",phone)] {
            if v.trim().is_empty(){continue;}
            let key=normalize(k,&v).unwrap_or_else(|_|v.to_lowercase());
            tx.execute("INSERT INTO contacts(company_id,person_id,kind,value,norm,observed) VALUES(?,?,?,?,?,?)",params![co,id,k,v,key,today()])?;
        }
    }
    trade(&tx,None)?;
    crate::detail::index(&tx,None)?;
    tx.commit()?;
    Ok(())
}

impl Db {
    pub fn manual_value(&self,co:i64,pid:i64,id:i64,k:&str,v:&str)->Result<()> {
        let tx=self.conn.unchecked_transaction()?;
        if id>0 {ensure!(tx.execute("DELETE FROM contacts WHERE company_id=? AND id=? AND status='approved'",params![co,id])?==1,"Value changed. Refresh first");}
        ensure!(put(&tx,co,pid,&Value::manual(k,v),0)?,"Already saved");
        tx.commit()?;
        Ok(())
    }
    pub fn save_person(&self,co:i64,p:&Person)->Result<()>{
        ensure!(!p.name.trim().is_empty(),"Name required");
        let tx=self.conn.unchecked_transaction()?;
        let id=if p.id==0 {
            ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM people WHERE company_id=? AND lower(trim(name))=lower(?))",params![co,p.name.trim()],|r|r.get::<_,bool>(0))?,"Person exists. Edit their contact values.");
            tx.execute("INSERT INTO people(company_id,name,role) VALUES(?,?,?)",params![co,p.name.trim(),p.role.trim()])?;
            tx.last_insert_rowid()
        } else {
            ensure!(tx.execute("UPDATE people SET name=?,role=? WHERE company_id=? AND id=?",params![p.name.trim(),p.role.trim(),co,p.id])?==1,"Person changed");
            p.id
        };
        for (k,v) in [("email",&p.email),("phone",&p.phone)] {
            let old=all(&tx,co)?.into_iter().find(|x|x.person==id && x.kind==k && x.status=="approved");
            if old.as_ref().map(|x|x.value.as_str()).unwrap_or("")==v.trim(){continue;}
            if let Some(o)=old {tx.execute("DELETE FROM contacts WHERE id=?",[o.id])?;}
            if !v.trim().is_empty() {ensure!(put(&tx,co,id,&Value::manual(k,v),0)?,"Duplicate value");}
        }
        self.log_activity(co,if p.id==0{"Contact added"}else{"Contact edited"},p.name.trim())?;
        tx.commit()?;
        Ok(())
    }
}

pub fn trade(c:&Connection,search:Option<(i64,i64)>)->Result<usize>{
    let (sid,page)=search.unwrap_or((0,0));
    let owners=c.prepare("SELECT id,owner FROM contact_owner")?.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<std::collections::HashMap<_,_>>>()?;
    let mut q=c.prepare(if sid==0 {"SELECT exporter_co,importer_co,raw_json FROM records WHERE ?1=0 AND ?2=0 AND json_valid(raw_json)"}else{
        "SELECT exporter_co,importer_co,raw_json FROM records WHERE search_id=?1 AND page_no=?2 AND json_valid(raw_json)"})?;
    let mut rows=q.query(params![sid,page])?;
    let mut count=0;
    let mut seen=std::collections::HashSet::new();
    while let Some(r)=rows.next()? {
        let raw:serde_json::Value=serde_json::from_str(&r.get::<_,String>(2)?)?;
        for (side,kind,key) in [(0,"email","Exporter Email"),(0,"phone","Exporter Tel."),(0,"address","Exporter Address"),(1,"email","lmporter Mailbox"),(1,"phone","lmporter Tel."),(1,"address","Importer Address"),(1,"email","Importer Mailbox"),(1,"phone","Importer Tel.")] {
            let Some(&co)=r.get::<_,Option<i64>>(side)?.and_then(|id|owners.get(&id)) else {continue};
            let Some(s)=raw[key].as_str() else {continue};
            for val in s.split(|ch| kind!="address" && matches!(ch,','|';'|'/'|'|'|'\n')) {
                let Ok(norm)=normalize(kind,val) else {continue};
                if !seen.insert((co,kind,norm)){continue;}
                let mut v=Value::manual(kind,val);
                v.source="trade".into();
                if put(c,co,0,&v,0)? { count+=1; }
            }
        }
    }
    Ok(count)
}

#[test]
fn no_overwrite_and_limits(){
    let d=Db::open_memory().unwrap();
    d.conn.execute_batch("INSERT INTO companies(id,name,norm) VALUES(1,'Demo','DEMO'); INSERT INTO people(id,company_id,name) VALUES(1,1,'Buyer');").unwrap();
    for i in 0..4 {d.manual_value(1,1,0,"email",&format!("person{i}@demo.org")).unwrap();}
    assert!(d.manual_value(1,1,0,"email","buyer@demo.org").is_err());
    d.manual_value(1,0,0,"phone","+91 99999 12345").unwrap();
    assert!(d.manual_value(1,0,0,"phone","+919999912345").is_err());
    assert!(d.manual_value(1,0,0,"email","invalid").is_err());
    assert_eq!(all(&d.conn,1).unwrap().len(),5);
}

#[test]
fn mapped_trade_values_are_idempotent(){
    let d=Db::open_memory().unwrap();
    d.conn.execute_batch(r#"INSERT INTO companies(id,name,norm,merged_into) VALUES(1,'Owner','owner',NULL),(2,'Old','old',1),(3,'Earlier','earlier',2),(4,'Seller','seller',NULL);
    INSERT INTO records(importer_co,exporter_co,raw_json) VALUES(3,4,'{"lmporter Mailbox":"buyer@buyer.example","lmporter Tel.":"+91 12345 67890","Exporter Email":"seller@seller.example"}');"#).unwrap();
    assert_eq!(trade(&d.conn,None).unwrap(),3);
    assert_eq!(trade(&d.conn,None).unwrap(),0);
    assert_eq!(d.list_contacts(1).unwrap().len(),2);
    assert_eq!(d.list_contacts(4).unwrap()[0].value,"seller@seller.example");
    assert!(d.list_contacts(3).unwrap().is_empty());
}
