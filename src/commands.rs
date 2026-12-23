//! The command handler shared by the desktop console and MCP.
use crate::{
    agent, app_controls::Controls, contacts, db, detail_contacts, enrich, logging, settings,
};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Browser {
    pub obscura: String,
}

impl Browser {
    pub fn path(&self) -> PathBuf {
        if self.obscura.trim().is_empty() {
            PathBuf::from(r"C:\obscura\obscura.exe")
        } else {
            PathBuf::from(self.obscura.trim())
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Permissions {
    pub contacts: bool,
    pub logs: bool,
    pub controls: bool,
}

impl Permissions {
    pub const DESKTOP: Self = Self {
        contacts: true,
        logs: true,
        controls: true,
    };
}

#[derive(Clone)]
pub struct Service(Arc<Inner>);

struct Inner {
    database: PathBuf,
    browser: Mutex<Browser>,
    controls: Mutex<Option<Controls>>,
    sources: Mutex<HashMap<String, Vec<Value>>>,
    #[cfg(test)]
    fixture_page: Option<Value>,
}

impl Service {
    pub fn new(database: PathBuf, browser: Browser) -> Self {
        Self(Arc::new(Inner {
            database,
            browser: Mutex::new(browser),
            controls: Mutex::new(None),
            sources: Mutex::new(HashMap::new()),
            #[cfg(test)]
            fixture_page: None,
        }))
    }

    #[cfg(test)]
    pub(crate) fn with_fixture_page(mut self, page: Value) -> Self {
        Arc::get_mut(&mut self.0).unwrap().fixture_page = Some(page);
        self
    }

    pub fn set_browser(&self, browser: Browser) {
        if let Ok(mut current) = self.0.browser.lock() {
            *current = browser;
        }
    }

    pub fn attach_window(&self, window: isize) {
        if let Ok(mut current) = self.0.controls.lock() {
            if current.is_none() {
                *current = Controls::attach(window);
            }
        }
    }

    fn controls(&self) -> Result<Controls> {
        self.0
            .controls
            .lock()
            .ok()
            .and_then(|item| item.clone())
            .context("Windows app controls unavailable")
    }

    pub fn execute(&self, command: &str, args: Value, permission: Permissions) -> Result<Value> {
        if command == "help" {
            return help(args);
        }
        let db = db::Db::open(&self.0.database)?;
        self.execute_with(&db, command, args, permission)
    }

    pub(crate) fn execute_with(
        &self,
        db: &db::Db,
        command: &str,
        args: Value,
        p: Permissions,
    ) -> Result<Value> {
        let a = Args::new(&args)?;
        match command {
            "dashboard" => value(db.overview()?),
            "company.list" => {
                let limit = a.limit(50)?;
                let rows = db.list_companies(
                    a.text("query")?,
                    a.flag("starred")?,
                    limit as i64,
                    a.offset()? as i64,
                )?;
                page(
                    rows.into_iter()
                        .map(|mut row| {
                            if !p.contacts {
                                row.tags.clear();
                            }
                            row
                        })
                        .collect(),
                    &a,
                    limit,
                )
            }
            "company.get" => {
                let mut info = db.company_info(a.id("id")?)?;
                if !p.contacts {
                    info.notes.clear();
                    info.tags.clear();
                }
                project(value(info)?, &a)
            }
            "company.intelligence" => {
                let id = a.id("id")?;
                let mut profile = db.buyer_profile(id)?;
                profile.suppliers.truncate(a.limit(40)?);
                project(value(profile)?, &a)
            }
            "company.compare" => {
                let ids = a.ids("ids", 4)?;
                value(
                    ids.into_iter()
                        .map(|id| {
                            let mut profile = db.buyer_profile(id)?;
                            profile.suppliers.truncate(10);
                            Ok(json!({"id":id,"profile":profile}))
                        })
                        .collect::<Result<Vec<_>>>()?,
                )
            }
            "contact.list" => {
                require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
                let company = a.id("company_id")?;
                let kind = a.text("kind")?;
                let status = a.text_or("status", "approved")?;
                ensure!(
                    ["approved", "pending", "rejected", "all"].contains(&status),
                    "Invalid contact status"
                );
                let limit = a.limit(50)?;
                let offset = a.offset()?;
                let mut query=db.conn.prepare("SELECT v.id,v.person_id,v.kind,v.value,v.source,v.url,v.observed,v.confidence,v.status,
                    coalesce(p.name,v.candidate,''),coalesce(p.role,v.designation,'')
                    FROM contacts v LEFT JOIN people p ON p.id=v.person_id WHERE v.company_id=?1
                    AND (?2='' OR v.kind=?2) AND (?3='all' OR v.status=?3) ORDER BY v.id LIMIT ?4 OFFSET ?5")?;
                let rows=query.query_map(params![company,kind,status,limit as i64,offset as i64],|r|Ok(json!({
                    "id":r.get::<_,i64>(0)?,"person_id":r.get::<_,i64>(1)?,"kind":r.get::<_,String>(2)?,
                    "value":r.get::<_,String>(3)?,"source":r.get::<_,String>(4)?,"url":r.get::<_,String>(5)?,
                    "date":r.get::<_,String>(6)?,"confidence":r.get::<_,String>(7)?,"status":r.get::<_,String>(8)?,
                    "person":r.get::<_,String>(9)?,"role":r.get::<_,String>(10)?
                })))?.collect::<rusqlite::Result<Vec<_>>>()?;
                page(rows, &a, limit)
            }
            "record.list" => {
                let filter = filter(&a, p)?;
                let requested = a.text_or("sort", "Date")?;
                let sort = db::SORT_COLS
                    .iter()
                    .find(|(label, _)| label.eq_ignore_ascii_case(requested))
                    .context("Unknown sort column")?
                    .0;
                let order = a.text_or("order", "desc")?;
                ensure!(matches!(order, "asc" | "desc"), "order must be asc or desc");
                let limit = a.limit(50)?;
                let rows = db.query_records(
                    &filter,
                    sort,
                    order == "desc",
                    limit as i64,
                    a.offset()? as i64,
                )?;
                page(
                    rows.into_iter().map(|row| safe_record(row, p)).collect(),
                    &a,
                    limit,
                )
            }
            "record.get" => {
                let id = record_id(&a)?;
                let row = db.get_record(id)?.context("Shipment not found")?;
                let mut output = value(safe_record(row, p))?;
                if a.flag("raw")? {
                    require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
                    output["raw"] = value(db.record_raw(id)?)?;
                }
                project(output, &a)
            }
            "record.count" => value(db.count_records(&filter(&a, p)?)?),
            "filter.list" => {
                require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
                paged(db.list_filters()?, &a)
            }
            "analysis.totals" => value(db.totals(&filter(&a, p)?)?),
            "analysis.monthly" => paged(db.monthly(&filter(&a, p)?)?, &a),
            "analysis.rank" => value(db.top(
                &filter(&a, p)?,
                dimension(a.text_or("dimension", "importer")?)?,
                metric(a.text_or("metric", "amount")?)?,
                a.limit(100)?,
            )?),
            "analysis.flow" => value(db.country_flow(&filter(&a, p)?, a.limit(100)?)?),
            "price.list" => value(db.price_by(
                &filter(&a, p)?,
                price_group(a.text_or("group", "month")?)?,
                a.flag("per_kg")?,
                a.limit(100)?,
            )?),
            "price.outliers" => {
                value(db.price_outliers(&filter(&a, p)?, a.flag("per_kg")?, a.limit(100)?)?)
            }
            "price.panel" => value(db.price_panel(
                a.text("hs")?,
                a.text("incoterm")?,
                a.number_or("product_id", 0)?,
            )?),
            "price.country" => paged(db.country_prices(a.number_or("product_id", 0)?)?, &a),
            "opportunity.list" => paged(
                db.opportunities(
                    a.offset()?.saturating_add(a.limit(50)?),
                    a.number_or("product_id", 0)?,
                )?,
                &a,
            ),
            "product.list" => paged(db.list_products()?, &a),
            "merge.list" => paged(db.list_merges()?, &a),
            "merge.suggestions" => value(db.merge_suggestions(a.limit(100)?)?),
            "crm.list" => {
                let crm = db.crm_data(None)?;
                paged(crm.leads, &a)
            }
            "crm.get" => {
                require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
                let mut crm = db.crm_data(Some(a.id("company_id")?))?;
                let limit = a.limit(50)?;
                crm.people.truncate(limit);
                crm.timeline.truncate(limit);
                project(
                    json!({"people":crm.people,"profile":crm.profile,"timeline":crm.timeline}),
                    &a,
                )
            }
            "crm.followups" => {
                require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
                paged(db.crm_data(None)?.today, &a)
            }
            "crm.templates" => {
                require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
                paged(db.list_templates()?, &a)
            }
            "collection.list" => {
                let rows = db
                    .list_searches()?
                    .into_iter()
                    .map(|mut row| {
                        if !p.contacts {
                            row.params_json.clear();
                        }
                        row
                    })
                    .collect();
                paged(rows, &a)
            }
            "collection.status" => {
                let last = db.list_searches()?.into_iter().next().map(|mut row| {
                    if !p.contacts {
                        row.params_json.clear();
                    }
                    row
                });
                value(last)
            }
            "detail.list" => {
                require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
                let scope = match (a.optional_id("record_id")?, a.optional_id("company_id")?) {
                    (Some(id), None) => detail_contacts::Scope::Record(id),
                    (None, Some(id)) => detail_contacts::Scope::Company(id),
                    (None, None) => detail_contacts::Scope::All,
                    _ => bail!("Choose one detail scope"),
                };
                let limit = a.limit(40)?;
                let mut rows = detail_contacts::candidates(
                    db,
                    a.number_or("after", 0)?,
                    a.text_or("status", "pending")?,
                    scope,
                )?;
                rows.truncate(limit);
                let next = rows.last().map(|row| row.id);
                let data = rows
                    .into_iter()
                    .map(|mut row| {
                        row.detail = row.detail.chars().take(700).collect();
                        row
                    })
                    .collect::<Vec<_>>();
                let next_after = next.filter(|_| data.len() == limit);
                Ok(json!({"items":project(value(data)?,&a)?,"next_after":next_after}))
            }
            "report.summary" => db.report_summary(),
            "report.usage" => db.report_usage(),
            "logs.list" => {
                require(p.logs, "LOG_ACCESS_REQUIRED")?;
                let query = a.text("query")?.to_ascii_lowercase();
                let module = a.text("module")?;
                let batch = a.text("batch")?;
                let job = a.optional_id("job_id")?;
                let failure = a.flag("failures_only")?;
                let directory = self
                    .0
                    .database
                    .parent()
                    .context("Database directory unavailable")?;
                let rows = logging::activity_at(directory)
                    .into_iter()
                    .filter(|event| {
                        (module.is_empty() || event.module == module)
                            && (batch.is_empty() || event.batch.as_deref() == Some(batch))
                            && (job.is_none() || event.job == job)
                            && (!failure || !event.success)
                            && (event.action.to_ascii_lowercase().contains(&query)
                                || event
                                    .code
                                    .as_deref()
                                    .unwrap_or("")
                                    .to_ascii_lowercase()
                                    .contains(&query))
                    })
                    .collect::<Vec<_>>();
                paged(rows, &a)
            }
            "logs.app" => {
                require(p.logs, "LOG_ACCESS_REQUIRED")?;
                let current = self.0.database.with_file_name("app.log");
                let small = |path: &std::path::Path| {
                    std::fs::metadata(path)
                        .ok()
                        .filter(|m| m.len() <= 4 * 1024 * 1024)
                        .and_then(|_| std::fs::read_to_string(path).ok())
                };
                let query = a.text("query")?.to_ascii_lowercase();
                let offset = a.offset()?;
                let limit = a.limit(50)?;
                let lines = small(&current)
                    .into_iter()
                    .chain(small(&current.with_file_name("app.log.1")));
                let mut matches = Vec::new();
                for log in lines {
                    matches.extend(log.lines().rev().filter_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        let sensitive = [
                            "authorization",
                            "bearer ",
                            "password",
                            "secret",
                            "api key",
                            "token",
                            "pairing key",
                        ]
                        .iter()
                        .any(|word| lower.contains(word));
                        (!sensitive && lower.contains(&query))
                            .then(|| line.chars().take(400).collect::<String>())
                    }));
                }
                Ok(
                    json!({"items":matches.into_iter().skip(offset).take(limit).collect::<Vec<_>>()}),
                )
            }
            "cleanup.preview" => {
                let action = cleanup_action(a.required("action")?)?;
                Ok(json!({"action":action,"changes":db.plan_action(action)?.len()}))
            }
            "enrich.status" => enrich::diagnostics(db),
            "enrich.browser" => {
                let path = self
                    .0
                    .browser
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Browser configuration unavailable"))?
                    .path();
                agent::doctor(&path).map(|version| json!({"obscura":version}))
            }
            "enrich.next" => {
                let lead = scope(&a)?;
                let mut jobs = enrich::next(db, lead, 1)?;
                for job in &mut jobs {
                    if let Some(map) = job.as_object_mut() {
                        if let Some(known) = map.remove("known") {
                            let website = known
                                .as_array()
                                .and_then(|all| all.iter().find(|v| v[0] == "website"))
                                .and_then(|v| v[1].as_str())
                                .filter(|url| agent::public_page(url));
                            if let Some(website) = website {
                                map.insert("website_hint".into(), json!(website));
                            }
                        }
                        map.remove("people");
                        map.remove("product");
                    }
                }
                Ok(json!({"items":jobs}))
            }
            "enrich.page" => {
                let lease = lease(&a)?;
                let url = a.required("url")?;
                if let Ok(sources) = self.0.sources.lock() {
                    if let Some(page) = sources
                        .get(lease)
                        .and_then(|pages| pages.iter().find(|page| page["source_url"] == url))
                    {
                        ensure!(active(db, lease)?, "Inactive job");
                        return excerpt(page.clone());
                    }
                }
                let path = self
                    .0
                    .browser
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Browser configuration unavailable"))?
                    .path();
                let page = self.fetch(db, lease, url, &path)?;
                if page["state"] != "Failed" {
                    let mut sources = self
                        .0
                        .sources
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Source cache unavailable"))?;
                    if sources.len() >= 24 && !sources.contains_key(lease) {
                        sources.retain(|key, _| active(db, key).unwrap_or(false));
                        ensure!(
                            sources.len() < 24,
                            "Finish an active job before fetching more pages"
                        );
                    }
                    sources
                        .entry(lease.to_owned())
                        .or_default()
                        .push(page.clone());
                }
                excerpt(page)
            }
            "enrich.submit" => {
                let lease = lease(&a)?;
                let company = active_company(db, lease)?;
                let proposal = a.item("result").cloned().context("Missing result")?;
                let sources = self
                    .0
                    .sources
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Source cache unavailable"))?;
                let proposal = crate::enrichment_proof::verified_proposal(
                    proposal,
                    sources.get(lease).map(Vec::as_slice).unwrap_or_default(),
                    company,
                )?;
                let payload = serde_json::from_value(proposal)?;
                let state = enrich::submit(db, lease, payload)?;
                drop(sources);
                if let Ok(mut sources) = self.0.sources.lock() {
                    sources.remove(lease);
                }
                logging::event("enrichment", "command_submitted", true, Some(1), None);
                Ok(json!({"state":state}))
            }
            "enrich.fail" => {
                let lease = lease(&a)?;
                let result = agent::fail(db, lease, a.required("reason")?)?;
                if let Ok(mut sources) = self.0.sources.lock() {
                    sources.remove(lease);
                }
                Ok(result)
            }
            "controls.inspect" => {
                permit_controls(p)?;
                self.controls()?.inspect(a.offset()?, a.limit(50)?)
            }
            "controls.request" => {
                permit_controls(p)?;
                let prepared = self.controls()?.prepare(
                    a.required("id")?.to_owned(),
                    a.required("action")?.to_owned(),
                    a.text("value")?.to_owned(),
                )?;
                request(
                    db,
                    "control.perform",
                    json!({"id":prepared.id,"label":prepared.label}),
                )
            }
            "approval.status" => {
                let id = a.id("id")?;
                let status:Option<String>=db.conn.query_row("SELECT CASE WHEN decision='pending' AND created<=unixepoch()-600 THEN 'expired' ELSE decision END
                    FROM agent_requests WHERE id=?",[id],|r|r.get(0)).optional()?;
                Ok(json!({"id":id,"status":status.context("Unknown approval request")?}))
            }
            "approval.request" => {
                let operation = a.required("operation")?;
                let arguments = a.item("arguments").cloned().unwrap_or_else(|| json!({}));
                validate_change(operation, &arguments, p)?;
                request(db, operation, arguments)
            }
            _ => bail!("Unknown command. Use help."),
        }
    }

    fn fetch(&self, db: &db::Db, lease: &str, url: &str, path: &std::path::Path) -> Result<Value> {
        #[cfg(test)]
        if let Some(page) = &self.0.fixture_page {
            ensure!(
                active(db, lease)? && page["source_url"] == url,
                "Unexpected test source"
            );
            return Ok(page.clone());
        }
        agent::fetch_page(db, lease, url, path, None, || active(db, lease))
    }

    pub fn apply_approved(&self, operation: &str, db: &db::Db, args: Value) -> Result<Value> {
        let a = Args::new(&args)?;
        match operation {
            "control.perform" => {
                self.controls()?.perform(a.required("id")?.into())?;
                Ok(json!({"applied":true}))
            }
            "enrich.queue" => {
                let ids = a.ids("ids", 50)?;
                let config = enrich::Config::default();
                value(enrich::queue_batch(db, &ids, config, "", a.flag("retry")?)?)
            }
            "enrich.control" => {
                enrich::control(db, &a.ids("ids", 50)?, a.required("action")?)?;
                Ok(json!({"applied":true}))
            }
            "enrich.review" => value(enrich::review(
                db,
                a.id("company_id")?,
                a.optional_id("contact_id")?,
                a.flag("approve")?,
            )?),
            "company.rename" => applied(db.rename_company(a.id("id")?, a.required("name")?)),
            "company.metadata" => applied(db.set_company_meta(
                a.id("id")?,
                a.text("notes")?,
                a.text("tags")?,
                a.flag("starred")?,
            )),
            "company.merge" => value(db.merge_companies(a.id("from")?, a.id("to")?)?),
            "company.undo_merge" => applied(db.undo_merge(a.id("id")?)),
            "company.dismiss_merge" => applied(db.dismiss_suggestion(a.id("from")?, a.id("to")?)),
            "company.sample" => value(db.set_company_sample(a.id("id")?, a.flag("sample")?)?),
            "contact.save" => applied(db.manual_value(
                a.id("company_id")?,
                a.number_or("person_id", 0)?,
                a.number_or("id", 0)?,
                a.required("kind")?,
                a.required("value")?,
            )),
            "contact.delete" => applied(db.delete_contact(a.id("id")?)),
            "person.save" => applied(db.save_person(
                a.id("company_id")?,
                &db::Person {
                    id: a.number_or("id", 0)?,
                    name: a.required("name")?.into(),
                    role: a.text("role")?.into(),
                    email: a.text("email")?.into(),
                    phone: a.text("phone")?.into(),
                },
            )),
            "person.delete" => applied(db.delete_person(a.id("id")?)),
            "record.metadata" => applied(db.set_record_meta(
                record_id(&a)?,
                a.text("notes")?,
                a.text("tags")?,
                a.flag("starred")?,
            )),
            "record.sample" => applied(db.set_manual_sample(&a.ids("ids", 100)?, a.get("sample")?)),
            "filter.save" => {
                applied(db.save_filter(a.required("name")?, &filter(&a, Permissions::DESKTOP)?))
            }
            "filter.delete" => applied(db.delete_filter(a.id("id")?)),
            "product.save" => applied(db.save_product(&db::Product {
                id: a.number_or("id", 0)?,
                name: a.required("name")?.into(),
                hs_prefixes: a.text("hs_prefixes")?.into(),
                include_words: a.text("include_words")?.into(),
                exclude_words: a.text("exclude_words")?.into(),
            })),
            "product.delete" => applied(db.delete_product(a.id("id")?)),
            "product.assign" => value(db.assign_products()?),
            "crm.add" => applied(db.add_selected(&a.ids("ids", 50)?)),
            "crm.status" => {
                let status = a.required("status")?;
                ensure!(db::STATUSES.contains(&status), "Unknown CRM status");
                applied(db.set_status(a.id("company_id")?, status))
            }
            "crm.schedule" => {
                applied(db.schedule(a.id("company_id")?, a.required("due")?, a.text("note")?))
            }
            "crm.complete_task" => applied(db.finish_task(a.id("id")?)),
            "detail.scan" => value(detail_contacts::backfill(db, 500, a.flag("restart")?)?),
            "detail.reject" => value(detail_contacts::review(db, a.id("id")?, None)?),
            "detail.undo_reject" => value(detail_contacts::undo_rejection(db, a.id("id")?)?),
            "detail.assign" => value(detail_contacts::assign(
                db,
                a.id("id")?,
                detail_contacts::Assignment {
                    company: a.id("company_id")?,
                    value: a.required("value")?,
                    person: a.number_or("person_id", 0)?,
                    new_person: a.text("new_person")?,
                },
            )?),
            "cleanup.apply" => {
                let action = cleanup_action(a.required("action")?)?;
                let plan = db.plan_action(action)?;
                value(db.apply_action(action, &plan)?)
            }
            "cleanup.undo" => value(db.undo_last_action()?),
            "cleanup.merge" => value(db.auto_merge_exact()?),
            "cleanup.duplicates" => value(db.mark_duplicates()?),
            "cleanup.unknown" => value(db.mark_unknown_companies()?),
            "cleanup.contacts" => value(db.extract_contacts_and_forwarders()?),
            "cleanup.samples" => value(db.reapply_sample_rules(&settings::Settings::load())?),
            "cleanup.exclusions" => {
                value(db.apply_exclusions(&settings::Settings::load().exclude_words)?)
            }
            "collection.delete" => applied(db.delete_search(a.id("id")?)),
            _ => bail!("Unknown approved action"),
        }
    }
}

fn safe_record(mut row: db::RecordRow, p: Permissions) -> db::RecordRow {
    if !p.contacts {
        row.detail.clear();
        row.note.clear();
        row.tags.clear();
    }
    row
}

fn require(allowed: bool, label: &str) -> Result<()> {
    ensure!(allowed, "{label}");
    Ok(())
}
fn permit_controls(p: Permissions) -> Result<()> {
    require(
        p.controls && p.contacts && p.logs,
        "CONTROL_ACCESS_REQUIRED",
    )
}
fn value<T: serde::Serialize>(v: T) -> Result<Value> {
    Ok(serde_json::to_value(v)?)
}
fn applied(result: Result<()>) -> Result<Value> {
    result?;
    Ok(json!({"applied":true}))
}

pub fn request(db: &db::Db, operation: &str, args: Value) -> Result<Value> {
    let payload = serde_json::to_string(&args)?;
    ensure!(payload.len() <= 12 * 1024, "Approval payload too large");
    let added=db.conn.execute("INSERT INTO agent_requests(action,payload)
        SELECT ?1,?2 WHERE (SELECT count(*) FROM agent_requests WHERE decision='pending' AND created>unixepoch()-600)<8
        AND NOT EXISTS(SELECT 1 FROM agent_requests WHERE action=?1 AND payload=?2 AND decision='pending' AND created>unixepoch()-600)",
        params![operation,payload])?;
    ensure!(added == 1, "Request already pending or approval queue full");
    Ok(json!({"request":db.conn.last_insert_rowid(),"status":"approval required"}))
}

fn filter(a: &Args<'_>, p: Permissions) -> Result<db::Filter> {
    let filter: db::Filter = a.get("filter")?.unwrap_or_default();
    if !p.contacts {
        ensure!(
            filter.text.is_empty() && filter.specification.is_empty() && filter.tag.is_empty(),
            "CONTACT_ACCESS_REQUIRED"
        );
    }
    Ok(filter)
}

fn record_id(a: &Args<'_>) -> Result<i64> {
    if let Some(id) = a.optional_id("id")? {
        return Ok(id);
    }
    db::parse_record_code(a.required("record")?)
        .filter(|id| *id > 0)
        .context("Invalid shipment ID")
}

fn scope(a: &Args<'_>) -> Result<bool> {
    match a.text_or("scope", "opportunity")? {
        "lead" => Ok(true),
        "opportunity" => Ok(false),
        _ => bail!("scope must be lead or opportunity"),
    }
}

fn lease<'a>(a: &Args<'a>) -> Result<&'a str> {
    let job = a.required("job_id")?;
    ensure!(
        job.len() == 32 && job.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid job ID"
    );
    Ok(job)
}

fn active_company(db: &db::Db, job: &str) -> Result<i64> {
    db.conn
        .query_row(
            "SELECT company FROM enrichment WHERE lease=? AND state='Running' AND active=1",
            [job],
            |r| r.get(0),
        )
        .optional()?
        .context("Inactive job")
}

fn active(db: &db::Db, job: &str) -> Result<bool> {
    Ok(db.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM enrichment WHERE lease=? AND state='Running' AND active=1)",
        [job],
        |r| r.get(0),
    )?)
}

