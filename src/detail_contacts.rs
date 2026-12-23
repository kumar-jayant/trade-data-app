use crate::{contacts, db::Db};
use anyhow::{ensure, Result};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::LazyLock;

static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[a-z0-9_+.%'-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,63}").unwrap()
});
static PHONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)\b(?:tel(?:ephone)?|phone|mobile|whatsapp)\.?\s*[:=]?\s*(\+?[0-9(][0-9(). -]{5,26}[0-9])"
).unwrap()
});
static WEBSITE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)(?:\b(?:https?://|www\.)[^\s<>"',;]+|\b(?:website|web)\s*[:=]\s*((?:[a-z0-9-]+\.)+[a-z]{2,63}(?:/[^\s<>"',;]*)?))"#
).unwrap()
});
static PERSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?im)\b(?:contact person|contact name|attention|attn)\s*[:=]\s*([\p{L}][\p{L}'’ .-]{1,78})"
).unwrap()
});
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?im)\b(?:office address|business address|registered address)\s*[:=]\s*([^;\r\n|]{8,180})"
).unwrap()
});
static OWNER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)\b(importer|buyer|consignee|exporter|seller|shipper)\s*(?:contact|details|email|phone|:|=)"
).unwrap()
});

fn values(detail: &str) -> Vec<(&'static str, &str, String)> {
    EMAIL
        .find_iter(detail)
        .map(|m| ("email", m.as_str()))
        .chain(
            PHONE
                .captures_iter(detail)
                .map(|m| ("phone", m.get(1).unwrap().as_str())),
        )
        .chain(WEBSITE.captures_iter(detail).map(|m| {
            (
                "website",
                m.get(1)
                    .or_else(|| m.get(0))
                    .unwrap()
                    .as_str()
                    .trim_end_matches(['.', ')', ']']),
            )
        }))
        .chain(
            PERSON
                .captures_iter(detail)
                .map(|m| ("person", m.get(1).unwrap().as_str().trim())),
        )
        .chain(
            ADDRESS
                .captures_iter(detail)
                .map(|m| ("address", m.get(1).unwrap().as_str().trim())),
        )
        .filter_map(|(kind, value)| {
            contacts::normalize(kind, value)
                .ok()
                .map(|key| (kind, value, key))
        })
        .collect()
}

pub fn index_page(c: &Connection, search: i64, page: i64) -> Result<usize> {
    index(c, "search_id=?1 AND page_no=?2", params![search, page])
}

pub fn index_record(c: &Connection, record: i64) -> Result<usize> {
    index(c, "id=?", [record])
}

fn index(c: &Connection, filter: &str, args: impl rusqlite::Params) -> Result<usize> {
    let mut statement = c.prepare(&format!(
        "SELECT id,coalesce(detail,'') FROM records WHERE {filter}"
    ))?;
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
    let tx =
        rusqlite::Transaction::new_unchecked(&db.conn, rusqlite::TransactionBehavior::Immediate)?;
    let last = if restart {
        0
    } else {
        tx.query_row(
            "SELECT last_record FROM detail_contact_scan WHERE id=1",
            [],
            |r| r.get(0),
        )?
    };
    let end: Option<i64> = tx.query_row(
        "SELECT max(id) FROM (SELECT id FROM records WHERE id>? ORDER BY id LIMIT ?)",
        params![last, limit],
        |r| r.get(0),
    )?;
    let count = if let Some(end) = end {
        let count = index(&tx, "id>? AND id<=?", params![last, end])?;
        tx.execute(
            "UPDATE detail_contact_scan SET last_record=? WHERE id=1",
            [end],
        )?;
        count
    } else {
        0
    };
    tx.commit()?;
    Ok((count, end.is_none()))
}

#[derive(serde::Serialize)]
pub struct Candidate {
    pub id: i64,
    pub record: i64,
    pub kind: String,
    pub value: String,
    pub buyer: Option<(i64, String)>,
    pub seller: Option<(i64, String)>,
    pub detail: String,
    pub date: String,
    pub hs: String,
    pub status: String,
    pub norm: String,
    pub buyer_country: String,
    pub seller_country: String,
    pub product: String,
}

impl Candidate {
    pub fn suggested(&self) -> Option<(&'static str, i64)> {
        let (prefix, _) = self.detail.split_once(&self.value)?;
        let context = prefix
            .char_indices()
            .rev()
            .nth(150)
            .map_or(prefix, |(start, _)| &prefix[start..]);
        let mut hints = OWNER
            .captures_iter(context)
            .map(|m| m[1].to_ascii_lowercase());
        let first = hints.next()?;
        if hints.any(|hint| hint != first) {
            return None;
        }
        if matches!(first.as_str(), "importer" | "buyer" | "consignee") {
            self.buyer
                .as_ref()
                .map(|(id, _)| ("Importer label in Detail", *id))
        } else {
            self.seller
                .as_ref()
                .map(|(id, _)| ("Exporter label in Detail", *id))
        }
    }
}

