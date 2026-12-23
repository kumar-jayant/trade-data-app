use crate::{contacts, db::Db};
use anyhow::{ensure, Result};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::LazyLock;

static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"(?i)[a-z0-9_+.%'-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,63}"
).unwrap());
static PHONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"(?i)\b(?:tel(?:ephone)?|phone|mobile|whatsapp)\.?\s*[:=]?\s*(\+?[0-9(][0-9(). -]{5,26}[0-9])"
).unwrap());
static WEBSITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r#"(?i)\b(?:https?://|www\.)[^\s<>"',;]+"#
).unwrap());

fn values(detail: &str) -> Vec<(&'static str, &str, String)> {
    EMAIL.find_iter(detail).map(|m| ("email", m.as_str()))
        .chain(PHONE.captures_iter(detail).map(|m| ("phone", m.get(1).unwrap().as_str())))
        .chain(WEBSITE.find_iter(detail).map(|m| ("website", m.as_str().trim_end_matches(['.', ')', ']']))))
        .filter_map(|(kind, value)| contacts::normalize(kind, value).ok().map(|key| (kind, value, key)))
        .collect()
}

pub fn index_page(c: &Connection, search: i64, page: i64) -> Result<usize> {
    index(c, "search_id=?1 AND page_no=?2", params![search, page])
}

fn index(c: &Connection, filter: &str, args: impl rusqlite::Params) -> Result<usize> {
    let mut statement = c.prepare(&format!("SELECT id,coalesce(detail,'') FROM records WHERE {filter}"))?;
    let mut rows = statement.query(args)?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let detail: String = row.get(1)?;
        for (kind, value, norm) in values(&detail) {
            count += c.execute("INSERT OR IGNORE INTO detail_contact_candidate(record_id,kind,value,norm) VALUES(?,?,?,?)",
                params![id,kind,value,norm])?;
        }
    }
    Ok(count)
}

pub fn backfill(db: &Db, limit: i64, restart: bool) -> Result<(usize, bool)> {
    let tx = rusqlite::Transaction::new_unchecked(&db.conn, rusqlite::TransactionBehavior::Immediate)?;
    let last = if restart { 0 } else { tx.query_row("SELECT last_record FROM detail_contact_scan WHERE id=1", [], |r| r.get(0))? };
    let end: Option<i64> = tx.query_row(
        "SELECT max(id) FROM (SELECT id FROM records WHERE id>? ORDER BY id LIMIT ?)",
        params![last,limit], |r| r.get(0))?;
    let count = if let Some(end) = end {
        let count = index(&tx, "id>? AND id<=?", params![last,end])?;
        tx.execute("UPDATE detail_contact_scan SET last_record=? WHERE id=1", [end])?;
        count
    } else { 0 };
    tx.commit()?;
    Ok((count,end.is_none()))
}

pub struct Candidate {
    pub id: i64,
    pub record: i64,
    pub kind: String,
    pub value: String,
    pub buyer: Option<(i64,String)>,
    pub seller: Option<(i64,String)>,
}

pub fn pending(db: &Db, after: i64) -> Result<Vec<Candidate>> {
    let mut statement = db.conn.prepare("SELECT dc.id,dc.record_id,dc.kind,dc.value,b.id,b.name,s.id,s.name
        FROM detail_contact_candidate dc JOIN records r ON r.id=dc.record_id
        LEFT JOIN contact_owner bo ON bo.id=r.importer_co LEFT JOIN companies b ON b.id=bo.owner
        LEFT JOIN contact_owner so ON so.id=r.exporter_co LEFT JOIN companies s ON s.id=so.owner
        WHERE dc.status='pending' AND dc.id>? ORDER BY dc.id LIMIT 100")?;
    let items=statement.query_map([after], |r| {
        Ok(Candidate {
            id:r.get(0)?, record:r.get(1)?, kind:r.get(2)?, value:r.get(3)?,
            buyer:r.get::<_,Option<i64>>(4)?.zip(r.get(5)?),
            seller:r.get::<_,Option<i64>>(6)?.zip(r.get(7)?),
        })
    })?.collect::<rusqlite::Result<_>>()?;
    Ok(items)
}

pub fn review(db: &Db, id: i64, company: Option<i64>) -> Result<bool> {
    let tx=rusqlite::Transaction::new_unchecked(&db.conn,rusqlite::TransactionBehavior::Immediate)?;
    let candidate=tx.query_row("SELECT dc.kind,dc.value,dc.norm,bo.owner,so.owner
        FROM detail_contact_candidate dc JOIN records r ON r.id=dc.record_id
        LEFT JOIN contact_owner bo ON bo.id=r.importer_co LEFT JOIN contact_owner so ON so.id=r.exporter_co
        WHERE dc.id=? AND dc.status='pending'",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,
            r.get::<_,String>(2)?,r.get::<_,Option<i64>>(3)?,r.get::<_,Option<i64>>(4)?))).optional()?;
    let Some((kind,value,norm,buyer,seller))=candidate else {return Ok(false)};
    if let Some(company)=company {
        ensure!(buyer==Some(company)||seller==Some(company),"Company ownership changed. Refresh and review again.");
        let mut contact=contacts::Value::manual(&kind,&value);
        contact.source="trade".into();
        contacts::put(&tx,company,0,&contact,0)?;
        let saved:Option<i64>=tx.query_row("SELECT id FROM contacts WHERE company_id=? AND kind=? AND norm=? AND status='approved' LIMIT 1",
            params![company,kind,norm],|r|r.get(0)).optional()?;
        ensure!(saved.is_some(),"A previous review already rejected this contact");
        tx.execute("UPDATE detail_contact_candidate SET status='approved', company_id=?, contact_id=?, reviewed_at=unixepoch() WHERE id=?",
            params![company,saved,id])?;
    } else {
        tx.execute("UPDATE detail_contact_candidate SET status='rejected', reviewed_at=unixepoch() WHERE id=?",[id])?;
    }
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_multiple_contacts_and_ignores_shipment_numbers() {
        let found=values("HS 123456789 Shipment 555555555 a@example.com b@example.com Phone: +91 (123) 456-7890 www.example.com.");
        assert_eq!(found.iter().map(|(kind,_,_)|*kind).collect::<Vec<_>>(),["email","email","phone","website"]);
        assert_eq!(found[2].2,"911234567890");
    }
}