fn excerpt(mut page: Value) -> Result<Value> {
    if let Some(text) = page["untrusted_text"].as_str() {
        let chars = text.chars().count();
        page["untrusted_text"] = json!(text.chars().take(4500).collect::<String>());
        page["truncated"] = json!(chars > 4500);
    }
    Ok(page)
}

fn project(mut data: Value, a: &Args<'_>) -> Result<Value> {
    let Some(fields) = a.get::<Vec<String>>("fields")? else {
        return Ok(data);
    };
    ensure!(fields.len() <= 30, "Too many fields");
    let keep = |item: &mut Value| {
        if let Some(map) = item.as_object_mut() {
            map.retain(|key, _| fields.contains(key));
        }
    };
    if let Some(items) = data.as_array_mut() {
        for item in items {
            keep(item);
        }
    } else {
        keep(&mut data);
    }
    Ok(data)
}

fn page<T: serde::Serialize>(rows: Vec<T>, a: &Args<'_>, limit: usize) -> Result<Value> {
    let offset = a.offset()?;
    let next = (rows.len() == limit).then_some(offset + rows.len());
    Ok(json!({"items":project(value(rows)?,a)?,"next_offset":next}))
}

fn paged<T: serde::Serialize>(rows: Vec<T>, a: &Args<'_>) -> Result<Value> {
    let offset = a.offset()?;
    let limit = a.limit(50)?;
    page(
        rows.into_iter().skip(offset).take(limit).collect(),
        a,
        limit,
    )
}