#[derive(Clone, Copy, Default)]
pub enum Scope {
    #[default]
    All,
    Record(i64),
    Company(i64),
}

pub fn candidates(db: &Db, after: i64, status: &str, scope: Scope) -> Result<Vec<Candidate>> {
    let record = if let Scope::Record(id) = scope {
        Some(id)
    } else {
        None
    };
    let company = if let Scope::Company(id) = scope {
        Some(id)
    } else {
        None
    };
    let mut statement = db.conn.prepare(
        "SELECT dc.id,dc.record_id,dc.kind,dc.value,b.id,b.name,s.id,s.name,
        coalesce(r.detail,''),coalesce(r.trade_date,''),coalesce(r.hs_code,''),dc.status,dc.norm,
        coalesce(r.importer_country,''),coalesce(r.exporter_country,''),coalesce(p.name,'')
        FROM detail_contact_candidate dc JOIN records r ON r.id=dc.record_id
        LEFT JOIN contact_owner bo ON bo.id=r.importer_co LEFT JOIN companies b ON b.id=bo.owner
        LEFT JOIN contact_owner so ON so.id=r.exporter_co LEFT JOIN companies s ON s.id=so.owner
        LEFT JOIN products p ON p.id=r.product_id
        WHERE dc.status=?1 AND dc.id>?2 AND (?3 IS NULL OR r.id=?3)
        AND (?4 IS NULL OR b.id=?4 OR s.id=?4 OR dc.company_id=?4) ORDER BY dc.id LIMIT 100",
    )?;
    let items = statement
        .query_map(params![status, after, record, company], |r| {
            Ok(Candidate {
                id: r.get(0)?,
                record: r.get(1)?,
                kind: r.get(2)?,
                value: r.get(3)?,
                buyer: r.get::<_, Option<i64>>(4)?.zip(r.get(5)?),
                seller: r.get::<_, Option<i64>>(6)?.zip(r.get(7)?),
                detail: r.get(8)?,
                date: r.get(9)?,
                hs: r.get(10)?,
                status: r.get(11)?,
                norm: r.get(12)?,
                buyer_country: r.get(13)?,
                seller_country: r.get(14)?,
                product: r.get(15)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(items)
}

pub fn eligible(db: &Db, candidate: &Candidate, company: i64) -> Result<bool> {
    if candidate.status != "pending"
        || candidate
            .suggested()
            .is_none_or(|(_, owner)| owner != company)
        || contacts::normalize(&candidate.kind, &candidate.value).is_err()
    {
        return Ok(false);
    }
    Ok(!db.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM contacts WHERE company_id=? AND kind=? AND norm=?)",
        params![company, candidate.kind, candidate.norm],
        |r| r.get::<_, bool>(0),
    )?)
}

pub fn review(db: &Db, id: i64, company: Option<i64>) -> Result<bool> {
    review_inner(db, id, company, None)
}

pub struct Assignment<'a> {
    pub company: i64,
    pub value: &'a str,
    pub person: i64,
    pub new_person: &'a str,
}

pub fn assign(db: &Db, id: i64, assignment: Assignment<'_>) -> Result<bool> {
    review_inner(db, id, Some(assignment.company), Some(assignment))
}

fn review_inner(
    db: &Db,
    id: i64,
    company: Option<i64>,
    assignment: Option<Assignment<'_>>,
) -> Result<bool> {
    let tx =
        rusqlite::Transaction::new_unchecked(&db.conn, rusqlite::TransactionBehavior::Immediate)?;
    let candidate=tx.query_row("SELECT dc.kind,dc.value,dc.norm,bo.owner,so.owner
        FROM detail_contact_candidate dc JOIN records r ON r.id=dc.record_id
        LEFT JOIN contact_owner bo ON bo.id=r.importer_co LEFT JOIN contact_owner so ON so.id=r.exporter_co
        WHERE dc.id=? AND dc.status='pending'",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,
            r.get::<_,String>(2)?,r.get::<_,Option<i64>>(3)?,r.get::<_,Option<i64>>(4)?))).optional()?;
    let Some((kind, value, _, buyer, seller)) = candidate else {
        return Ok(false);
    };
    if let Some(company) = company {
        ensure!(
            assignment.is_some() || buyer == Some(company) || seller == Some(company),
            "Company ownership changed. Refresh and review again."
        );
        let canonical = tx
            .query_row(
                "SELECT owner FROM contact_owner WHERE id=?",
                [company],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        ensure!(canonical == Some(company), "Choose an active company.");
        let edited = assignment
            .as_ref()
            .map_or(value.as_str(), |owner| owner.value);
        let norm = contacts::normalize(&kind, edited)?;
        let existing = assignment.as_ref().map_or(0, |owner| owner.person);
        let new_name = assignment
            .as_ref()
            .map_or("", |owner| owner.new_person.trim());
        ensure!(
            existing == 0 || new_name.is_empty(),
            "Choose an existing person or create a new one."
        );
        ensure!(
            existing == 0 && new_name.is_empty() || matches!(kind.as_str(), "email" | "phone"),
            "Only email and phone values can be assigned to a person."
        );
        let person = if existing != 0 {
            ensure!(
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM people WHERE id=? AND company_id=?)",
                    params![existing, company],
                    |r| r.get::<_, bool>(0)
                )?,
                "Person does not belong to this company."
            );
            existing
        } else if !new_name.is_empty() {
            ensure!(new_name.len() <= 150, "Person name is too long.");
            get_or_add_person(&tx, company, new_name)?
        } else {
            0
        };
        if kind == "person" {
            ensure!(edited.len() <= 150, "Person name is too long.");
            get_or_add_person(&tx, company, edited.trim())?;
        }
        let mut contact = contacts::Value::manual(&kind, edited);
        contact.source = "trade".into();
        contacts::put(&tx, company, person, &contact, 0)?;
        let saved:Option<i64>=tx.query_row("SELECT id FROM contacts WHERE company_id=? AND person_id=? AND kind=? AND norm=? AND status='approved' LIMIT 1",
            params![company,person,kind,norm],|r|r.get(0)).optional()?;
        ensure!(
            saved.is_some(),
            "This value already exists under another owner or review status."
        );
        tx.execute("UPDATE detail_contact_candidate SET status='approved', company_id=?, contact_id=?, reviewed_at=unixepoch() WHERE id=?",
            params![company,saved,id])?;
    } else {
        tx.execute("UPDATE detail_contact_candidate SET status='rejected', reviewed_at=unixepoch() WHERE id=?",[id])?;
    }
    tx.commit()?;
    Ok(true)
}

