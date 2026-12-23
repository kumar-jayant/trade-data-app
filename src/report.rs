//! Report export: a zip with only the parts the user ticked.
use crate::db::Db;
use crate::settings::{data_dir, Settings};
use anyhow::Result;
use std::io::Write;
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct Items {
    pub database: bool,
    pub summary: bool,
    pub logs: bool,
    pub searches: bool,
    pub usage: bool,
    pub settings: bool,
    pub system: bool,
    pub hide_contacts: bool,
    pub anonymized: bool,
    pub private: bool,
}

fn is_contact_key(k: &str) -> bool {
    let k = k.to_lowercase();
    ["mail", "phone", "tel", "contact", "fax", "website", "linkedin", "address", "detail", "note", "description"].iter().any(|w| k.contains(w))
}

/// Copy of the database with contact data removed (for sharing).
fn redacted_copy(db: &Db, to: &Path) -> Result<()> {
    db.backup_to(to)?;
    let c = rusqlite::Connection::open(to)?;
    c.execute_batch("DELETE FROM agent_requests; DELETE FROM enrichment; DELETE FROM specs; DELETE FROM companion; DELETE FROM pairing;
        DELETE FROM detail_contact_candidate; UPDATE detail_contact_scan SET last_record=0;
        DELETE FROM td_local; DELETE FROM tasks; DELETE FROM activities; DELETE FROM contacts; DELETE FROM people;
        DELETE FROM email_templates; UPDATE companies SET notes=''; UPDATE records SET detail=''; UPDATE searches SET params_json='{}';")?;
    let rows: Vec<(i64, String)> = {
        let mut st = c.prepare("SELECT id, raw_json FROM records")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())))?.collect::<rusqlite::Result<_>>()?;
        v
    };
    let tx = c.unchecked_transaction()?;
    for (id, raw) in rows {
        if let Ok(serde_json::Value::Object(mut m)) = serde_json::from_str::<serde_json::Value>(&raw) {
            let before = m.len();
            m.retain(|k, _| !is_contact_key(k));
            if m.len() != before {
                tx.execute("UPDATE records SET raw_json=?1 WHERE id=?2", rusqlite::params![serde_json::to_string(&m)?, id])?;
            }
        }
    }
    tx.commit()?;
    c.execute_batch("VACUUM")?;
    Ok(())
}

pub fn sizes() -> (u64, u64) {
    let db = std::fs::metadata(crate::settings::db_path()).map(|m| m.len()).unwrap_or(0);
    let lg = ["app.log", "app.log.1"].iter().map(|f| std::fs::metadata(data_dir().join(f)).map(|m| m.len()).unwrap_or(0)).sum();
    (db, lg)
}

pub fn export(db: &Db, out: &Path, it: &Items, s: &Settings) -> Result<String> {
    let f = std::fs::File::create(out)?;
    let mut z = zip::ZipWriter::new(f);
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut included: Vec<&str> = vec![];
    let put = |z: &mut zip::ZipWriter<std::fs::File>, name: &str, data: &[u8]| -> Result<()> {
        z.start_file(name, o)?;
        z.write_all(data)?;
        Ok(())
    };
    if it.database && !it.anonymized {
        let tmp = std::env::temp_dir().join(format!("tda_report_{:032x}.sqlite", rand::random::<u128>()));
        struct Temporary(std::path::PathBuf);
        impl Drop for Temporary {fn drop(&mut self){let _=std::fs::remove_file(&self.0);}}
        let tmp=Temporary(tmp);
        let redact=it.hide_contacts||!it.private;
        if redact { redacted_copy(db, &tmp.0)?; } else { db.backup_to(&tmp.0)?; }
        put(&mut z, "database.sqlite", &std::fs::read(&tmp.0)?)?;
        included.push(if redact { "database.sqlite (contact fields removed)" } else { "database.sqlite (complete)" });
    }
    if it.summary {
        put(&mut z, "summary.json", serde_json::to_string_pretty(&db.report_summary()?)?.as_bytes())?;
        included.push("summary.json");
    }
    if it.logs {
        if it.private && !it.anonymized {
            for n in ["app.log", "app.log.1"] {
                if let Ok(b) = std::fs::read(data_dir().join(n)) { put(&mut z, &format!("logs/{n}"), &b)?; }
            }
        }
        let mut events=crate::logging::activity();
        if it.anonymized {
            for event in &mut events {
                event.time.truncate(10);
                event.id.clear();
                event.session.clear();
                event.batch=None;
                event.job=None;
            }
        }
        put(&mut z,"logs/activity.json",&serde_json::to_vec_pretty(&events)?)?;
        put(&mut z,"logs/enrichment-queue.json",&serde_json::to_vec_pretty(&crate::enrich::diagnostics(db)?)?)?;
        included.push("logs/");
    }
    if it.searches && !it.anonymized {
        let mut searches=db.report_searches()?;
        if !it.private {
            if let Some(rows)=searches.as_array_mut(){
                for row in rows {if let Some(fields)=row.as_object_mut(){fields.remove("params");}}
            }
        }
        put(&mut z, "searches.json", serde_json::to_string_pretty(&searches)?.as_bytes())?;
        included.push("searches.json");
    }
    if it.usage {
        put(&mut z, "usage.json", serde_json::to_string_pretty(&db.report_usage()?)?.as_bytes())?;
        included.push("usage.json");
    }
    if it.settings && !it.anonymized {
        let mut v = serde_json::to_value(s)?;
        if let Some(m) = v.as_object_mut() {
            for key in ["chromium_path","ai","base_url","exclude_words","keywords"] {m.remove(key);}
        }
        put(&mut z, "settings.json", serde_json::to_string_pretty(&v)?.as_bytes())?;
        included.push("settings.json");
    }
    if it.system {
        let t = format!("version {}\nos {} {}\nchromium configured: {}\nreport created {}\n", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH,
            !s.chromium_path.is_empty(), chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        put(&mut z, "system.txt", t.as_bytes())?;
        included.push("system.txt");
    }
    put(&mut z, "README.txt", format!("Trade Data report. Included: {}\n", included.join(", ")).as_bytes())?;
    z.finish()?;
    crate::logging::info(&format!("report exported: {}", included.join(", ")));
    crate::logging::event("report","export_completed",true,Some(included.len()),None);
    Ok(format!("Saved {} item(s) to {}", included.len(), out.display()))
}