fn dimension(name: &str) -> Result<db::Dim> {
    Ok(match name {
        "importer" => db::Dim::Importer,
        "exporter" => db::Dim::Exporter,
        "importer_country" => db::Dim::ImporterCountry,
        "exporter_country" => db::Dim::ExporterCountry,
        "hs" => db::Dim::Hs,
        "product" => db::Dim::Product,
        _ => bail!("Unknown ranking dimension"),
    })
}
fn metric(name: &str) -> Result<db::Metric> {
    Ok(match name {
        "amount" => db::Metric::Amount,
        "weight" => db::Metric::Weight,
        "count" => db::Metric::Count,
        _ => bail!("Unknown ranking metric"),
    })
}
fn price_group(name: &str) -> Result<db::PriceGroup> {
    Ok(match name {
        "month" => db::PriceGroup::Month,
        "importer" => db::PriceGroup::Importer,
        "exporter" => db::PriceGroup::Exporter,
        "importer_country" => db::PriceGroup::ImporterCountry,
        "exporter_country" => db::PriceGroup::ExporterCountry,
        _ => bail!("Unknown price group"),
    })
}
fn cleanup_action(name: &str) -> Result<&str> {
    ensure!(
        ["units", "price_kg", "incoterm", "outliers", "repeat"].contains(&name),
        "Unknown cleanup action"
    );
    Ok(name)
}