fn get_or_add_person(c: &Connection, company: i64, name: &str) -> Result<i64> {
    if let Some(id)=c.query_row("SELECT id FROM people WHERE company_id=? AND lower(trim(name))=lower(?) ORDER BY id LIMIT 1",
        params![company,name],|r|r.get(0)).optional()? {return Ok(id);}
    c.execute(
        "INSERT INTO people(company_id,name) VALUES(?,?)",
        params![company, name],
    )?;
    Ok(c.last_insert_rowid())
}

pub fn undo_rejection(db: &Db, id: i64) -> Result<bool> {
    Ok(db.conn.execute("UPDATE detail_contact_candidate SET status='pending',reviewed_at=NULL WHERE id=? AND status='rejected'",[id])?==1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_multiple_contacts_and_ignores_shipment_numbers() {
        let found=values("HS 123456789 Shipment 555555555 a@example.com b@example.com Phone: +91 (123) 456-7890 www.example.com.");
        assert_eq!(
            found.iter().map(|(kind, _, _)| *kind).collect::<Vec<_>>(),
            ["email", "email", "phone", "website"]
        );
        assert_eq!(found[2].2, "911234567890");
    }

    #[test]
    fn bulk_requires_a_label_and_resolves_merged_ownership() {
        let db = Db::open_memory().unwrap();
        db.conn.execute_batch("INSERT INTO companies(id,name,norm,merged_into) VALUES
            (1,'Former','FORMER',2),(2,'Alias','ALIAS',3),(3,'Buyer','BUYER',NULL),(4,'Seller','SELLER',NULL);
            INSERT INTO records(id,importer_co,exporter_co,detail) VALUES(1,1,4,'Importer contact: info@example.com');
            INSERT INTO records(id,importer_co,exporter_co,detail) VALUES(2,1,4,'Email: unsure@example.com');").unwrap();
        assert_eq!(backfill(&db, 10, false).unwrap(), (2, false));
        let rows = candidates(&db, 0, "pending", Scope::All).unwrap();
        assert!(eligible(&db, &rows[0], 3).unwrap());
        assert!(!eligible(&db, &rows[0], 4).unwrap());
        assert!(!eligible(&db, &rows[1], 3).unwrap());
        assert!(review(&db, rows[0].id, Some(3)).unwrap());
        assert!(review(&db, rows[1].id, None).unwrap());
        backfill(&db, 10, true).unwrap();
        assert!(candidates(&db, 0, "pending", Scope::All)
            .unwrap()
            .is_empty());
        let contacts = contacts::all(&db.conn, 3).unwrap();
        assert_eq!(contacts[0].source, "trade");
        assert_eq!(contacts[0].value, "info@example.com");
    }
}
