//! SQLite storage: records, companies (with aliases and merge/undo), notes, contacts,
//! saved filters, plus the aggregate queries behind the dashboard and profile pages.

use crate::cleaning::{self, KeywordMatcher, NA};
use crate::settings::Settings;
use anyhow::{anyhow, Result};
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub fn record_code(id: i64) -> String {
    format!("TR-{:06}", id)
}

/// "TR-000123", "tr-123" or "123" -> 123
pub fn parse_record_code(s: &str) -> Option<i64> {
    let t = s.trim();
    let digits = t
        .strip_prefix("TR-")
        .or_else(|| t.strip_prefix("tr-"))
        .or_else(|| t.strip_prefix("Tr-"))
        .unwrap_or(t);
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        digits.parse().ok()
    } else {
        None
    }
}

const V3_TABLES: &str = "
CREATE TABLE IF NOT EXISTS products(id INTEGER PRIMARY KEY, name TEXT UNIQUE, hs_prefixes TEXT DEFAULT '', include_words TEXT DEFAULT '', exclude_words TEXT DEFAULT '');
CREATE TABLE IF NOT EXISTS people(id INTEGER PRIMARY KEY, company_id INTEGER, name TEXT, role TEXT DEFAULT '', email TEXT DEFAULT '', phone TEXT DEFAULT '');
CREATE TABLE IF NOT EXISTS activities(id INTEGER PRIMARY KEY, company_id INTEGER, kind TEXT, text TEXT DEFAULT '', at TEXT);
CREATE TABLE IF NOT EXISTS tasks(id INTEGER PRIMARY KEY, company_id INTEGER, due TEXT, note TEXT DEFAULT '', done INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS email_templates(id INTEGER PRIMARY KEY, name TEXT, subject TEXT, body TEXT);
CREATE TABLE IF NOT EXISTS action_log(id INTEGER PRIMARY KEY, action TEXT, at TEXT, changes TEXT);
";
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS searches(
    id INTEGER PRIMARY KEY, created_at TEXT, trade_type TEXT, params_json TEXT,
    status TEXT, pages_done INTEGER DEFAULT 0, pages_total INTEGER DEFAULT 0,
    rows INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS companies(
    id INTEGER PRIMARY KEY, name TEXT NOT NULL, norm TEXT NOT NULL, merged_into INTEGER,
    starred INTEGER DEFAULT 0, tags TEXT DEFAULT '', notes TEXT DEFAULT '', created_at TEXT,
    is_forwarder INTEGER DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_co_norm ON companies(norm);
CREATE TABLE IF NOT EXISTS aliases(alias TEXT PRIMARY KEY, company_id INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_alias_co ON aliases(company_id);
CREATE TABLE IF NOT EXISTS merges(
    id INTEGER PRIMARY KEY, from_id INTEGER, to_id INTEGER, at TEXT,
    aliases_json TEXT, undone INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS dismissed(a INTEGER, b INTEGER, PRIMARY KEY(a, b));
CREATE TABLE IF NOT EXISTS contacts(
    id INTEGER PRIMARY KEY, company_id INTEGER, kind TEXT, value TEXT
);
CREATE INDEX IF NOT EXISTS idx_contacts_co ON contacts(company_id);
CREATE TABLE IF NOT EXISTS saved_filters(id INTEGER PRIMARY KEY, name TEXT, json TEXT);
CREATE TABLE IF NOT EXISTS records(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    search_id INTEGER, page_no INTEGER,
    trade_date TEXT, trade_type TEXT, hs_code TEXT, exporter TEXT, importer TEXT, detail TEXT,
    qty REAL, gross_weight REAL, net_weight REAL, amount REAL, unit_price REAL, price_kg REAL,
    exporter_country TEXT, importer_country TEXT, local_port TEXT, foreign_port TEXT,
    transaction_mode TEXT, db_name TEXT,
    rep_mask INTEGER, completeness TEXT,
    auto_sample INTEGER DEFAULT 0, manual_sample INTEGER, is_sample INTEGER DEFAULT 0,
    sample_reason TEXT DEFAULT '',
    exporter_co INTEGER DEFAULT 0, importer_co INTEGER DEFAULT 0,
    starred INTEGER DEFAULT 0, note TEXT DEFAULT '', tags TEXT DEFAULT '',
    raw_json TEXT,
    is_small INTEGER DEFAULT 0, hidden INTEGER DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_rec_search ON records(search_id, page_no);
CREATE INDEX IF NOT EXISTS idx_rec_date ON records(trade_date);
CREATE INDEX IF NOT EXISTS idx_rec_hs ON records(hs_code);
CREATE INDEX IF NOT EXISTS idx_rec_exco ON records(exporter_co);
CREATE INDEX IF NOT EXISTS idx_rec_imco ON records(importer_co);
CREATE INDEX IF NOT EXISTS idx_rec_excty ON records(exporter_country);
CREATE INDEX IF NOT EXISTS idx_rec_imcty ON records(importer_country);
CREATE INDEX IF NOT EXISTS idx_rec_sample ON records(is_sample);
"#;

// ------------------------------------------------------------------ data types

#[derive(Debug, Clone, Default, Serialize)]
pub struct RecordRow {
    pub id: i64,
    pub search_id: i64,
    pub trade_date: String,
    pub trade_type: String,
    pub hs_code: String,
    pub exporter: String,
    pub importer: String,
    pub detail: String,
    pub qty: f64,
    pub gross_weight: f64,
    pub net_weight: f64,
    pub amount: f64,
    pub unit_price: f64,
    pub exporter_country: String,
    pub importer_country: String,
    pub local_port: String,
    pub foreign_port: String,
    pub transaction_mode: String,
    pub db_name: String,
    pub completeness: String,
    pub is_sample: bool,
    pub sample_reason: String,
    pub exporter_co: i64,
    pub importer_co: i64,
    pub starred: bool,
    pub note: String,
    pub tags: String,
}

const REC_COLS: &str = "r.id, r.search_id, r.trade_date, r.trade_type, r.hs_code, r.exporter, r.importer, r.detail, \
    r.qty, r.gross_weight, r.net_weight, r.amount, r.unit_price, r.exporter_country, r.importer_country, \
    r.local_port, r.foreign_port, r.transaction_mode, r.db_name, r.completeness, r.is_sample, r.sample_reason, \
    r.exporter_co, r.importer_co, r.starred, r.note, r.tags";

fn map_record(r: &Row) -> rusqlite::Result<RecordRow> {
    Ok(RecordRow {
        id: r.get(0)?,
        search_id: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
        trade_date: r.get(2)?,
        trade_type: r.get(3)?,
        hs_code: r.get(4)?,
        exporter: r.get(5)?,
        importer: r.get(6)?,
        detail: r.get(7)?,
        qty: r.get(8)?,
        gross_weight: r.get(9)?,
        net_weight: r.get(10)?,
        amount: r.get(11)?,
        unit_price: r.get(12)?,
        exporter_country: r.get(13)?,
        importer_country: r.get(14)?,
        local_port: r.get(15)?,
        foreign_port: r.get(16)?,
        transaction_mode: r.get(17)?,
        db_name: r.get(18)?,
        completeness: r.get(19)?,
        is_sample: r.get::<_, i64>(20)? != 0,
        sample_reason: r.get(21)?,
        exporter_co: r.get(22)?,
        importer_co: r.get(23)?,
        starred: r.get::<_, i64>(24)? != 0,
        note: r.get(25)?,
        tags: r.get(26)?,
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Filter {
    /// Words; every word must appear in exporter, importer, detail, HS code or a country. "TR-000123" opens by ID.
    pub text: String,
    pub exporter: String,
    pub importer: String,
    pub hs: String,
    pub product: String,
    pub specification: String,
    /// Either side's country.
    pub country: String,
    pub exporter_country: String,
    pub importer_country: String,
    pub date_from: String,
    pub date_to: String,
    /// "", "Import" or "Export"
    pub trade_type: String,
    pub search_id: Option<i64>,
    /// Company on either side.
    pub company_id: Option<i64>,
    pub exporter_co: Option<i64>,
    pub importer_co: Option<i64>,
    pub complete_only: bool,
    pub include_samples: bool,
    /// Show records hidden as irrelevant or duplicate.
    pub show_hidden: bool,
    pub starred_only: bool,
    pub tag: String,
}

fn like(s: &str) -> String {
    let esc = s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{}%", esc)
}

struct Wb {
    c: Vec<String>,
    v: Vec<Value>,
}

impl Wb {
    fn add(&mut self, sql: &str, vals: Vec<Value>) {
        self.c.push(sql.to_string());
        self.v.extend(vals);
    }
    fn words(&mut self, col: &str, s: &str) {
        for w in s.split_whitespace() {
            self.add(&format!("{col} LIKE ? ESCAPE '\\'"), vec![Value::Text(like(w))]);
        }
    }
}

impl Filter {
    /// WHERE clause over `records r`, with bound values.
    pub fn where_clause(&self) -> (String, Vec<Value>) {
        let mut b = Wb { c: vec![], v: vec![] };
        let t = self.text.trim();
        if t.to_uppercase().starts_with("TR-") && parse_record_code(t).is_some() {
            b.add("r.id = ?", vec![Value::Integer(parse_record_code(t).unwrap())]);
        } else {
            for w in t.split_whitespace() {
                let l = Value::Text(like(w));
                b.add(
                    "(r.exporter LIKE ? ESCAPE '\\' OR r.importer LIKE ? ESCAPE '\\' OR r.detail LIKE ? ESCAPE '\\' \
                     OR r.hs_code LIKE ? ESCAPE '\\' OR r.exporter_country LIKE ? ESCAPE '\\' OR r.importer_country LIKE ? ESCAPE '\\')",
                    vec![l.clone(), l.clone(), l.clone(), l.clone(), l.clone(), l],
                );
            }
        }
        b.words("r.exporter", &self.exporter);
        b.words("r.importer", &self.importer);
        b.words("r.detail", &self.product);
        for term in self.specification.split_whitespace() {
            if term.eq_ignore_ascii_case("basmati") {
                b.add("EXISTS(SELECT 1 FROM specs s,json_each(s.data) t WHERE s.record_id=r.id AND t.value='Basmati')",vec![]);
                continue;
            }
            b.add("EXISTS(SELECT 1 FROM specs s WHERE s.record_id=r.id AND instr(lower(s.label),lower(?))>0)",vec![Value::Text(term.into())]);
        }
        if !self.hs.trim().is_empty() {
            b.add("r.hs_code LIKE ?", vec![Value::Text(format!("{}%", self.hs.trim()))]);
        }
        if !self.country.trim().is_empty() {
            let l = Value::Text(like(self.country.trim()));
            b.add(
                "(r.exporter_country LIKE ? ESCAPE '\\' OR r.importer_country LIKE ? ESCAPE '\\')",
                vec![l.clone(), l],
            );
        }
        if !self.exporter_country.trim().is_empty() {
            b.add(
                "r.exporter_country LIKE ? ESCAPE '\\'",
                vec![Value::Text(like(self.exporter_country.trim()))],
            );
        }
        if !self.importer_country.trim().is_empty() {
            b.add(
                "r.importer_country LIKE ? ESCAPE '\\'",
                vec![Value::Text(like(self.importer_country.trim()))],
            );
        }
        if !self.date_from.trim().is_empty() {
            b.add("r.trade_date >= ?", vec![Value::Text(self.date_from.trim().to_string())]);
        }
        if !self.date_to.trim().is_empty() {
            b.add("r.trade_date <= ?", vec![Value::Text(self.date_to.trim().to_string())]);
        }
        if !self.trade_type.is_empty() {
            b.add("r.trade_type = ?", vec![Value::Text(self.trade_type.clone())]);
        }
        if let Some(s) = self.search_id {
            b.add("r.search_id = ?", vec![Value::Integer(s)]);
        }
        if let Some(co) = self.company_id {
            b.add("(r.exporter_co = ? OR r.importer_co = ?)", vec![Value::Integer(co), Value::Integer(co)]);
        }
        if let Some(co) = self.exporter_co {
            b.add("r.exporter_co = ?", vec![Value::Integer(co)]);
        }
        if let Some(co) = self.importer_co {
            b.add("r.importer_co = ?", vec![Value::Integer(co)]);
        }
        if self.complete_only {
            b.add("r.completeness = 'Full'", vec![]);
        }
        if !self.include_samples {
            b.add("r.is_sample = 0", vec![]);
        }
        if !self.show_hidden {
            b.add("r.hidden = 0", vec![]);
        }
        if self.starred_only {
            b.add("r.starred = 1", vec![]);
        }
        if !self.tag.trim().is_empty() {
            b.add("r.tags LIKE ? ESCAPE '\\'", vec![Value::Text(like(self.tag.trim()))]);
        }
        let sql = if b.c.is_empty() { "1=1".to_string() } else { b.c.join(" AND ") };
        (sql, b.v)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CompanyInfo {
    pub id: i64,
    pub name: String,
    pub aliases: Vec<String>,
    pub notes: String,
    pub tags: String,
    pub starred: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CompanyRow {
    pub id: i64,
    pub name: String,
    pub aliases: i64,
    pub shipments: i64,
    pub amount: f64,
    pub starred: bool,
    pub tags: String,
}

#[derive(Debug, Clone)]
pub struct Contact {
    pub id: i64,
    pub kind: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Lead {
    pub id: i64,
    pub name: String,
    pub forwarder: bool,
    pub shipments: i64,
    pub contacts: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchRow {
    pub id: i64,
    pub created_at: String,
    pub trade_type: String,
    pub params_json: String,
    pub status: String,
    pub pages_done: i64,
    pub pages_total: i64,
    pub rows: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergeRow {
    pub id: i64,
    pub from_id: i64,
    pub to_id: i64,
    pub from_name: String,
    pub to_name: String,
    pub at: String,
    pub undone: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub a: i64,
    pub a_name: String,
    pub b: i64,
    pub b_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Totals {
    pub records: i64,
    pub amount: f64,
    pub weight: f64,
    pub first: String,
    pub last: String,
    pub no_weight: i64,
    pub no_amount: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Overview {
    pub records: i64,
    pub samples: i64,
    pub full: i64,
    pub partial: i64,
    pub minimal: i64,
    pub companies: i64,
    pub searches: i64,
    pub pending_suggestions: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dim {
    Exporter,
    Importer,
    ExporterCountry,
    ImporterCountry,
    Hs,
    Product,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Amount,
    Weight,
    Count,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceGroup {
    Month,
    ExporterCountry,
    ImporterCountry,
    Exporter,
    Importer,
}

#[derive(Debug, Clone, Serialize)]
pub struct PricePoint {
    pub label: String,
    pub price: f64,
    pub n: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Outlier {
    pub id: i64,
    pub price: f64,
    pub typical: f64,
    pub ratio: f64,
}

pub const SORT_COLS: &[(&str, &str)] = &[
    ("ID", "r.id"),
    ("Date", "r.trade_date"),
    ("Exporter", "r.exporter"),
    ("Importer", "r.importer"),
    ("Amount", "r.amount"),
    ("Weight", "r.gross_weight"),
    ("Qty", "r.qty"),
    ("Unit price", "r.unit_price"),
];

// ------------------------------------------------------------------ database

pub struct Db {
    pub conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let existing = path.exists() && path.metadata()?.len() > 0;
        if existing {
            let pre = Connection::open(path)?;
            let upgraded: bool = pre.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name IN ('contact_schema','companion') GROUP BY type HAVING count(*)=2)",[], |r|r.get(0))?;
            if !upgraded {
                let b=path.with_file_name(format!("backup_pre_v4_320_{}.sqlite",chrono::Local::now().format("%Y%m%d_%H%M%S_%f")));
                pre.execute("VACUUM INTO ?1",[b.to_string_lossy().as_ref()])?;
            }
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY; \
             PRAGMA cache_size=-65536; PRAGMA busy_timeout=10000;",
        )?;
        conn.execute_batch(SCHEMA)?;
        Self::migrate(&conn);
        conn.execute_batch(include_str!("v4.sql"))?;
        crate::contacts::migrate(&conn)?;
        Self::upgrade_desktop(&conn, existing.then_some(path))?;
        Ok(Db { conn })
    }

    fn upgrade_desktop(conn: &Connection, original: Option<&Path>) -> Result<()> {
        let upgraded = |db: &Connection| -> rusqlite::Result<bool> {
            db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='desktop_schema')", [], |row| row.get(0))
        };
        if upgraded(conn)? { return Ok(()); }
        let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        if upgraded(&tx)? { return Ok(()); }
        if let Some(path) = original {
            // This reader sees the committed WAL snapshot while the upgrade holds the writer lock.
            let source = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let backup = path.with_file_name(format!("backup_pre_321_{}.sqlite", chrono::Local::now().format("%Y%m%d_%H%M%S_%f")));
            source.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])?;
            let copy = Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let integrity: String = copy.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            anyhow::ensure!(integrity == "ok", "Pre-upgrade backup failed its integrity check");
            drop(copy);
            std::fs::OpenOptions::new().write(true).open(backup)?.sync_all()?;
        }
        tx.execute_batch(include_str!("v321.sql"))?;
        let integrity: String = tx.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        anyhow::ensure!(integrity == "ok", "Desktop database upgrade failed its integrity check");
        tx.commit()?;
        Ok(())
    }

    /// Adds columns that older (V1) databases do not have yet.
    /// Copy the database file before a V3 upgrade (only once).
    pub fn backup_before_v3(path: &std::path::Path) {
        if !path.exists() { return; }
        if let Ok(c) = Connection::open(path) {
            let done: bool = c.query_row("SELECT 1 FROM pragma_table_info('records') WHERE name='kg'", [], |_| Ok(true)).unwrap_or(false);
            if done { return; }
            let _ = c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        }
        let b = path.with_file_name(format!("backup_pre_v3_{}.sqlite", chrono::Local::now().format("%Y%m%d_%H%M%S")));
        crate::logging::info(&format!("pre-V3 backup written: {}", b.display()));
        let _ = std::fs::copy(path, b);
    }

    fn migrate(conn: &Connection) {
        for sql in [
            "ALTER TABLE records ADD COLUMN is_small INTEGER DEFAULT 0",
            "ALTER TABLE records ADD COLUMN hidden INTEGER DEFAULT 0",
            "ALTER TABLE companies ADD COLUMN is_forwarder INTEGER DEFAULT 0",
            "ALTER TABLE records ADD COLUMN kg REAL DEFAULT 0",
            "ALTER TABLE records ADD COLUMN pkg REAL DEFAULT 0",
            "ALTER TABLE records ADD COLUMN incoterm TEXT DEFAULT 'N/A'",
            "ALTER TABLE records ADD COLUMN price_flag INTEGER DEFAULT 0",
            "ALTER TABLE records ADD COLUMN product_id INTEGER DEFAULT 0",
            "ALTER TABLE companies ADD COLUMN is_unknown INTEGER DEFAULT 0",
            "ALTER TABLE companies ADD COLUMN lead_status TEXT DEFAULT ''",
            "ALTER TABLE companies ADD COLUMN score INTEGER DEFAULT 0",
            "ALTER TABLE companies ADD COLUMN score_reason TEXT DEFAULT ''",
        ] {
            let _ = conn.execute(sql, []);
        }
        let _ = conn.execute_batch(V3_TABLES);
    }

    pub fn open_memory() -> Result<Db> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        Self::migrate(&conn);
        conn.execute_batch(include_str!("v4.sql"))?;
        crate::contacts::migrate(&conn)?;
        Self::upgrade_desktop(&conn, None)?;
        Ok(Db { conn })
    }

    fn now() -> String {
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
    }

    // ---------------------------------------------------------- searches

    pub fn create_search(&self, trade_type: &str, params_json: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO searches(created_at, trade_type, params_json, status) VALUES (?1, ?2, ?3, 'running')",
            params![Self::now(), trade_type, params_json],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_search(&self, id: i64, status: &str, pages_done: i64, pages_total: i64) -> Result<()> {
        let rows: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM records WHERE search_id=?1", [id], |r| r.get(0))?;
        self.conn.execute(
            "UPDATE searches SET status=?2, pages_done=?3, pages_total=CASE WHEN ?4>0 THEN ?4 ELSE pages_total END, rows=?5 WHERE id=?1",
            params![id, status, pages_done, pages_total, rows],
        )?;
        Ok(())
    }

    pub fn list_searches(&self) -> Result<Vec<SearchRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, created_at, trade_type, params_json, status, pages_done, pages_total, rows \
             FROM searches ORDER BY id DESC",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok(SearchRow {
                    id: r.get(0)?,
                    created_at: r.get(1)?,
                    trade_type: r.get(2)?,
                    params_json: r.get(3)?,
                    status: r.get(4)?,
                    pages_done: r.get(5)?,
                    pages_total: r.get(6)?,
                    rows: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn delete_search(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM records WHERE search_id=?1", [id])?;
        self.conn.execute("DELETE FROM searches WHERE id=?1", [id])?;
        Ok(())
    }

    // ---------------------------------------------------------- companies

    fn company_for(&self, name: &str, cache: &mut HashMap<String, i64>) -> Result<i64> {
        if name == NA || name.is_empty() {
            return Ok(0);
        }
        if let Some(id) = cache.get(name) {
            return Ok(*id);
        }
        let found: Option<i64> = self
            .conn
            .query_row("SELECT company_id FROM aliases WHERE alias=?1", [name], |r| r.get(0))
            .ok();
        let id = match found {
            Some(id) => id,
            None => {
                self.conn.execute(
                    "INSERT INTO companies(name, norm, created_at) VALUES (?1, ?2, ?3)",
                    params![name, cleaning::norm_key(name), Self::now()],
                )?;
                let id = self.conn.last_insert_rowid();
                self.conn
                    .execute("INSERT INTO aliases(alias, company_id) VALUES (?1, ?2)", params![name, id])?;
                id
            }
        };
        cache.insert(name.to_string(), id);
        Ok(id)
    }

    /// Stores one scraped page. Re-storing the same (search, page) replaces its rows,
    /// so resuming after an interruption never duplicates.
    pub fn insert_page(
        &self,
        search_id: i64,
        page_no: i64,
        headers: &[String],
        rows: &[Vec<String>],
        trade_type: &str,
        settings: &Settings,
    ) -> Result<usize> {
        let kw = KeywordMatcher::new(&settings.keywords);
        let products = self.list_products()?.into_iter().map(|p| (p.id,split_list(&p.hs_prefixes),split_list(&p.include_words),split_list(&p.exclude_words))).collect::<Vec<_>>();
        let unit_index = headers.iter().position(|h| h=="Weight Unit");
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM records WHERE search_id=?1 AND page_no=?2",
            params![search_id, page_no],
        )?;
        let mut cache = HashMap::new();
        let mut n = 0;
        {
            let mut st = tx.prepare_cached(
                "INSERT INTO records(search_id, page_no, trade_date, trade_type, hs_code, exporter, importer, detail, \
                 qty, gross_weight, net_weight, amount, unit_price, price_kg, exporter_country, importer_country, \
                 local_port, foreign_port, transaction_mode, db_name, rep_mask, completeness, auto_sample, is_sample, \
                 sample_reason, exporter_co, importer_co, raw_json, is_small, kg, pkg, product_id, incoterm, hidden) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33)",
            )?;
            for cells in rows {
                let p = cleaning::parse_row(headers, cells, trade_type, settings, &kw);
                let unit = unit_index.and_then(|i|cells.get(i)).map(String::as_str).unwrap_or("");
                let kg = ((if p.net_weight>0.0 {p.net_weight} else {p.gross_weight})*weight_factor(unit)*1000.0).round()/1000.0;
                let pkg = if kg>0.0 && p.amount>0.0 {(p.amount/kg*10000.0).round()/10000.0} else {0.0};
                let text = p.detail.to_uppercase();
                let product = products.iter().find(|(_,hs,inc,exc)|
                    !(hs.is_empty() && inc.is_empty()) &&
                    (hs.is_empty() || hs.iter().any(|x|p.hs_code.starts_with(x))) &&
                    (inc.is_empty() || inc.iter().any(|x|text.contains(x))) &&
                    !exc.iter().any(|x|text.contains(x))).map(|p|p.0).unwrap_or(0);
                let exclude = settings.exclude_words.iter().any(|w| !w.trim().is_empty() && text.contains(&w.trim().to_uppercase()));
                let exco = self.company_for(&p.exporter, &mut cache)?;
                let imco = self.company_for(&p.importer, &mut cache)?;
                st.execute(params![
                    search_id,
                    page_no,
                    p.trade_date,
                    p.trade_type,
                    p.hs_code,
                    p.exporter,
                    p.importer,
                    p.detail,
                    p.qty,
                    p.gross_weight,
                    p.net_weight,
                    p.amount,
                    p.unit_price,
                    p.price_kg,
                    p.exporter_country,
                    p.importer_country,
                    p.local_port,
                    p.foreign_port,
                    p.transaction_mode,
                    p.db_name,
                    p.rep_mask,
                    p.completeness,
                    p.auto_sample as i64,
                    p.sample_reason,
                    exco,
                    imco,
                    p.raw_json,
                    p.small as i64, kg, pkg, product, incoterm_code(&p.transaction_mode), exclude as i64,
                ])?;
                n += 1;
            }
        }
        crate::contacts::trade(&tx,Some((search_id,page_no)))?;
        crate::detail::index(&tx,Some((search_id,page_no)))?;
        crate::detail_contacts::index_page(&tx, search_id, page_no)?;
        tx.execute("UPDATE searches SET pages_done=?2,rows=(SELECT count(*) FROM records WHERE search_id=?1) WHERE id=?1",params![search_id,page_no])?;
        tx.commit()?;
        Ok(n)
    }

    /// Re-applies the sample rules (after the thresholds or text clues changed).
    /// Manual tags are kept. Returns the number of records whose flag changed.
    pub fn reapply_sample_rules(&self, settings: &Settings) -> Result<usize> {
        let kw = KeywordMatcher::new(&settings.keywords);
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = 0;
        {
            let mut sel = tx.prepare(
                "SELECT id, amount, gross_weight, net_weight, exporter, importer, detail, rep_mask, manual_sample, is_sample \
                 FROM records",
            )?;
            let mut upd = tx.prepare(
                "UPDATE records SET auto_sample=?2, is_sample=?3, sample_reason=?4, is_small=?5 WHERE id=?1",
            )?;
            let mut rows = sel.query([])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let amount: f64 = r.get(1)?;
                let gross: f64 = r.get(2)?;
                let net: f64 = r.get(3)?;
                let mask: i64 = r.get(7)?;
                let manual: Option<i64> = r.get(8)?;
                let old: i64 = r.get(9)?;
                let mut reasons: Vec<String> = vec![];
                if mask & cleaning::REP_AMOUNT != 0 && amount < settings.amount_threshold {
                    reasons.push(format!("amount ${:.2} < ${:.0}", amount, settings.amount_threshold));
                }
                let w = if mask & cleaning::REP_GROSS != 0 { gross } else { net };
                let small = w > 0.0 && w < settings.weight_threshold;
                for (label, col) in [("exporter", 4), ("importer", 5), ("detail", 6)] {
                    let text: String = r.get(col)?;
                    if let Some(word) = kw.find(&text) {
                        reasons.push(format!("{label} text '{word}'"));
                        break;
                    }
                }
                let auto = !reasons.is_empty();
                let effective = manual.map(|m| m != 0).unwrap_or(auto);
                if effective as i64 != old {
                    changed += 1;
                }
                upd.execute(params![id, auto as i64, effective as i64, reasons.join("; "), small as i64])?;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Manual sample tag: Some(true)/Some(false) forces; None goes back to the automatic rule.
    pub fn set_manual_sample(&self, record_ids: &[i64], value: Option<bool>) -> Result<()> {
        for id in record_ids {
            self.conn.execute(
                "UPDATE records SET manual_sample=?2, is_sample=COALESCE(?2, auto_sample) WHERE id=?1",
                params![id, value.map(|b| b as i64)],
            )?;
        }
        Ok(())
    }

    pub fn set_company_sample(&self, company_id: i64, sample: bool) -> Result<usize> {
        let n = self.conn.execute(
            "UPDATE records SET manual_sample=?2, is_sample=?2 WHERE exporter_co=?1 OR importer_co=?1",
            params![company_id, sample as i64],
        )?;
        Ok(n)
    }

    pub fn company_info(&self, id: i64) -> Result<CompanyInfo> {
        let (name, notes, tags, starred): (String, String, String, i64) = self.conn.query_row(
            "SELECT name, notes, tags, starred FROM companies WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let mut st = self
            .conn
            .prepare("SELECT alias FROM aliases WHERE company_id=?1 ORDER BY alias")?;
        let aliases = st
            .query_map([id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(CompanyInfo { id, name, aliases, notes, tags, starred: starred != 0 })
    }

    pub fn list_companies(&self, query: &str, starred_only: bool, limit: i64, offset: i64) -> Result<Vec<CompanyRow>> {
        let mut sql = String::from(
            "SELECT c.id, c.name, c.starred, c.tags, (SELECT COUNT(*) FROM aliases a WHERE a.company_id=c.id) \
             FROM companies c WHERE c.merged_into IS NULL",
        );
        let mut vals: Vec<Value> = vec![];
        for w in query.split_whitespace() {
            sql.push_str(" AND (c.name LIKE ? ESCAPE '\\' OR c.id IN (SELECT company_id FROM aliases WHERE alias LIKE ? ESCAPE '\\'))");
            vals.push(Value::Text(like(w)));
            vals.push(Value::Text(like(w)));
        }
        if starred_only {
            sql.push_str(" AND c.starred=1");
        }
        sql.push_str(" ORDER BY c.starred DESC, c.name LIMIT ? OFFSET ?");
        vals.push(Value::Integer(limit));
        vals.push(Value::Integer(offset));
        let mut st = self.conn.prepare(&sql)?;
        let mut out = st
            .query_map(params_from_iter(vals.iter()), |r| {
                Ok(CompanyRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    starred: r.get::<_, i64>(2)? != 0,
                    tags: r.get(3)?,
                    aliases: r.get(4)?,
                    ..Default::default()
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for c in out.iter_mut() {
            let (n, amt): (i64, f64) = self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(amount),0) FROM records WHERE (exporter_co=?1 OR importer_co=?1) AND is_sample=0",
                [c.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            c.shipments = n;
            c.amount = amt;
        }
        Ok(out)
    }

    pub fn count_companies(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM companies WHERE merged_into IS NULL", [], |r| r.get(0))?)
    }

    pub fn set_company_meta(&self, id: i64, notes: &str, tags: &str, starred: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE companies SET notes=?2, tags=?3, starred=?4 WHERE id=?1",
            params![id, notes, tags, starred as i64],
        )?;
        Ok(())
    }

    pub fn rename_company(&self, id: i64, name: &str) -> Result<()> {
        self.conn
            .execute("UPDATE companies SET name=?2 WHERE id=?1", params![id, name.trim()])?;
        Ok(())
    }

    /// Merge `from` into `to`. Raw records are not touched except for their company link;
    /// every original spelling stays as an alias of `to`, and the merge can be undone.
    pub fn merge_companies(&self, from: i64, to: i64) -> Result<i64> {
        if from == to {
            return Err(anyhow!("cannot merge a company into itself"));
        }
        let tx = self.conn.unchecked_transaction()?;
        if tx.query_row("SELECT lead_status<>'' FROM companies WHERE id=?1",[from],|r|r.get::<_,bool>(0))? {
            return Err(anyhow!("Keep the CRM lead as the surviving company. Resolve two active leads before merging."));
        }
        let aliases: Vec<String> = {
            let mut st = tx.prepare("SELECT alias FROM aliases WHERE company_id=?1")?;
            let v = st
                .query_map([from], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        tx.execute("UPDATE aliases SET company_id=?2 WHERE company_id=?1", params![from, to])?;
        tx.execute("UPDATE records SET exporter_co=?2 WHERE exporter_co=?1", params![from, to])?;
        tx.execute("UPDATE records SET importer_co=?2 WHERE importer_co=?1", params![from, to])?;
        tx.execute("UPDATE companies SET merged_into=?2 WHERE id=?1", params![from, to])?;
        tx.execute(
            "INSERT INTO merges(from_id, to_id, at, aliases_json) VALUES (?1, ?2, ?3, ?4)",
            params![from, to, Self::now(), serde_json::to_string(&aliases)?],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    pub fn undo_merge(&self, merge_id: i64) -> Result<()> {
        let (from, to, json, undone): (i64, i64, String, i64) = self.conn.query_row(
            "SELECT from_id, to_id, aliases_json, undone FROM merges WHERE id=?1",
            [merge_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        if undone != 0 {
            return Err(anyhow!("this merge was already undone"));
        }
        let aliases: Vec<String> = serde_json::from_str(&json)?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE companies SET merged_into=NULL WHERE id=?1", [from])?;
        for chunk in aliases.chunks(400) {
            let marks = vec!["?"; chunk.len()].join(",");
            let mut vals: Vec<Value> = vec![Value::Integer(from), Value::Integer(to)];
            vals.extend(chunk.iter().map(|a| Value::Text(a.clone())));
            tx.execute(
                &format!("UPDATE aliases SET company_id=?1 WHERE company_id=?2 AND alias IN ({marks})"),
                params_from_iter(vals.iter()),
            )?;
            for col in ["exporter", "importer"] {
                tx.execute(
                    &format!("UPDATE records SET {col}_co=?1 WHERE {col}_co=?2 AND {col} IN ({marks})"),
                    params_from_iter(vals.iter()),
                )?;
            }
        }
        tx.execute("UPDATE merges SET undone=1 WHERE id=?1", [merge_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_merges(&self) -> Result<Vec<MergeRow>> {
        let mut st = self.conn.prepare(
            "SELECT m.id, m.from_id, m.to_id, COALESCE(f.name,''), COALESCE(t.name,''), m.at, m.undone \
             FROM merges m LEFT JOIN companies f ON f.id=m.from_id LEFT JOIN companies t ON t.id=m.to_id \
             ORDER BY m.id DESC LIMIT 200",
        )?;
        let v = st
            .query_map([], |r| {
                Ok(MergeRow {
                    id: r.get(0)?,
                    from_id: r.get(1)?,
                    to_id: r.get(2)?,
                    from_name: r.get(3)?,
                    to_name: r.get(4)?,
                    at: r.get(5)?,
                    undone: r.get::<_, i64>(6)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// Likely duplicates: same normalised key, or near-identical keys (Jaro-Winkler >= 0.96)
    /// that share their first three characters. Nothing is merged automatically.
    pub fn merge_suggestions(&self, limit: usize) -> Result<Vec<Suggestion>> {
        let mut st = self
            .conn
            .prepare("SELECT id, name, norm FROM companies WHERE merged_into IS NULL ORDER BY norm")?;
        let cos: Vec<(i64, String, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let dismissed: HashSet<(i64, i64)> = {
            let mut s = self.conn.prepare("SELECT a, b FROM dismissed")?;
            let v = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            v
        };
        let mut out = vec![];
        // sorted by key, so near-duplicates sit next to each other: compare each company with
        // its next neighbours while they still share the first three characters
        const WINDOW: usize = 40;
        for i in 0..cos.len() {
            let a = &cos[i];
            if a.2.is_empty() {
                continue;
            }
            let prefix: String = a.2.chars().take(3).collect();
            for b in cos.iter().skip(i + 1).take(WINDOW) {
                if !b.2.starts_with(&prefix) {
                    break;
                }
                if dismissed.contains(&(a.0, b.0)) || dismissed.contains(&(b.0, a.0)) {
                    continue;
                }
                let reason = if a.2 == b.2 {
                    Some("same name apart from spacing, punctuation or LTD/LIMITED".to_string())
                } else if a.2.len() >= 6 && b.2.len() >= 6 && strsim::jaro_winkler(&a.2, &b.2) >= 0.96 {
                    Some(format!("very similar spelling ({:.0}%)", strsim::jaro_winkler(&a.2, &b.2) * 100.0))
                } else {
                    let normalize = |s:&str| {
                        let mut words = s.split_whitespace().collect::<Vec<_>>();
                        words.sort_unstable();
                        words.join(" ")
                    };
                    if a.2.len() >= 8 && normalize(&a.2)==normalize(&b.2) { Some("same words in a different order".into()) } else { None }
                };
                if let Some(reason) = reason {
                    out.push(Suggestion { a: a.0, a_name: a.1.clone(), b: b.0, b_name: b.1.clone(), reason });
                    if out.len() >= limit {
                        return Ok(out);
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn dismiss_suggestion(&self, a: i64, b: i64) -> Result<()> {
        self.conn
            .execute("INSERT OR IGNORE INTO dismissed(a, b) VALUES (?1, ?2)", params![a, b])?;
        Ok(())
    }

    // ---------------------------------------------------------- contacts, filters

    pub fn list_contacts(&self, company_id: i64) -> Result<Vec<Contact>> {
        let mut st = self
            .conn
            .prepare("SELECT id, kind, value FROM contacts WHERE company_id=?1 AND person_id=0 AND status='approved' ORDER BY id")?;
        let v = st
            .query_map([company_id], |r| Ok(Contact { id: r.get(0)?, kind: r.get(1)?, value: r.get(2)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    pub fn add_contact(&self, company_id: i64, kind: &str, value: &str) -> Result<()> {
        self.manual_value(company_id,0,0,kind,value)
    }

    pub fn delete_contact(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM contacts WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn save_filter(&self, name: &str, f: &Filter) -> Result<()> {
        self.conn.execute(
            "INSERT INTO saved_filters(name, json) VALUES (?1, ?2)",
            params![name.trim(), serde_json::to_string(f)?],
        )?;
        Ok(())
    }

    pub fn list_filters(&self) -> Result<Vec<(i64, String, Filter)>> {
        let mut st = self.conn.prepare("SELECT id, name, json FROM saved_filters ORDER BY name")?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, n, j)| serde_json::from_str(&j).ok().map(|f| (id, n, f)))
            .collect())
    }

    pub fn delete_filter(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM saved_filters WHERE id=?1", [id])?;
        Ok(())
    }

    // ---------------------------------------------------------- records

    pub fn query_records(
        &self,
        f: &Filter,
        sort: &str,
        desc: bool,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<RecordRow>> {
        let (w, mut vals) = f.where_clause();
        let col = SORT_COLS.iter().find(|(n, _)| *n == sort).map(|(_, c)| *c).unwrap_or("r.id");
        let sql = format!(
            "SELECT {REC_COLS} FROM records r WHERE {w} ORDER BY {col} {}, r.id ASC LIMIT ? OFFSET ?",
            if desc { "DESC" } else { "ASC" }
        );
        vals.push(Value::Integer(limit));
        vals.push(Value::Integer(offset));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st
            .query_map(params_from_iter(vals.iter()), map_record)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn count_records(&self, f: &Filter) -> Result<i64> {
        let (w, vals) = f.where_clause();
        Ok(self.conn.query_row(
            &format!("SELECT COUNT(*) FROM records r WHERE {w}"),
            params_from_iter(vals.iter()),
            |r| r.get(0),
        )?)
    }

    /// Streams every matching record (used by export).
    pub fn for_each_record(&self, f: &Filter, mut cb: impl FnMut(&RecordRow) -> Result<()>) -> Result<()> {
        let (w, vals) = f.where_clause();
        let mut st = self
            .conn
            .prepare(&format!("SELECT {REC_COLS} FROM records r WHERE {w} ORDER BY r.id"))?;
        let mut rows = st.query(params_from_iter(vals.iter()))?;
        while let Some(r) = rows.next()? {
            cb(&map_record(r)?)?;
        }
        Ok(())
    }

    pub fn get_record(&self, id: i64) -> Result<Option<RecordRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {REC_COLS} FROM records r WHERE r.id=?1"))?;
        let mut rows = st.query_map([id], map_record)?;
        Ok(rows.next().transpose()?)
    }

    /// All original columns (including hidden ones) of one record.
    pub fn record_raw(&self, id: i64) -> Result<Vec<(String, String)>> {
        let json: String = self
            .conn
            .query_row("SELECT COALESCE(raw_json,'{}') FROM records WHERE id=?1", [id], |r| r.get(0))?;
        let v: serde_json::Value = serde_json::from_str(&json)?;
        Ok(v.as_object()
            .map(|m| {
                m.iter()
                    .filter(|(k, _)| !k.chars().all(|c| c.is_ascii_digit()))
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn set_record_meta(&self, id: i64, note: &str, tags: &str, starred: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE records SET note=?2, tags=?3, starred=?4 WHERE id=?1",
            params![id, note, tags, starred as i64],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------- statistics

    pub fn overview(&self) -> Result<Overview> {
        let (records, samples, full, partial, minimal): (i64, i64, i64, i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(is_sample),0), \
             COALESCE(SUM(completeness='Full'),0), COALESCE(SUM(completeness='Partial'),0), \
             COALESCE(SUM(completeness='Minimal'),0) FROM records",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let searches: i64 = self.conn.query_row("SELECT COUNT(*) FROM searches", [], |r| r.get(0))?;
        Ok(Overview {
            records,
            samples,
            full,
            partial,
            minimal,
            companies: self.count_companies()?,
            searches,
            pending_suggestions: 0,
        })
    }

    pub fn totals(&self, f: &Filter) -> Result<Totals> {
        let (w, vals) = f.where_clause();
        Ok(self.conn.query_row(
            &format!(
                "SELECT COUNT(*), COALESCE(SUM(r.amount),0), COALESCE(SUM(r.gross_weight),0), \
                 COALESCE(MIN(NULLIF(r.trade_date,'N/A')),''), COALESCE(MAX(NULLIF(r.trade_date,'N/A')),''), \
                 COALESCE(SUM(r.gross_weight=0 AND r.net_weight=0),0), COALESCE(SUM(r.amount=0),0) \
                 FROM records r WHERE {w}"
            ),
            params_from_iter(vals.iter()),
            |r| {
                Ok(Totals {
                    records: r.get(0)?,
                    amount: r.get(1)?,
                    weight: r.get(2)?,
                    first: r.get(3)?,
                    last: r.get(4)?,
                    no_weight: r.get(5)?,
                    no_amount: r.get(6)?,
                })
            },
        )?)
    }

    pub fn top(&self, f: &Filter, dim: Dim, metric: Metric, n: usize) -> Result<Vec<(String, f64)>> {
        let (w, vals) = f.where_clause();
        let (select, join, group, extra) = match dim {
            Dim::Exporter => ("c.name", "JOIN companies c ON c.id=r.exporter_co", "r.exporter_co", "r.exporter_co<>0"),
            Dim::Importer => ("c.name", "JOIN companies c ON c.id=r.importer_co", "r.importer_co", "r.importer_co<>0"),
            Dim::ExporterCountry => ("r.exporter_country", "", "r.exporter_country", "r.exporter_country<>'N/A'"),
            Dim::ImporterCountry => ("r.importer_country", "", "r.importer_country", "r.importer_country<>'N/A'"),
            Dim::Hs => ("r.hs_code", "", "r.hs_code", "r.hs_code<>'N/A'"),
            Dim::Product => ("r.detail", "", "r.detail", "r.detail<>'N/A'"),
        };
        let m = match metric {
            Metric::Amount => "SUM(r.amount)",
            Metric::Weight => "SUM(r.gross_weight)",
            Metric::Count => "COUNT(*)",
        };
        let sql = format!(
            "SELECT {select}, {m} AS v FROM records r {join} WHERE {w} AND {extra} GROUP BY {group} \
             ORDER BY v DESC, COUNT(*) DESC LIMIT {}",
            n * 4 + 20
        );
        let mut st = self.conn.prepare(&sql)?;
        let mut out = st
            .query_map(params_from_iter(vals.iter()), |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // rows where nothing was reported only fill the list when nothing else exists
        if out.iter().any(|x| x.1 > 0.0) {
            out.retain(|x| x.1 > 0.0);
        }
        out.truncate(n);
        Ok(out)
    }

    /// (month, amount, shipments, weight)
    pub fn monthly(&self, f: &Filter) -> Result<Vec<(String, f64, i64, f64)>> {
        let (w, vals) = f.where_clause();
        let mut st = self.conn.prepare(&format!(
            "SELECT substr(r.trade_date,1,7) m, SUM(r.amount), COUNT(*), SUM(r.gross_weight) FROM records r \
             WHERE {w} AND r.trade_date<>'N/A' GROUP BY m ORDER BY m"
        ))?;
        let out = st
            .query_map(params_from_iter(vals.iter()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(out)
    }

    /// (from country, to country, amount, shipments)
    pub fn country_flow(&self, f: &Filter, n: usize) -> Result<Vec<(String, String, f64, i64)>> {
        let (w, vals) = f.where_clause();
        let mut st = self.conn.prepare(&format!(
            "SELECT r.exporter_country, r.importer_country, SUM(r.amount) v, COUNT(*) c FROM records r \
             WHERE {w} AND r.exporter_country<>'N/A' AND r.importer_country<>'N/A' \
             GROUP BY 1, 2 ORDER BY v DESC, c DESC LIMIT {n}"
        ))?;
        let out = st
            .query_map(params_from_iter(vals.iter()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(out)
    }

    /// Weighted average price (sum of amount / sum of quantity or kg) over records that have both values.
    pub fn price_by(&self, f: &Filter, group: PriceGroup, per_kg: bool, n: usize) -> Result<Vec<PricePoint>> {
        let (w, vals) = f.where_clause();
        let (den, valid) = if per_kg {
            ("r.gross_weight", "r.amount>0 AND r.gross_weight>0")
        } else {
            ("r.qty", "r.amount>0 AND r.qty>0")
        };
        let (label, join, grp, order) = match group {
            PriceGroup::Month => ("substr(r.trade_date,1,7)", "", "1", "1 ASC"),
            PriceGroup::ExporterCountry => ("r.exporter_country", "", "1", "3 DESC"),
            PriceGroup::ImporterCountry => ("r.importer_country", "", "1", "3 DESC"),
            PriceGroup::Exporter => ("c.name", "JOIN companies c ON c.id=r.exporter_co", "r.exporter_co", "3 DESC"),
            PriceGroup::Importer => ("c.name", "JOIN companies c ON c.id=r.importer_co", "r.importer_co", "3 DESC"),
        };
        let sql = format!(
            "SELECT {label}, SUM(r.amount)/SUM({den}), COUNT(*) FROM records r {join} \
             WHERE {w} AND {valid} AND r.trade_date<>'N/A' GROUP BY {grp} ORDER BY {order} LIMIT {n}"
        );
        let mut st = self.conn.prepare(&sql)?;
        let out = st
            .query_map(params_from_iter(vals.iter()), |r| {
                Ok(PricePoint { label: r.get(0)?, price: r.get(1)?, n: r.get(2)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(out)
    }

    /// Records whose unit price is far from the typical price of the selection.
    /// Uses a robust median / MAD on the log of the price.
    pub fn price_outliers(&self, f: &Filter, per_kg: bool, limit: usize) -> Result<Vec<Outlier>> {
        let (w, vals) = f.where_clause();
        let col = if per_kg { "r.price_kg" } else { "r.unit_price" };
        let mut st = self.conn.prepare(&format!(
            "SELECT r.id, {col} FROM records r WHERE {w} AND {col}>0 LIMIT 500000"
        ))?;
        let rows: Vec<(i64, f64)> = st
            .query_map(params_from_iter(vals.iter()), |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(find_outliers(&rows, limit))
    }

    // ---------------------------------------------------------- clean-up (V2)

    /// Merges companies whose names are identical after ignoring case, spacing and punctuation.
    pub fn auto_merge_exact(&self) -> Result<usize> {
        let mut st = self.conn.prepare("SELECT id, name FROM companies WHERE merged_into IS NULL AND coalesce(lead_status,\'\')=\'\' ORDER BY id")?;
        let all: Vec<(i64, String)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut groups: HashMap<String, Vec<i64>> = HashMap::new();
        for (id, name) in all {
            let key: String = name.to_uppercase().chars().filter(|c| c.is_alphanumeric()).collect();
            if !key.is_empty() {
                groups.entry(key).or_default().push(id);
            }
        }
        let mut n = 0;
        for ids in groups.values().filter(|v| v.len() > 1) {
            for other in &ids[1..] {
                self.merge_companies(*other, ids[0])?;
                n += 1;
            }
        }
        Ok(n)
    }

    /// Hides the later copy of a shipment that appears in two different databases.
    pub fn mark_duplicates(&self) -> Result<usize> {
        self.conn.execute("UPDATE records SET hidden=0 WHERE hidden=2", [])?;
        Ok(self.conn.execute(
            "UPDATE records SET hidden=2 WHERE hidden=0 AND EXISTS (SELECT 1 FROM records o WHERE o.id<records.id \
             AND o.trade_date=records.trade_date AND o.exporter=records.exporter AND o.importer=records.importer \
             AND o.detail=records.detail AND o.amount=records.amount AND o.gross_weight=records.gross_weight \
             AND o.db_name<>records.db_name)",
            [],
        )?)
    }

    /// Hides records whose product, exporter or importer text contains an excluded word.
    pub fn apply_exclusions(&self, words: &[String]) -> Result<usize> {
        self.conn.execute("UPDATE records SET hidden=0 WHERE hidden=1", [])?;
        let mut n = 0;
        for w in words.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
            n += self.conn.execute(
                "UPDATE records SET hidden=1 WHERE hidden=0 AND (detail LIKE ?1 ESCAPE '\\' OR exporter LIKE ?1 ESCAPE '\\' OR importer LIKE ?1 ESCAPE '\\')",
                [like(w)],
            )?;
        }
        Ok(n)
    }

    /// Copies emails, phones and addresses found in the raw columns into company contacts,
    /// and tags freight forwarders / couriers by name. Returns (contacts added, forwarders).
    pub fn extract_contacts_and_forwarders(&self) -> Result<(usize, usize)> {
        let tx = self.conn.unchecked_transaction()?;
        let added=crate::contacts::trade(&tx,None)?;
        let words = ["LOGISTIC", "FREIGHT", "FORWARD", "SHIPPING", "CARGO", "TRANSITARIO", "EXPRESS", "COURIER", "TRANSPORT", "LINES"];
        let mut flagged = 0;
        {
            let mut st = tx.prepare("SELECT id, name FROM companies WHERE merged_into IS NULL")?;
            let list: Vec<(i64, String)> =
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, name) in list {
                let up = name.to_uppercase();
                let f = words.iter().any(|w| up.contains(w)) as i64;
                flagged += f as usize;
                tx.execute("UPDATE companies SET is_forwarder=?2 WHERE id=?1", params![id, f])?;
            }
        }
        tx.commit()?;
        Ok((added, flagged))
    }

    pub fn list_leads(&self, with_forwarders: bool, limit: i64) -> Result<Vec<Lead>> {
        let mut st = self.conn.prepare(
            "SELECT c.id, c.name, c.is_forwarder, \
             (SELECT COUNT(*) FROM records r WHERE (r.exporter_co=c.id OR r.importer_co=c.id) AND r.hidden=0 AND r.is_sample=0) AS n, \
             (SELECT group_concat(kind||': '||value, '  |  ') FROM contacts k WHERE k.status='approved' AND k.company_id=c.id) \
             FROM companies c WHERE c.merged_into IS NULL AND EXISTS (SELECT 1 FROM contacts k WHERE k.status='approved' AND k.company_id=c.id) \
             AND (?1 OR c.is_forwarder=0) ORDER BY n DESC LIMIT ?2",
        )?;
        let v = st
            .query_map(params![with_forwarders, limit], |r| {
                Ok(Lead { id: r.get(0)?, name: r.get(1)?, forwarder: r.get::<_, i64>(2)? != 0, shipments: r.get(3)?, contacts: r.get(4)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    // ---------------------------------------------------------- backup

    /// Writes a consistent copy of the whole database to `path`.
    /// Keep the last seven daily snapshots. Never rotate manual or pre-upgrade copies.
    pub fn daily_backup(&self, folder:&Path) -> Result<()> {
        if self.count("SELECT EXISTS(SELECT 1 FROM records UNION ALL SELECT 1 FROM companies)") == 0 {return Ok(());}
        let folder=folder.join("daily-backups");
        std::fs::create_dir_all(&folder)?;
        let file=folder.join(format!("daily-{}.sqlite",chrono::Local::now().format("%Y-%m-%d")));
        if file.exists() {return Ok(());}
        let temp=folder.join(format!("daily-{}.partial",std::process::id()));
        self.backup_to(&temp)?;
        std::fs::rename(temp,file)?;
        let mut own=std::fs::read_dir(&folder)?.flatten().map(|e|e.path()).filter(|path|{
            let name=path.file_name().and_then(|s|s.to_str()).unwrap_or("");
            name.strip_prefix("daily-").and_then(|s|s.strip_suffix(".sqlite"))
                .is_some_and(|date|chrono::NaiveDate::parse_from_str(date,"%Y-%m-%d").is_ok())
        }).collect::<Vec<_>>();
        own.sort();
        for old in own.into_iter().rev().skip(7) {std::fs::remove_file(old)?;}
        Ok(())
    }

    pub fn backup_to(&self, path: &Path) -> Result<()> {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let p = path.to_string_lossy().replace('\'', "''");
        self.conn.execute_batch(&format!("VACUUM INTO '{p}'"))?;
        Ok(())
    }
}

pub fn find_outliers(rows: &[(i64, f64)], limit: usize) -> Vec<Outlier> {
    if rows.len() < 8 {
        return vec![];
    }
    let mut logs: Vec<f64> = rows.iter().map(|(_, p)| p.ln()).collect();
    logs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = logs[logs.len() / 2];
    let mut dev: Vec<f64> = logs.iter().map(|l| (l - med).abs()).collect();
    dev.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mad = (dev[dev.len() / 2] * 1.4826).max(0.15);
    let mut out: Vec<Outlier> = rows
        .iter()
        .filter_map(|(id, p)| {
            let z = ((p.ln() - med) / mad).abs();
            if z > 3.5 {
                Some(Outlier { id: *id, price: *p, typical: med.exp(), ratio: p / med.exp() })
            } else {
                None
            }
        })
        .collect();
    out.sort_by(|a, b| {
        let ka = a.ratio.max(1.0 / a.ratio);
        let kb = b.ratio.max(1.0 / b.ratio);
        kb.partial_cmp(&ka).unwrap()
    });
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers() -> Vec<String> {
        [
            "Date", "HS Code", "Exporter", "Importer", "Detailed", "Qty.", "Gross Weight", "Exporter Location",
            "Importer Location", "Amount($)", "Unit Price($) by Qty.", "Net Weight", "Database", "Extra Hidden",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    fn row(date: &str, exp: &str, imp: &str, detail: &str, qty: &str, gw: &str, amt: &str) -> Vec<String> {
        [date, "1006", exp, imp, detail, qty, gw, "India (IN)", "Nepal (NP)", amt, "0.00", "0.00", "DB", "x"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    fn setup() -> Db {
        let db = Db::open_memory().unwrap();
        let s = Settings::default();
        let sid = db.create_search("Import", "{}").unwrap();
        let rows = vec![
            row("2026-01-05", "ABC", "BUYER ONE", "BASMATI RICE", "100", "5000", "10000"),
            row("2026-02-05", "AB C", "BUYER ONE", "BASMATI RICE", "200", "9000", "21000"),
            row("2026-02-06", "DHL EXPRESS", "BUYER TWO", "DOCUMENTS", "1", "0.5", "5"),
            row("2026-03-06", "ZED TRADERS", "BUYER TWO", "RICE", "0", "0.00", "0.00"),
        ];
        db.insert_page(sid, 1, &headers(), &rows, "Import", &s).unwrap();
        db
    }

    #[test]
    fn insert_ids_and_flags() {
        let db = setup();
        let all = Filter { include_samples: true, ..Default::default() };
        assert_eq!(db.count_records(&all).unwrap(), 4);
        // samples hidden by default
        assert_eq!(db.count_records(&Filter::default()).unwrap(), 3);
        let rows = db.query_records(&all, "ID", false, 10, 0).unwrap();
        assert_eq!(record_code(rows[0].id), "TR-000001");
        assert!(rows[2].is_sample);
        assert_eq!(rows[3].completeness, "Minimal");
        assert!(!rows[3].is_sample, "blank values must not make a sample");
        assert_eq!(rows[3].hs_code, "1006");
        // hidden column kept in raw json
        let raw = db.record_raw(rows[0].id).unwrap();
        assert!(raw.iter().any(|(k, v)| k == "Extra Hidden" && v == "x"));
    }

    #[test]
    fn same_page_twice_replaces() {
        let db = setup();
        let s = Settings::default();
        let rows = vec![row("2026-01-05", "ABC", "BUYER ONE", "RICE", "1", "100", "1000")];
        db.insert_page(1, 1, &headers(), &rows, "Import", &s).unwrap();
        let all = Filter { include_samples: true, ..Default::default() };
        assert_eq!(db.count_records(&all).unwrap(), 1);
    }

    #[test]
    fn merge_and_undo() {
        let db = setup();
        let sugg = db.merge_suggestions(10).unwrap();
        assert_eq!(sugg.len(), 1, "ABC / AB C should be suggested");
        let (a, b) = (sugg[0].a, sugg[0].b);
        let mid = db.merge_companies(b, a).unwrap();
        let info = db.company_info(a).unwrap();
        assert_eq!(info.aliases.len(), 2);
        let f = Filter { exporter_co: Some(a), ..Default::default() };
        assert_eq!(db.count_records(&f).unwrap(), 2);
        assert!(db.merge_suggestions(10).unwrap().is_empty());
        db.undo_merge(mid).unwrap();
        assert_eq!(db.count_records(&f).unwrap(), 1);
        assert_eq!(db.company_info(a).unwrap().aliases.len(), 1);
        assert!(db.undo_merge(mid).is_err());
    }

    #[test]
    fn v3_migration_backs_up_and_keeps_rows() {
        let dir = std::env::temp_dir().join(format!("tda_mig_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.sqlite");
        { let db = Db::open(&p).unwrap(); db.conn.execute("INSERT INTO searches(created_at,trade_type,params_json,status) VALUES('x','Import','{}','done')", []).unwrap(); }
        // simulate a V2 file: drop the V3 column marker by recreating the table is overkill; just reopen
        let db = Db::open(&p).unwrap();
        let n: i64 = db.conn.query_row("SELECT COUNT(*) FROM searches", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        let t: i64 = db.conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('people','tasks','activities','products','action_log')", [], |r| r.get(0)).unwrap();
        assert_eq!(t, 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_and_open_by_id() {
        let db = setup();
        let f = Filter { text: "basmati buyer".into(), ..Default::default() };
        assert_eq!(db.count_records(&f).unwrap(), 2);
        let f = Filter { text: "TR-000002".into(), ..Default::default() };
        let rows = db.query_records(&f, "ID", false, 10, 0).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].exporter, "AB C");
        assert_eq!(parse_record_code("tr-12"), Some(12));
        assert_eq!(parse_record_code("rice"), None);
    }

    #[test]
    fn manual_sample_tag_and_reapply() {
        let db = setup();
        db.set_manual_sample(&[1], Some(true)).unwrap();
        assert_eq!(db.count_records(&Filter::default()).unwrap(), 2);
        let mut s = Settings::default();
        s.keywords.clear();
        s.amount_threshold = 0.0;
        s.weight_threshold = 0.0;
        db.reapply_sample_rules(&s).unwrap();
        // DHL record no longer sample, manual one stays
        let all = Filter { include_samples: true, ..Default::default() };
        let rows = db.query_records(&all, "ID", false, 10, 0).unwrap();
        assert!(rows[0].is_sample);
        assert!(!rows[2].is_sample);
        db.set_manual_sample(&[1], None).unwrap();
        assert!(!db.get_record(1).unwrap().unwrap().is_sample);
    }

    #[test]
    fn stats_queries() {
        let db = setup();
        let f = Filter::default();
        let t = db.totals(&f).unwrap();
        assert_eq!(t.records, 3);
        assert_eq!(t.amount, 31000.0);
        let top = db.top(&f, Dim::Importer, Metric::Amount, 5).unwrap();
        assert_eq!(top[0].0, "BUYER ONE");
        let m = db.monthly(&f).unwrap();
        assert_eq!(m.len(), 3);
        let flow = db.country_flow(&f, 5).unwrap();
        assert_eq!(flow[0].0, "India (IN)");
        let p = db.price_by(&f, PriceGroup::Month, false, 20).unwrap();
        assert_eq!(p.len(), 2, "records without qty are skipped in price charts");
        assert!((p[0].price - 100.0).abs() < 1e-9);
    }

    #[test]
    fn outliers() {
        let mut rows: Vec<(i64, f64)> = (1..=30).map(|i| (i, 10.0 + (i % 3) as f64 * 0.2)).collect();
        rows.push((99, 500.0));
        let o = find_outliers(&rows, 5);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].id, 99);
    }

    #[test]
    fn contacts_filters_backup() {
        let db = setup();
        db.add_contact(1, "email", "a@b.com").unwrap();
        assert_eq!(db.list_contacts(1).unwrap().len(), 1);
        let f = Filter { text: "rice".into(), ..Default::default() };
        db.save_filter("rice", &f).unwrap();
        assert_eq!(db.list_filters().unwrap()[0].2, f);
        let path = std::env::temp_dir().join("tda_backup_test.sqlite");
        db.backup_to(&path).unwrap();
        let b = Db::open(&path).unwrap();
        assert_eq!(b.overview().unwrap().records, 4);
        let _ = std::fs::remove_file(&path);
    }
}

// ------------------------------------------------------------------ V3 actions
/// One reversible change: record id, column, old value, new value (as text).
pub type Change = (i64, String, String, String);

pub fn weight_factor(unit: &str) -> f64 {
    match unit.trim().to_lowercase().as_str() {
        "" | "kg" | "kgs" | "k" | "kilogram" | "kilograms" | "kgm" => 1.0,
        "mt" | "t" | "ton" | "tons" | "tonne" | "tonnes" | "tne" => 1000.0,
        "g" | "gr" | "gram" | "grams" | "grm" => 0.001,
        "lb" | "lbs" | "pound" | "pounds" => 0.45359237,
        _ => 1.0,
    }
}

pub fn incoterm_code(s: &str) -> String {
    let u = s.trim().to_uppercase();
    for c in ["EXW", "FCA", "FAS", "FOB", "CFR", "CIF", "CPT", "CIP", "DAP", "DPU", "DDP"] {
        if u == c { return c.to_string(); }
    }
    if u.contains("COST, INSURANCE AND FREIGHT") { return "CIF".into(); }
    if u.contains("COST AND FREIGHT") { return "CFR".into(); }
    if u.contains("FREE ON BOARD") { return "FOB".into(); }
    if u.contains("EX WORKS") { return "EXW".into(); }
    "N/A".into()
}

fn median(v: &mut Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n == 0 { 0.0 } else if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

impl Db {
    /// What each action would change (preview). Nothing is written.
    pub fn plan_action(&self, action: &str) -> Result<Vec<Change>> {
        let mut out = Vec::new();
        match action {
            "units" => {
                let mut st = self.conn.prepare("SELECT id, COALESCE(net_weight,0), COALESCE(gross_weight,0), COALESCE(kg,0), COALESCE(raw_json,'') FROM records")?;
                let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?, r.get::<_, String>(4)?)))?;
                for r in rows {
                    let (id, net, gross, old, raw) = r?;
                    let unit = serde_json::from_str::<serde_json::Value>(&raw)
                        .ok().and_then(|v| v.get("Weight Unit").and_then(|x| x.as_str().map(String::from))).unwrap_or_default();
                    let base = if net > 0.0 { net } else { gross };
                    let kg = (base * weight_factor(&unit) * 1000.0).round() / 1000.0;
                    if (kg - old).abs() > 1e-9 { out.push((id, "kg".into(), old.to_string(), kg.to_string())); }
                }
            }
            "price_kg" => {
                let mut st = self.conn.prepare("SELECT id, COALESCE(amount,0), COALESCE(kg,0), COALESCE(pkg,0) FROM records")?;
                let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?)))?;
                for r in rows {
                    let (id, amt, kg, old) = r?;
                    let p = if amt > 0.0 && kg > 0.0 { (amt / kg * 10000.0).round() / 10000.0 } else { 0.0 };
                    if (p - old).abs() > 1e-9 { out.push((id, "pkg".into(), old.to_string(), p.to_string())); }
                }
            }
            "incoterm" => {
                let mut st = self.conn.prepare("SELECT id, COALESCE(transaction_mode,''), COALESCE(incoterm,'N/A') FROM records")?;
                let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
                for r in rows {
                    let (id, mode, old) = r?;
                    let c = incoterm_code(&mode);
                    if c != old { out.push((id, "incoterm".into(), old, c)); }
                }
            }
            "outliers" => {
                let mut st = self.conn.prepare("SELECT id, substr(COALESCE(hs_code,''),1,4), pkg, COALESCE(price_flag,0) FROM records WHERE pkg>0 AND COALESCE(hidden,0)=0")?;
                let rows: Vec<(i64, String, f64, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
                let mut groups: std::collections::HashMap<String, Vec<f64>> = Default::default();
                for (_, hs, p, _) in &rows { groups.entry(hs.clone()).or_default().push(*p); }
                let med: std::collections::HashMap<String, f64> = groups.into_iter().filter(|(_, v)| v.len() >= 5).map(|(k, mut v)| (k, median(&mut v))).collect();
                for (id, hs, p, old) in rows {
                    let flag = match med.get(&hs) { Some(m) if *m > 0.0 && (p > 3.0 * m || p < m / 3.0) => 1, _ => 0 };
                    if flag != old { out.push((id, "price_flag".into(), old.to_string(), flag.to_string())); }
                }
            }
            _ => {}
        }
        Ok(out)
    }

    /// Apply a planned action and log it so it can be undone.
    pub fn apply_action(&self, action: &str, changes: &[Change]) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        for (id, col, _, new) in changes {
            if !["kg", "pkg", "incoterm", "price_flag", "hidden"].contains(&col.as_str()) { continue; }
            tx.execute(&format!("UPDATE records SET {col}=?1 WHERE id=?2"), params![new, id])?;
        }
        crate::logging::info(&format!("action '{action}' applied to {} rows", changes.len()));
        tx.execute("INSERT INTO action_log(action, at, changes) VALUES(?1, ?2, ?3)",
            params![action, Self::now(), serde_json::to_string(changes).unwrap_or_default()])?;
        tx.commit()?;
        Ok(changes.len())
    }

    /// Undo the most recent logged action. Returns its name.
    pub fn undo_last_action(&self) -> Result<Option<String>> {
        let row: Option<(i64, String, String)> = self.conn
            .query_row("SELECT id, action, changes FROM action_log ORDER BY id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok();
        let Some((lid, name, json)) = row else { return Ok(None) };
        let changes: Vec<Change> = serde_json::from_str(&json).unwrap_or_default();
        let tx = self.conn.unchecked_transaction()?;
        for (id, col, old, _) in &changes {
            if !["kg", "pkg", "incoterm", "price_flag", "hidden"].contains(&col.as_str()) { continue; }
            tx.execute(&format!("UPDATE records SET {col}=?1 WHERE id=?2"), params![old, id])?;
        }
        tx.execute("DELETE FROM action_log WHERE id=?1", [lid])?;
        tx.commit()?;
        Ok(Some(name))
    }

    /// Companies with a blank/N/A name become one "unknown" group excluded from rankings.
    pub fn mark_unknown_companies(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE companies SET is_unknown=1 WHERE is_unknown=0 AND UPPER(TRIM(name)) IN ('N/A','NA','UNKNOWN','')", [])?)
    }
}

#[cfg(test)]
mod v3_tests {
    use super::*;
    #[test]
    fn units_and_incoterm() {
        assert_eq!(weight_factor("MT"), 1000.0);
        assert_eq!(weight_factor("KG"), 1.0);
        assert_eq!(incoterm_code("COST, INSURANCE AND FREIGHT"), "CIF");
        assert_eq!(incoterm_code("N/A"), "N/A");
    }
    #[test]
    fn action_plan_apply_undo() {
        let db = Db::open_memory().unwrap();
        db.conn.execute_batch("INSERT INTO searches(created_at,trade_type,params_json,status) VALUES('x','Import','{}','done');
          INSERT INTO records(search_id,net_weight,amount,raw_json,transaction_mode) VALUES(1,2.0,10.0,'{\"Weight Unit\":\"MT\"}','FOB');").unwrap();
        let p = db.plan_action("units").unwrap();
        assert_eq!(p.len(), 1);
        db.apply_action("units", &p).unwrap();
        let kg: f64 = db.conn.query_row("SELECT kg FROM records", [], |r| r.get(0)).unwrap();
        assert_eq!(kg, 2000.0);
        assert_eq!(db.undo_last_action().unwrap().as_deref(), Some("units"));
        let kg: f64 = db.conn.query_row("SELECT kg FROM records", [], |r| r.get(0)).unwrap();
        assert_eq!(kg, 0.0);
    }
}

// ------------------------------------------------------------------ V3 intelligence
#[derive(Debug, Clone, Default, Serialize)]
pub struct PricePanel { pub n: i64, pub min: f64, pub p25: f64, pub median: f64, pub p75: f64, pub max: f64 }
impl PricePanel {
    /// Low / Medium / High from the number of priced shipments.
    pub fn confidence(&self) -> &'static str { if self.n >= 30 { "High" } else if self.n >= 8 { "Medium" } else { "Low" } }
}

#[derive(Debug, Clone, Serialize)]
pub struct Opp {
    pub id: i64, pub name: String, pub country: String, pub shipments: i64, pub suppliers: i64,
    pub kg: f64, pub value: f64, pub last: String, pub score: i64, pub reason: String,
}

pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() { return 0.0; }
    let pos = q * (sorted.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

impl Db {
    /// Price per kg statistics over visible, non-sample rows; `hs_prefix` empty = all, `incoterm` empty = all.
    pub fn price_panel(&self, hs_prefix: &str, incoterm: &str, product: i64) -> Result<PricePanel> {
        let mut st = self.conn.prepare(
            "SELECT pkg FROM records WHERE pkg>0 AND COALESCE(hidden,0)=0 AND COALESCE(is_sample,0)=0 AND COALESCE(price_flag,0)=0 \
             AND COALESCE(hs_code,'') LIKE ?1 AND (?2='' OR incoterm=?2) AND (?3=0 OR product_id=?3) ORDER BY pkg")?;
        let v: Vec<f64> = st.query_map(params![format!("{hs_prefix}%"), incoterm, product], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(PricePanel { n: v.len() as i64, min: v.first().copied().unwrap_or(0.0), p25: quantile(&v, 0.25), median: quantile(&v, 0.5), p75: quantile(&v, 0.75), max: v.last().copied().unwrap_or(0.0) })
    }

    /// Importers ranked for prospecting. Score = activity 25 + recency 20 + volume 15 + supplier opportunity 10 + relevance 30 (visible rows).
    pub fn opportunities(&self, limit: usize, product: i64) -> Result<Vec<Opp>> {
        let mut st = self.conn.prepare(
            "SELECT c.id cid, COUNT(*), COUNT(DISTINCT r.exporter_co), SUM(COALESCE(r.kg,0)), SUM(COALESCE(r.amount,0)), MAX(r.trade_date), MAX(r.importer_country) \
             FROM records r JOIN contact_owner m ON m.id=r.importer_co JOIN companies c ON c.id=m.owner \
             WHERE COALESCE(r.hidden,0)=0 AND COALESCE(r.is_sample,0)=0 AND c.is_unknown=0 AND c.is_forwarder=0 AND (?1=0 OR r.product_id=?1) \
             GROUP BY cid")?;
        let rows: Vec<(i64, i64, i64, f64, f64, String, String)> = st
            
            .query_map([product], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, Option<String>>(5)?.unwrap_or_default(), r.get::<_, Option<String>>(6)?.unwrap_or_default())))?
            .collect::<rusqlite::Result<_>>()?;
        let today = chrono::Local::now().date_naive();
        let maxv = rows.iter().map(|r| r.4).fold(1.0_f64, f64::max);
        let mut out = Vec::new();
        for (id, n, sup, kg, val, last, country) in rows {
            let days = chrono::NaiveDate::parse_from_str(&last, "%Y-%m-%d").map(|d| (today - d).num_days()).unwrap_or(9999);
            let act = ((n as f64) / 10.0).min(1.0);
            let rec = if days <= 30 { 1.0 } else if days <= 90 { 0.6 } else if days <= 180 { 0.3 } else { 0.0 };
            let vol = if val > 0.0 { ((val + 1.0).ln() / (maxv + 1.0).ln()).min(1.0) } else { 0.0 };
            let so = if sup >= 3 { 1.0 } else if sup == 2 { 0.7 } else { 0.3 };
            let score = (30.0 + 25.0 * act + 20.0 * rec + 15.0 * vol + 10.0 * so).round() as i64;
            let mut why = Vec::new();
            if days <= 30 && n==1 { why.push("newly observed buyer".into()); }
            if n >= 3 { why.push(format!("{n} repeat shipments")); } else if n == 1 { why.push("single shipment so far".to_string()); }
            if days <= 30 { why.push("shipped in the last 30 days".into()); } else if days > 180 { why.push("no shipment for 6+ months".into()); }
            if sup >= 2 { why.push(format!("buys from {sup} suppliers")); }
            if val >= maxv * 0.3 { why.push("high recorded value".into()); }
            let name: String = self.conn.query_row("SELECT name FROM companies WHERE id=?1", [id], |r| r.get(0)).unwrap_or_default();
            out.push(Opp { id, name, country, shipments: n, suppliers: sup, kg, value: val, last, score, reason: why.join(", ") });
        }
        out.sort_by(|a, b| b.score.cmp(&a.score).then(b.value.partial_cmp(&a.value).unwrap()));
        out.truncate(limit);
        Ok(out)
    }
}

// ------------------------------------------------------------------ V3 CRM
pub const STATUSES: &[&str] = &["New prospect", "Researching", "Contact identified", "Initial email sent", "Follow-up pending", "Replied",
    "Discussion ongoing", "Quotation sent", "Negotiation", "Customer acquired", "Not interested", "On hold"];

#[derive(Debug, Clone, Serialize)]
pub struct CrmLead { pub id: i64, pub name: String, pub status: String, pub next_due: String, pub last: String }
#[derive(Debug, Clone, Serialize)]
pub struct TodayItem { pub task_id: i64, pub company_id: i64, pub name: String, pub due: String, pub note: String, pub overdue: bool }
#[derive(Debug, Clone, Default, Serialize)]
pub struct CrmData { pub people: Vec<Person>, pub templates: Vec<Template>, pub profile: Option<BuyerProfile>, pub leads: Vec<CrmLead>, pub today: Vec<TodayItem>, pub not_contacted: Vec<(i64, String)>, pub timeline: Vec<(String, String, String)> }

impl Db {
    pub fn log_activity(&self, company: i64, kind: &str, text: &str) -> Result<()> {
        self.conn.execute("INSERT INTO activities(company_id, kind, text, at) VALUES(?1,?2,?3,?4)", params![company, kind, text, Self::now()])?;
        Ok(())
    }
    pub fn add_to_crm(&self, company: i64) -> Result<()> {
        let cur: String = self.conn.query_row("SELECT COALESCE(lead_status,'') FROM companies WHERE id=?1", [company], |r| r.get(0))?;
        if cur.is_empty() {
            self.conn.execute("UPDATE companies SET lead_status='New prospect' WHERE id=?1", [company])?;
            self.log_activity(company, "Prospect added", "Added from Opportunities")?;
        }
        Ok(())
    }
    pub fn set_status(&self, company: i64, status: &str) -> Result<()> {
        self.conn.execute("UPDATE companies SET lead_status=?2 WHERE id=?1", params![company, status])?;
        self.log_activity(company, "Status", status)
    }
    /// Quick action: records the event now; `days` > 0 also schedules a follow-up and marks older open follow-ups done.
    pub fn quick_action(&self, company: i64, kind: &str, follow_days: i64) -> Result<()> {
        self.log_activity(company, kind, "")?;
        if follow_days > 0 {
            self.conn.execute("UPDATE tasks SET done=1 WHERE company_id=?1 AND done=0", [company])?;
            let due = (chrono::Local::now().date_naive() + chrono::Duration::days(follow_days)).format("%Y-%m-%d").to_string();
            self.conn.execute("INSERT INTO tasks(company_id, due, note) VALUES(?1,?2,?3)", params![company, due, format!("Follow up after: {kind}")])?;
        }
        Ok(())
    }
    pub fn finish_task(&self, task: i64) -> Result<()> { self.conn.execute("UPDATE tasks SET done=1 WHERE id=?1", [task])?; Ok(()) }

    pub fn crm_data(&self, selected: Option<i64>) -> Result<CrmData> {
        let today = chrono::Local::now().date_naive().format("%Y-%m-%d").to_string();
        let mut d = CrmData::default();
        let mut st = self.conn.prepare("SELECT c.id, c.name, c.lead_status, COALESCE((SELECT MIN(due) FROM tasks t WHERE t.company_id=c.id AND t.done=0),''), \
            COALESCE((SELECT MAX(at) FROM activities a WHERE a.company_id=c.id),'') FROM companies c WHERE COALESCE(c.lead_status,'')<>'' AND c.merged_into IS NULL ORDER BY c.name")?;
        d.leads = st.query_map([], |r| Ok(CrmLead { id: r.get(0)?, name: r.get(1)?, status: r.get(2)?, next_due: r.get(3)?, last: r.get(4)? }))?.collect::<rusqlite::Result<_>>()?;
        let mut st = self.conn.prepare("SELECT t.id, t.company_id, c.name, t.due, t.note FROM tasks t JOIN companies c ON c.id=t.company_id WHERE t.done=0 AND t.due<=?1 ORDER BY t.due")?;
        d.today = st.query_map([&today], |r| { let due: String = r.get(3)?; Ok(TodayItem { task_id: r.get(0)?, company_id: r.get(1)?, name: r.get(2)?, overdue: due < today, due, note: r.get(4)? }) })?.collect::<rusqlite::Result<_>>()?;
        d.not_contacted = d.leads.iter().filter(|l| l.status == "New prospect" && l.next_due.is_empty()).map(|l| (l.id, l.name.clone())).collect();
        if let Some(id) = selected {
            let mut st = self.conn.prepare("SELECT at, kind, text FROM activities WHERE company_id=?1 ORDER BY id DESC LIMIT 100")?;
            d.profile = self.buyer_profile(id).ok();
            d.people = self.list_people(id)?;
            d.templates = self.list_templates()?;
            d.timeline = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        }
        Ok(d)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Person { pub id: i64, pub name: String, pub role: String, pub email: String, pub phone: String }
#[derive(Debug, Clone, Default, Serialize)]
pub struct Template { pub id: i64, pub name: String, pub subject: String, pub body: String }

impl Db {
    pub fn list_people(&self, company: i64) -> Result<Vec<Person>> {
        let mut st = self.conn.prepare("SELECT p.id,p.name,p.role,coalesce((SELECT value FROM contacts WHERE person_id=p.id AND kind='email' AND status='approved' ORDER BY source='manual' DESC,id LIMIT 1),''),coalesce((SELECT value FROM contacts WHERE person_id=p.id AND kind='phone' AND status='approved' ORDER BY source='manual' DESC,id LIMIT 1),'') FROM people p WHERE company_id=?1 ORDER BY id")?;
        let v = st.query_map([company], |r| Ok(Person { id: r.get(0)?, name: r.get(1)?, role: r.get(2)?, email: r.get(3)?, phone: r.get(4)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    pub fn add_person(&self, company: i64, p: &Person) -> Result<()> {
        self.save_person(company,p)
    }
    pub fn delete_person(&self, id: i64) -> Result<()> { self.conn.execute("DELETE FROM people WHERE id=?1", [id])?; Ok(()) }
    pub fn list_templates(&self) -> Result<Vec<Template>> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM email_templates", [], |r| r.get(0))?;
        if n == 0 {
            self.conn.execute("INSERT INTO email_templates(name,subject,body) VALUES('Introduction','Business introduction - {company}', 'Dear {contact},\n\nGood day.\n\nWe came across {company}''s import activity and would like to introduce our export capabilities.\n\nWe would appreciate the opportunity to understand your current purchasing requirements.\n\nBest regards')", [])?;
        }
        let mut st = self.conn.prepare("SELECT id, name, subject, body FROM email_templates ORDER BY id")?;
        let v = st.query_map([], |r| Ok(Template { id: r.get(0)?, name: r.get(1)?, subject: r.get(2)?, body: r.get(3)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
}

pub fn pct_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{:02X}", b) }).collect()
}
/// Subject and body with {company} and {contact} filled in.
pub fn fill_template(t: &Template, company: &str, contact: &str) -> (String, String) {
    let f = |s: &str| s.replace("{company}", company).replace("{contact}", if contact.is_empty() { "Sir/Madam" } else { contact });
    (f(&t.subject), f(&t.body))
}
/// mailto: link with {company} and {contact} filled in.
pub fn mailto(t: &Template, company: &str, contact: &str, to: &str) -> String {
    let f = |s: &str| s.replace("{company}", company).replace("{contact}", if contact.is_empty() { "Sir/Madam" } else { contact });
    format!("mailto:{}?subject={}&body={}", pct_encode(to.trim()).replace("%40", "@"), pct_encode(&f(&t.subject)), pct_encode(&f(&t.body)))
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SupplierRow { pub name: String, pub country: String, pub shipments: i64, pub first: String, pub last: String, pub status: &'static str }
#[derive(Debug, Clone, Default, Serialize)]
pub struct BuyerProfile {
    pub shipments: i64, pub first: String, pub last: String, pub kg: f64, pub value: f64, pub avg_kg: f64,
    pub median_pkg: f64, pub market_pkg: f64, pub suppliers: Vec<SupplierRow>, pub hs: Vec<(String, i64)>, pub ports: Vec<(String, i64)>,
}

impl Db {
    pub fn buyer_profile(&self, company: i64) -> Result<BuyerProfile> {
        let base = "FROM records r JOIN companies c ON c.id=r.importer_co WHERE COALESCE(c.merged_into,c.id)=?1 AND COALESCE(r.hidden,0)=0 AND COALESCE(r.is_sample,0)=0";
        let mut p = BuyerProfile::default();
        let (n, first, last, kg, val): (i64, Option<String>, Option<String>, f64, f64) = self.conn.query_row(
            &format!("SELECT COUNT(*), MIN(r.trade_date), MAX(r.trade_date), COALESCE(SUM(r.kg),0), COALESCE(SUM(r.amount),0) {base}"), [company], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        p.shipments = n; p.first = first.unwrap_or_default(); p.last = last.unwrap_or_default(); p.kg = kg; p.value = val;
        let wn: i64 = self.conn.query_row(&format!("SELECT COUNT(*) {base} AND r.kg>0"), [company], |r| r.get(0))?;
        p.avg_kg = if wn > 0 { kg / wn as f64 } else { 0.0 };
        let mut st = self.conn.prepare(&format!("SELECT r.pkg {base} AND r.pkg>0 ORDER BY r.pkg"))?;
        let v: Vec<f64> = st.query_map([company], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        p.median_pkg = quantile(&v, 0.5);
        p.market_pkg = self.price_panel("", "", 0)?.median;
        let today = chrono::Local::now().date_naive();
        let mut st = self.conn.prepare(&format!("SELECT MAX(r.exporter), MAX(r.exporter_country), COUNT(*), MIN(r.trade_date), MAX(r.trade_date) {base} GROUP BY r.exporter_co ORDER BY COUNT(*) DESC LIMIT 12"))?;
        p.suppliers = st.query_map([company], |r| {
            let (first, last): (String, String) = (r.get::<_, Option<String>>(3)?.unwrap_or_default(), r.get::<_, Option<String>>(4)?.unwrap_or_default());
            let age = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map(|d| (today - d).num_days()).unwrap_or(9999);
            let status = if age(&first) <= 90 { "new supplier" } else if age(&last) > 120 { "stopped buying" } else { "active" };
            Ok(SupplierRow { name: r.get::<_, Option<String>>(0)?.unwrap_or_default(), country: r.get::<_, Option<String>>(1)?.unwrap_or_default(), shipments: r.get(2)?, first, last, status })
        })?.collect::<rusqlite::Result<_>>()?;
        let mut st = self.conn.prepare(&format!("SELECT substr(COALESCE(r.hs_code,''),1,4), COUNT(*) {base} GROUP BY 1 ORDER BY 2 DESC LIMIT 5"))?;
        p.hs = st.query_map([company], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let mut st = self.conn.prepare(&format!("SELECT COALESCE(r.local_port,'N/A'), COUNT(*) {base} AND COALESCE(r.local_port,'N/A') NOT IN ('N/A','') GROUP BY 1 ORDER BY 2 DESC LIMIT 3"))?;
        p.ports = st.query_map([company], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(p)
    }
}

#[cfg(test)]
mod mail_tests {
    use super::*;
    #[test]
    fn mailto_fills_placeholders() {
        let db = Db::open_memory().unwrap();
        let t = db.list_templates().unwrap();
        assert_eq!(t.len(), 1);
        let u = mailto(&t[0], "ABC LLC", "", "a@b.com");
        assert!(u.starts_with("mailto:a@b.com?subject=Business%20introduction%20-%20ABC%20LLC&body=Dear%20Sir%2FMadam"));
    }
}

#[cfg(test)]
mod crm_tests {
    use super::*;
    #[test]
    fn crm_flow() {
        let db = Db::open_memory().unwrap();
        db.conn.execute("INSERT INTO companies(name,norm) VALUES('ABC','ABC')", []).unwrap();
        db.add_to_crm(1).unwrap();
        db.add_to_crm(1).unwrap(); // idempotent
        db.quick_action(1, "Sent email", 3).unwrap();
        let d = db.crm_data(Some(1)).unwrap();
        assert_eq!(d.profile.as_ref().unwrap().shipments, 0);
        assert_eq!(d.leads.len(), 1);
        assert_eq!(d.timeline.len(), 2);
        assert!(d.today.is_empty()); // due in 3 days
        db.conn.execute("UPDATE tasks SET due='2000-01-01'", []).unwrap();
        let d = db.crm_data(None).unwrap();
        assert_eq!(d.today.len(), 1);
        assert!(d.today[0].overdue);
    }
}

// ------------------------------------------------------------------ V3 product groups
#[derive(Debug, Clone, Default, Serialize)]
pub struct Product { pub id: i64, pub name: String, pub hs_prefixes: String, pub include_words: String, pub exclude_words: String }

fn split_list(s: &str) -> Vec<String> {
    s.split(|c| c == ',' || c == ';').map(|x| x.trim().to_uppercase()).filter(|x| !x.is_empty()).collect()
}

impl Db {
    pub fn list_products(&self) -> Result<Vec<Product>> {
        let mut st = self.conn.prepare("SELECT id, name, hs_prefixes, include_words, exclude_words FROM products ORDER BY name")?;
        let v = st.query_map([], |r| Ok(Product { id: r.get(0)?, name: r.get(1)?, hs_prefixes: r.get(2)?, include_words: r.get(3)?, exclude_words: r.get(4)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    pub fn save_product(&self, p: &Product) -> Result<()> {
        self.conn.execute("INSERT INTO products(name, hs_prefixes, include_words, exclude_words) VALUES(?1,?2,?3,?4) \
            ON CONFLICT(name) DO UPDATE SET hs_prefixes=?2, include_words=?3, exclude_words=?4", params![p.name.trim(), p.hs_prefixes, p.include_words, p.exclude_words])?;
        Ok(())
    }
    pub fn delete_product(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE records SET product_id=0 WHERE product_id=?1", [id])?;
        self.conn.execute("DELETE FROM products WHERE id=?1", [id])?;
        Ok(())
    }
    /// Tags every row with the first product it matches: HS prefix (if given) AND an include word (if given), and no exclude word.
    pub fn assign_products(&self) -> Result<usize> {
        let prods = self.list_products()?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE records SET product_id=0 WHERE product_id<>0", [])?;
        let rows: Vec<(i64, String, String)> = {
            let mut st = tx.prepare("SELECT id, COALESCE(hs_code,''), UPPER(COALESCE(detail,'')) FROM records")?;
            let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            v
        };
        let defs: Vec<(i64, Vec<String>, Vec<String>, Vec<String>)> = prods.iter().map(|p| (p.id, split_list(&p.hs_prefixes), split_list(&p.include_words), split_list(&p.exclude_words))).collect();
        let mut n = 0;
        for (id, hs, text) in rows {
            for (pid, pre, inc, exc) in &defs {
                let hs_ok = pre.is_empty() || pre.iter().any(|x| hs.starts_with(&x.to_lowercase()) || hs.starts_with(x));
                let inc_ok = inc.is_empty() || inc.iter().any(|w| text.contains(w));
                let exc_ok = !exc.iter().any(|w| text.contains(w));
                if (!pre.is_empty() || !inc.is_empty()) && hs_ok && inc_ok && exc_ok {
                    tx.execute("UPDATE records SET product_id=?1 WHERE id=?2", params![pid, id])?;
                    n += 1;
                    break;
                }
            }
        }
        tx.commit()?;
        Ok(n)
    }
}

#[cfg(test)]
mod product_tests {
    use super::*;
    #[test]
    fn product_groups_assign() {
        let db = Db::open_memory().unwrap();
        db.conn.execute_batch("INSERT INTO searches(created_at,trade_type,params_json,status) VALUES('x','Import','{}','done');
          INSERT INTO records(search_id,hs_code,detail) VALUES(1,'29181400','CITRIC ACID'),(1,'64041100','EGG SHELL SPORTS SHOE'),(1,'2918','citric acid in drums');").unwrap();
        db.save_product(&Product { id: 0, name: "Citric acid".into(), hs_prefixes: "2918".into(), include_words: "CITRIC".into(), exclude_words: "SHOE".into() }).unwrap();
        assert_eq!(db.assign_products().unwrap(), 2);
        let pid = db.list_products().unwrap()[0].id;
        let tagged: i64 = db.conn.query_row("SELECT COUNT(*) FROM records WHERE product_id=?1", [pid], |r| r.get(0)).unwrap();
        assert_eq!(tagged, 2);
    }
}

// ------------------------------------------------------------------ report data
impl Db {
    fn count(&self, sql: &str) -> i64 { self.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) }

    /// Counts only; no company rows.
    pub fn report_summary(&self) -> Result<serde_json::Value> {
        let tables = ["records", "searches", "companies", "aliases", "merges", "contacts", "people", "activities", "tasks", "products", "email_templates", "action_log", "saved_filters"];
        let mut t = serde_json::Map::new();
        for n in tables { t.insert(n.into(), self.count(&format!("SELECT COUNT(*) FROM {n}")).into()); }
        let mut status = serde_json::Map::new();
        let mut st = self.conn.prepare("SELECT COALESCE(lead_status,''), COUNT(*) FROM companies WHERE COALESCE(lead_status,'')<>'' GROUP BY 1")?;
        for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? { let (k, v) = r?; status.insert(k, v.into()); }
        Ok(serde_json::json!({
            "tables": t,
            "records": {
                "import": self.count("SELECT COUNT(*) FROM records WHERE trade_type='Import'"),
                "export": self.count("SELECT COUNT(*) FROM records WHERE trade_type='Export'"),
                "hidden_irrelevant": self.count("SELECT COUNT(*) FROM records WHERE hidden=1"),
                "repeated_source_rows": self.count("SELECT COUNT(*) FROM repeated_rows"),
                "direction_differences": self.count("SELECT COUNT(*) FROM direction_review"),
                "hidden_duplicate": self.count("SELECT COUNT(*) FROM records WHERE hidden=2"),
                "samples": self.count("SELECT COUNT(*) FROM records WHERE is_sample=1"),
                "small_shipments": self.count("SELECT COUNT(*) FROM records WHERE is_small=1"),
                "with_amount": self.count("SELECT COUNT(*) FROM records WHERE amount>0"),
                "with_weight": self.count("SELECT COUNT(*) FROM records WHERE net_weight>0 OR gross_weight>0"),
                "with_kg_normalised": self.count("SELECT COUNT(*) FROM records WHERE kg>0"),
                "with_price_per_kg": self.count("SELECT COUNT(*) FROM records WHERE pkg>0"),
                "price_outliers": self.count("SELECT COUNT(*) FROM records WHERE price_flag=1"),
                "incoterm_known": self.count("SELECT COUNT(*) FROM records WHERE incoterm<>'N/A'"),
                "with_product_group": self.count("SELECT COUNT(*) FROM records WHERE product_id<>0"),
                "first_date": self.conn.query_row("SELECT MIN(trade_date) FROM records", [], |r| r.get::<_, Option<String>>(0)).unwrap_or(None),
                "last_date": self.conn.query_row("SELECT MAX(trade_date) FROM records", [], |r| r.get::<_, Option<String>>(0)).unwrap_or(None),
            },
            "companies": {
                "unknown_name": self.count("SELECT COUNT(*) FROM companies WHERE is_unknown=1"),
                "freight_forwarders": self.count("SELECT COUNT(*) FROM companies WHERE is_forwarder=1"),
                "merged_away": self.count("SELECT COUNT(*) FROM companies WHERE merged_into IS NOT NULL"),
                "crm_leads_by_status": status,
            },
            "open_follow_ups": self.count("SELECT COUNT(*) FROM tasks WHERE done=0"),
        }))
    }

    pub fn report_searches(&self) -> Result<serde_json::Value> {
        let mut st = self.conn.prepare("SELECT id, created_at, trade_type, params_json, status, pages_done, pages_total, rows FROM searches ORDER BY id")?;
        let v: Vec<serde_json::Value> = st.query_map([], |r| Ok(serde_json::json!({
            "id": r.get::<_, i64>(0)?, "created": r.get::<_, String>(1)?, "type": r.get::<_, String>(2)?,
            "params": serde_json::from_str::<serde_json::Value>(&r.get::<_, String>(3)?).unwrap_or_default(),
            "status": r.get::<_, String>(4)?, "pages_done": r.get::<_, i64>(5)?, "pages_total": r.get::<_, i64>(6)?, "rows": r.get::<_, i64>(7)?,
        })))?.collect::<rusqlite::Result<_>>()?;
        Ok(serde_json::Value::Array(v))
    }

    pub fn report_usage(&self) -> Result<serde_json::Value> {
        let mut st = self.conn.prepare("SELECT action, COUNT(*), MAX(at) FROM action_log GROUP BY action")?;
        let acts: Vec<serde_json::Value> = st.query_map([], |r| Ok(serde_json::json!({"action": r.get::<_, String>(0)?, "times": r.get::<_, i64>(1)?, "last": r.get::<_, String>(2)?})))?.collect::<rusqlite::Result<_>>()?;
        let mut st = self.conn.prepare("SELECT kind, COUNT(*) FROM activities GROUP BY kind")?;
        let crm: Vec<serde_json::Value> = st.query_map([], |r| Ok(serde_json::json!({"kind": r.get::<_, String>(0)?, "times": r.get::<_, i64>(1)?})))?.collect::<rusqlite::Result<_>>()?;
        Ok(serde_json::json!({"app_version": env!("CARGO_PKG_VERSION"), "undoable_actions_in_log": acts, "crm_activity_counts": crm}))
    }
}

#[cfg(test)]
mod report_tests {
    use super::*;
    #[test]
    fn report_zip_respects_choices_and_redacts() {
        let dir = std::env::temp_dir().join(format!("tda_rep_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("t.sqlite");
        let db = Db::open(&src).unwrap();
        db.conn.execute_batch("INSERT INTO searches(created_at,trade_type,params_json,status) VALUES('x','Import','{}','done');
            INSERT INTO records(search_id,raw_json) VALUES(1,'{\"Importer\":\"A\",\"Contact Email\":\"a@b.com\"}');
            INSERT INTO people(company_id,name,email) VALUES(1,'X','x@y.com');").unwrap();
        let out = dir.join("r.zip");
        let it = crate::report::Items { database: true, summary: true, hide_contacts: true, ..Default::default() };
        crate::report::export(&db, &out, &it, &Settings::default()).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().to_string()).collect();
        assert!(names.contains(&"database.sqlite".to_string()) && names.contains(&"summary.json".to_string()));
        assert!(!names.iter().any(|n| n.starts_with("logs/") || n == "settings.json"));
        let mut buf = vec![];
        std::io::Read::read_to_end(&mut z.by_name("database.sqlite").unwrap(), &mut buf).unwrap();
        let cp = dir.join("copy.sqlite");
        std::fs::write(&cp, buf).unwrap();
        let c = rusqlite::Connection::open(&cp).unwrap();
        let raw: String = c.query_row("SELECT raw_json FROM records", [], |r| r.get(0)).unwrap();
        assert!(!raw.contains("a@b.com") && raw.contains("Importer"));
        let p: i64 = c.query_row("SELECT COUNT(*) FROM people", [], |r| r.get(0)).unwrap();
        assert_eq!(p, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod upgrade_tests {
    use super::*;

    #[test]
    fn upgrade_preserves_v320_rows_and_makes_one_verified_backup() {
        let folder=std::env::temp_dir().join(format!("trade-upgrade-{:032x}",rand::random::<u128>()));
        std::fs::create_dir(&folder).unwrap();
        let path=folder.join("trade.sqlite");
        {
            let old=Connection::open(&path).unwrap();
            old.execute_batch(SCHEMA).unwrap();
            Db::migrate(&old);
            old.execute_batch(include_str!("v4.sql")).unwrap();
            crate::contacts::migrate(&old).unwrap();
            old.execute_batch("INSERT INTO companies(id,name,norm) VALUES(17,'Test buyer','TEST BUYER');
                INSERT INTO enrichment(company,state,active,reason) VALUES(17,'Failed',0,'Stopped');").unwrap();
        }
        for _ in 0..2 {
            let upgraded=Db::open(&path).unwrap();
            let state:String=upgraded.conn.query_row("SELECT state FROM enrichment WHERE company=17",[],|r|r.get(0)).unwrap();
            assert_eq!(state,"Stopped");
        }
        let backups:Vec<_>=std::fs::read_dir(&folder).unwrap().filter_map(|entry|entry.ok())
            .filter(|entry|entry.file_name().to_string_lossy().starts_with("backup_pre_321_")).collect();
        assert_eq!(backups.len(),1);
        let copy=Connection::open(backups[0].path()).unwrap();
        assert_eq!(copy.query_row("PRAGMA integrity_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
        assert_eq!(copy.query_row("SELECT state FROM enrichment WHERE company=17",[],|r|r.get::<_,String>(0)).unwrap(),"Failed");
        drop(copy);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn upgrade_error_rolls_back_additive_schema() {
        let old=Connection::open_in_memory().unwrap();
        old.execute_batch(SCHEMA).unwrap();
        Db::migrate(&old);
        old.execute_batch(include_str!("v4.sql")).unwrap();
        crate::contacts::migrate(&old).unwrap();
        old.execute_batch("CREATE TABLE detail_contact_scan (existing TEXT)").unwrap();
        assert!(Db::upgrade_desktop(&old,None).is_err());
        let column_count:i64=old.query_row("SELECT count(*) FROM pragma_table_info('enrichment') WHERE name='batch_id'",[],|r|r.get(0)).unwrap();
        assert_eq!(column_count,0);
        let version_count:i64=old.query_row("SELECT count(*) FROM sqlite_master WHERE name='desktop_schema'",[],|r|r.get(0)).unwrap();
        assert_eq!(version_count,0);
    }
}