pub const CHANGES: &[&str] = &[
    "enrich.queue",
    "enrich.control",
    "enrich.review",
    "company.rename",
    "company.metadata",
    "company.merge",
    "company.undo_merge",
    "company.dismiss_merge",
    "company.sample",
    "contact.save",
    "contact.delete",
    "person.save",
    "person.delete",
    "record.metadata",
    "record.sample",
    "filter.save",
    "filter.delete",
    "product.save",
    "product.delete",
    "product.assign",
    "crm.add",
    "crm.status",
    "crm.schedule",
    "crm.complete_task",
    "detail.scan",
    "detail.reject",
    "detail.undo_reject",
    "detail.assign",
    "cleanup.apply",
    "cleanup.undo",
    "cleanup.merge",
    "cleanup.duplicates",
    "cleanup.unknown",
    "cleanup.contacts",
    "cleanup.samples",
    "cleanup.exclusions",
    "collection.delete",
    "desktop.collection_start",
    "desktop.collection_stop",
    "desktop.collection_resume",
    "desktop.export",
    "desktop.report",
    "desktop.backup",
    "desktop.restore",
    "desktop.open",
];

fn validate_change(operation: &str, args: &Value, p: Permissions) -> Result<()> {
    ensure!(CHANGES.contains(&operation), "Unknown approval operation");
    Args::new(args)?;
    if operation.starts_with("contact.")
        || operation.starts_with("person.")
        || operation.starts_with("detail.")
        || operation == "enrich.review"
        || operation == "crm.schedule"
    {
        require(p.contacts, "CONTACT_ACCESS_REQUIRED")?;
    }
    Ok(())
}

const CATALOG:&[(&str,&str)]=&[
    ("help","Optional prefix; list commands and approval operations."),
    ("dashboard","Database overview."),
    ("company.list","query, starred, limit, offset, fields."),
    ("company.get","id, fields."),
    ("company.intelligence","id, limit, fields."),
    ("company.compare","ids, up to four company IDs."),
    ("contact.list","company_id, kind email/phone/etc, status, limit, offset, fields."),
    ("record.list","filter, sort ID/Date/Exporter/Importer/Amount/Weight/Qty/Unit price, order asc/desc, limit, offset, fields."),
    ("record.get","id or record code, raw, fields."),
    ("record.count","filter."),
    ("filter.list","Saved filters; limit, offset."),
    ("analysis.totals","filter."),
    ("analysis.monthly","filter, limit, offset."),
    ("analysis.rank","filter, dimension importer/exporter/importer_country/exporter_country/hs/product, metric amount/weight/count, limit."),
    ("analysis.flow","filter, limit."),
    ("price.list","filter, group month/importer/exporter/importer_country/exporter_country, per_kg, limit."),
    ("price.outliers","filter, per_kg, limit."),
    ("price.panel","hs, incoterm, product_id."),
    ("price.country","product_id, limit, offset."),
    ("opportunity.list","product_id, limit, offset, fields."),
    ("product.list","limit, offset, fields."),
    ("merge.list","limit, offset."),
    ("merge.suggestions","limit."),
    ("crm.list","limit, offset, fields."),
    ("crm.get","company_id, limit, fields."),
    ("crm.followups","limit, offset."),
    ("crm.templates","limit, offset."),
    ("collection.list","limit, offset."),
    ("collection.status","Last collection."),
    ("detail.list","company_id or record_id, status, after, limit, fields."),
    ("report.summary","Aggregate diagnostic report."),
    ("report.usage","Feature usage counts."),
    ("logs.list","query, module, batch, job_id, failures_only, limit, offset, fields."),
    ("logs.app","Redacted application log; query, limit, offset."),
    ("cleanup.preview","action units/price_kg/incoterm/outliers/repeat."),
    ("enrich.status","Queue counts and last outcome."),
    ("enrich.browser","Test Obscura version."),
    ("enrich.next","Claim one queued job. scope lead/opportunity."),
    ("enrich.page","job_id, public HTTPS url; returns bounded untrusted text."),
    ("enrich.submit","job_id, result with name, country, match_by, evidence, and values, each with kind, value, source_url, source_type and optional person/designation."),
    ("enrich.fail","job_id, reason."),
    ("controls.inspect","Read current Trade Data window controls; limit, offset."),
    ("controls.request","Request approval to use an observed control; id, action, optional value."),
    ("approval.request","operation and arguments. Desktop confirmation required."),
    ("approval.status","id."),
];

fn help(args: Value) -> Result<Value> {
    let a = Args::new(&args)?;
    let prefix = a.text("prefix")?;
    Ok(json!({
        "commands":CATALOG.iter().filter(|(cmd,_)|cmd.starts_with(prefix)).map(|(cmd,details)|json!({"name":cmd,"arguments":details})).collect::<Vec<_>>(),
        "approval_operations":CHANGES.iter().copied().filter(|cmd|cmd.starts_with(prefix)).collect::<Vec<_>>(),
        "filter_fields":db::Filter::default(),
    }))
}

pub struct Args<'a>(&'a Map<String, Value>);
impl<'a> Args<'a> {
    pub fn new(value: &'a Value) -> Result<Self> {
        let map = value
            .as_object()
            .context("Arguments must be a JSON object")?;
        ensure!(map.len() <= 32, "Too many arguments");
        Ok(Self(map))
    }
    fn item(&self, key: &str) -> Option<&'a Value> {
        self.0.get(key)
    }
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.item(key)
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .with_context(|| format!("Invalid {key}"))
    }
    pub fn text(&self, key: &str) -> Result<&'a str> {
        self.text_or(key, "")
    }
    pub fn text_or(&self, key: &str, default: &'a str) -> Result<&'a str> {
        let Some(raw) = self.item(key) else {
            return Ok(default);
        };
        let val = raw
            .as_str()
            .with_context(|| format!("{key} must be text"))?;
        ensure!(val.len() <= 4096, "{key} is too long");
        Ok(val)
    }
    pub fn required(&self, key: &str) -> Result<&'a str> {
        let text = self.text(key)?;
        ensure!(!text.trim().is_empty(), "Missing {key}");
        Ok(text)
    }
    pub fn number_or(&self, key: &str, default: i64) -> Result<i64> {
        Ok(self.get(key)?.unwrap_or(default))
    }
    pub fn optional_id(&self, key: &str) -> Result<Option<i64>> {
        let id: Option<i64> = self.get(key)?;
        ensure!(
            id.is_none_or(|value| value > 0),
            "{key} must be a positive ID"
        );
        Ok(id)
    }
    pub fn id(&self, key: &str) -> Result<i64> {
        self.optional_id(key)?
            .with_context(|| format!("Missing {key}"))
    }
    pub fn flag(&self, key: &str) -> Result<bool> {
        Ok(self.get(key)?.unwrap_or(false))
    }
    fn ids(&self, key: &str, limit: usize) -> Result<Vec<i64>> {
        let values: Vec<i64> = self.get(key)?.context("Missing ID list")?;
        ensure!(
            !values.is_empty() && values.len() <= limit && values.iter().all(|id| *id > 0),
            "Invalid ID list"
        );
        Ok(values)
    }
    fn limit(&self, max: usize) -> Result<usize> {
        let n = self.get("limit")?.unwrap_or(10usize);
        ensure!((1..=max).contains(&n), "limit must be between 1 and {max}");
        Ok(n)
    }
    fn offset(&self) -> Result<usize> {
        let offset = self.get("offset")?.unwrap_or(0usize);
        ensure!(offset <= 100000, "offset too large");
        Ok(offset)
    }
}
