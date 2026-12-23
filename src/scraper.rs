//! Drives a visible Chromium: you log in, the app fills the search form, then walks through
//! every result page, storing each page in the database.
//!
//! Interruptions (captcha, logout, slow page, network drop) never lose data: the app pauses,
//! asks you to fix it in the browser window and carries on from the same page.

use crate::db::Db;
use crate::settings::{data_dir, db_path, Settings};
use anyhow::{anyhow, Result};
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::fetcher::{BrowserFetcher, BrowserFetcherOptions};
use chromiumoxide::Page;
use futures::StreamExt;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

const STATE_JS: &str = include_str!("../assets/state.js");
const EXTRACT_JS: &str = include_str!("../assets/extract.js");
const FILL_JS: &str = include_str!("../assets/fill.js");

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchParams {
    /// "Import" or "Export"
    pub trade_type: String,
    pub product: String,
    pub hs_code: String,
    pub importer: String,
    pub exporter: String,
    pub importer_country: String,
    pub exporter_country: String,
    pub date_from: String,
    pub date_to: String,
}

pub enum Cmd {
    Continue,
    Stop,
}

pub enum Event {
    Log(String),
    Progress { search_id: i64, page: u32, total: u32, rows: i64 },
    /// The scraper is paused until the user answers with `Cmd::Continue` or `Cmd::Stop`.
    NeedUser(String),
    Finished { search_id: i64, ok: bool, msg: String },
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct PageState {
    login: Option<bool>,
    rows: usize,
    total: u32,
    page: u32,
    captcha: bool,
    empty: bool,
    busy: bool,
    fp: String,
}

#[derive(Deserialize, Default)]
struct Extracted {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

struct Ctx {
    tx: Sender<Event>,
    rx: Receiver<Cmd>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Ctx {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        (self.repaint)();
    }

    fn log(&self, m: impl Into<String>) {
        let m: String = m.into();
        crate::logging::info(&m);
        self.send(Event::Log(m));
    }

    /// Pause and wait for the user. Returns false if they chose to stop.
    async fn ask(&self, msg: &str) -> bool {
        self.send(Event::NeedUser(msg.to_string()));
        loop {
            match self.rx.try_recv() {
                Ok(Cmd::Continue) => return true,
                Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => return false,
                Err(TryRecvError::Empty) => tokio::time::sleep(Duration::from_millis(300)).await,
            }
        }
    }

    fn stop_requested(&self) -> bool {
        matches!(self.rx.try_recv(), Ok(Cmd::Stop) | Err(TryRecvError::Disconnected))
    }
}

/// Starts a collection run on its own thread.
/// `resume` = (existing search id, last stored page) to continue an interrupted run.
pub fn start(
    params: SearchParams,
    resume: Option<(i64, u32)>,
    settings: Settings,
    tx: Sender<Event>,
    rx: Receiver<Cmd>,
    repaint: Arc<dyn Fn() + Send + Sync>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let ctx = Ctx { tx, rx, repaint };
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => {
                ctx.send(Event::Finished { search_id: 0, ok: false, msg: e.to_string() });
                return;
            }
        };
        let mut search_id = resume.map(|r| r.0).unwrap_or(0);
        let result = rt.block_on(run(&ctx, &params, resume, &settings, &mut search_id));
        if result.is_err() && search_id > 0 {
            if let Ok(c)=rusqlite::Connection::open(db_path()) {
                let _=c.execute("UPDATE searches SET status='interrupted' WHERE id=?1 AND status='running'",[search_id]);
            }
        }
        match result {
            Ok(msg) => ctx.send(Event::Finished { search_id, ok: true, msg }),
            Err(e) => ctx.send(Event::Finished { search_id, ok: false, msg: format!("{e:#}") }),
        }
    })
}

async fn state(page: &Page) -> Option<PageState> {
    let v = page.evaluate(STATE_JS).await.ok()?;
    let s: String = v.into_value().ok()?;
    serde_json::from_str(&s).ok()
}

pub(crate) async fn resolve_browser(log: &dyn Fn(String), settings: &Settings) -> Result<PathBuf> {
    if !settings.chromium_path.trim().is_empty() {
        let p = PathBuf::from(settings.chromium_path.trim());
        if p.exists() {
            return Ok(p);
        }
        log(format!("Chromium path '{}' not found, using the downloaded one.", p.display()));
    }
    log("Preparing Chromium (the first run downloads about 150 MB, please wait)...".to_string());
    let dir = data_dir().join("chromium");
    std::fs::create_dir_all(&dir)?;
    let opts = BrowserFetcherOptions::builder()
        .with_path(&dir)
        .build()
        .map_err(|e| anyhow!("{e}"))?;
    let info = BrowserFetcher::new(opts).fetch().await.map_err(|e| anyhow!("Chromium download failed: {e}"))?;
    log(format!("Chromium ready: {}", info.executable_path.display()));
    Ok(info.executable_path)
}

fn fill_script(params: &SearchParams) -> Result<String> {
    // a copy in the data folder overrides the built-in script
    let src = std::fs::read_to_string(data_dir().join("fill.js")).unwrap_or_else(|_| FILL_JS.to_string());
    Ok(format!("({})({})", src.trim().trim_end_matches(';'), serde_json::to_string(params)?))
}

async fn run(
    ctx: &Ctx,
    params: &SearchParams,
    resume: Option<(i64, u32)>,
    settings: &Settings,
    search_id_out: &mut i64,
) -> Result<String> {
    validate(params)?;
    let db = Db::open(&db_path())?;
    let (search_id, mut next_page) = match resume {
        Some((id, _)) => {
            let last: u32 = db.conn.query_row("SELECT coalesce(max(page_no),0) FROM records WHERE search_id=?1", [id], |r| r.get(0))?;
            (id, last + 1)
        },
        None => (db.create_search(&params.trade_type, &serde_json::to_string(params)?)?, 1),
    };
    *search_id_out = search_id;
    db.update_search(search_id, "running", (next_page as i64) - 1, 0)?;

    let exe = resolve_browser(&|m| ctx.log(m), settings).await?;
    let mut builder = BrowserConfig::builder()
        .chrome_executable(exe)
        .user_data_dir(data_dir().join("browser-profile"))
        .window_size(1400, 900);
    if !settings.headless {
        builder = builder.with_head();
    }
    if std::env::var_os("TDA_NO_SANDBOX").is_some() {
        builder = builder.no_sandbox();
    }
    let cfg = builder.build().map_err(|e| anyhow!("{e}"))?;
    let (mut browser, mut handler) = Browser::launch(cfg).await?;
    let handle = tokio::spawn(async move {
        // newer Chrome versions send events this library cannot parse; those errors are harmless,
        // so keep draining the handler instead of stopping at the first one
        while handler.next().await.is_some() {}
    });

    let outcome = collect(ctx, &db, &browser, params, settings, search_id, &mut next_page).await;

    let _ = browser.close().await;
    handle.abort();

    match &outcome {
        Ok(_) => {}
        Err(e) => {
            let status = if e.to_string() == "stopped" { "stopped" } else { "interrupted" };
            let _ = db.conn.execute("UPDATE searches SET status=?1 WHERE id=?2", rusqlite::params![status,search_id]);
        }
    }
    outcome
}

async fn collect(
    ctx: &Ctx,
    db: &Db,
    browser: &Browser,
    params: &SearchParams,
    settings: &Settings,
    search_id: i64,
    next_page: &mut u32,
) -> Result<String> {
    let page = browser.new_page("about:blank").await?;
    let search_url = settings.base_url.clone();

    // 1. open the site and make sure the user is logged in
    for attempt in 1..=3 {
        if ctx.stop_requested() {return Err(anyhow!("stopped"));}
        match page.goto(search_url.as_str()).await {
            Ok(_) => break,
            Err(e) if attempt==3 => return Err(anyhow!("Website unavailable after 3 attempts: {e}")),
            Err(_) => {
                ctx.log("Connection failed. Retrying the search page.");
                tokio::time::sleep(Duration::from_secs(2*attempt)).await;
            }
        }
    }
    loop {
        if ctx.stop_requested() {return Err(anyhow!("stopped"));}
        let mut st = None;
        for _ in 0..30 {
            st = state(&page).await;
            if st.as_ref().map(|s| s.login.is_some()).unwrap_or(false) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if st.as_ref().and_then(|s| s.login) == Some(true) {
            ctx.log("Logged in.");
            break;
        }
        if !ctx
            .ask("Please log in to the website in the Chromium window (and solve any captcha), then click Continue.")
            .await
        {
            return Err(anyhow!("stopped"));
        }
        if state(&page).await.is_none_or(|s|s.login!=Some(true)) {
            ctx.log("Restoring the search page after login.");
            page.goto(search_url.as_str()).await?;
        }
    }

    // 2. fill the form and search
    let script = fill_script(params)?;
    let res: String = page.evaluate(script.as_str()).await?.into_value()?;
    let v: serde_json::Value = serde_json::from_str(&res)?;
    if let Some(lines) = v["log"].as_array() {
        for l in lines {
            ctx.log(format!("form: {}", l.as_str().unwrap_or("")));
        }
    }
    if v["ok"] != serde_json::Value::Bool(true) {
        return Err(anyhow!("could not fill or submit the search form, see the log"));
    }

    // 3. wait for the results table
    let mut st = wait_for_table(ctx, &page).await?;
    if st.empty {
        if *next_page != 1 { return Err(anyhow!("No results on resume. Saved pages retained.")); }
        db.update_search(search_id,"done",0,0)?;
        return Ok("No matching records.".into());
    }
    let total_pages = st.total.max(1);
    let last_page = if settings.max_pages > 0 { total_pages.min(settings.max_pages) } else { total_pages };
    ctx.log(format!("Results found: {} page(s){}.", total_pages,
        if last_page < total_pages { format!(", collecting the first {last_page}") } else { String::new() }));

    // resuming: jump to the page after the last stored one
    if *next_page > 1 {
        ctx.log(format!("Resuming at page {}.", *next_page));
        if *next_page > last_page { return Err(anyhow!("No new pages within the current limit. Check the page limit and search dates.")); }
        st = wait_target(ctx, &page, *next_page, &st.fp, true).await?;
    }

    // 4. page loop
    loop {
        let ex: Extracted = {
            let s: String = page.evaluate(EXTRACT_JS).await?.into_value()?;
            serde_json::from_str(&s)?
        };
        if ex.rows.is_empty() {
            return Err(anyhow!("page {} had no rows", *next_page));
        }
        if let Some(i) = ex.headers.iter().position(|h| h == "Import & Export") {
            let mismatches = ex.rows.iter().filter_map(|r| r.get(i)).filter(|d|
                matches!(d.trim(), "Import" | "Export") && d.trim() != params.trade_type).count();
            if mismatches > 0 { ctx.log(format!("Review page {}: {mismatches} source directions differ from the search tab.", *next_page)); }
        }
        db.insert_page(search_id, *next_page as i64, &ex.headers, &ex.rows, &params.trade_type, settings)?;
        db.update_search(search_id, "running", *next_page as i64, total_pages as i64)?;
        let total_rows: i64 =
            db.conn.query_row("SELECT COUNT(*) FROM records WHERE search_id=?1", [search_id], |r| r.get(0))?;
        ctx.send(Event::Progress { search_id, page: *next_page, total: total_pages, rows: total_rows });

        if *next_page >= last_page {
            let capped = last_page < total_pages;
            db.update_search(search_id, if capped { "limited" } else { "done" }, last_page as i64, total_pages as i64)?;
            return Ok(format!("{total_rows} rows stored from {last_page} of {total_pages} pages. {}", if capped { "Raise the page limit to resume." } else { "Done." }));
        }
        if ctx.stop_requested() {
            db.update_search(search_id, "stopped", *next_page as i64, last_page as i64)?;
            return Err(anyhow!("stopped"));
        }

        // polite pause, then next page
        let (lo, hi) = (settings.min_delay_s.max(0.0), settings.max_delay_s.max(settings.min_delay_s));
        let pause = if hi > lo { rand::thread_rng().gen_range(lo..hi) } else { lo };
        ctx.log(format!("Page {} saved. Waiting {pause:.1}s.",*next_page));
        tokio::time::sleep(Duration::from_secs_f64(pause)).await;

        let target = *next_page + 1;
        let prev_fp = st.fp.clone();
        st = wait_target(ctx, &page, target, &prev_fp, false).await?;
        *next_page = target;
    }
}

fn validate(p: &SearchParams) -> Result<()> {
    if !matches!(p.trade_type.as_str(), "Import" | "Export") { return Err(anyhow!("Select Import or Export")); }
    if !p.hs_code.trim().is_empty() && !p.hs_code.split(',').all(|x| {
        let code = x.trim();
        (2..=12).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit())
    }) { return Err(anyhow!("Use comma-separated HS codes of 2 to 12 digits")); }
    for d in [&p.date_from,&p.date_to] {
        if !d.is_empty() { chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").map_err(|_| anyhow!("Use valid YYYY-MM-DD dates"))?; }
    }
    if !p.date_to.is_empty() && p.date_from > p.date_to { return Err(anyhow!("Start date must be before the end date")); }
    Ok(())
}

// A visible challenge requires a human. Observe only its disappearance.
async fn wait_human(ctx: &Ctx, page: &Page) -> Result<()> {
    let start=std::time::Instant::now();
    ctx.log("CAPTCHA detected. Waiting for manual verification.");
    ctx.send(Event::NeedUser("Solve the CAPTCHA in Chromium. Collection resumes automatically.".into()));
    let mut missing=0;
    loop {
        if ctx.stop_requested() { return Err(anyhow!("stopped")); }
        tokio::time::sleep(Duration::from_millis(650)).await;
        match state(page).await {
            Some(s) if s.captcha => missing=0,
            Some(s) if s.login==Some(true) => {
                ctx.log(format!("Verification complete after {}s. Checking saved position.",start.elapsed().as_secs()));
                return Ok(());
            }
            _ => {
                missing+=1;
                if missing>=20 {
                    if !ctx.ask("Connection or login lost. Restore the session and press Continue.").await {
                        return Err(anyhow!("stopped"));
                    }
                    missing=0;
                }
            }
        }
    }
}

async fn wait_for_table(ctx: &Ctx, page: &Page) -> Result<PageState> {
    let mut empty_ticks = 0;
    let mut retry=false;
    loop {
        for _ in 0..60 {
            if ctx.stop_requested() { return Err(anyhow!("stopped")); }
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Some(s) = state(page).await {
                if s.captcha { wait_human(ctx,page).await?; empty_ticks=0; continue; }
                if s.login == Some(false) {
                    if !ctx.ask("Log in again and press Continue.").await { return Err(anyhow!("stopped")); }
                    empty_ticks=0;
                    continue;
                }
                if !s.busy && s.rows > 0 && s.page == 1 { return Ok(s); }
                empty_ticks = if s.empty { empty_ticks+1 } else { 0 };
                if empty_ticks >= 2 { return Ok(s); }
                if retry && !s.busy && !s.empty {
                    ctx.log("Retrying search after confirmation.");
                    page.evaluate("document.querySelector('button.search-btn')?.click()").await?;
                    retry=false;
                }
            }
        }
        if !ctx.ask("No confirmed response after 30 seconds. Check Chromium and press Continue to retry the search.").await { return Err(anyhow!("stopped")); }
        retry=true;
    }
}

async fn navigate(page: &Page, target: u32, direct: bool) -> Result<()> {
    let js = format!(r#"(() => {{
        const target = {target};
        const current = Number(document.querySelector('.layui-laypage-curr em:last-child')?.textContent || '1');
        const next = document.querySelector('.layui-laypage-next:not(.layui-disabled)');
        const i = document.querySelector('.layui-laypage-skip-input');
        const b = document.querySelector('.layui-laypage-skip-button');
        if (!{direct} && next && current + 1 === target) {{ next.click(); return true; }}
        if (i && b) {{ i.value = String(target); i.dispatchEvent(new Event('input', {{bubbles:true}})); b.click(); return true; }}
        if (next && current + 1 === target) {{ next.click(); return true; }}
        return false;
    }})()"#);
    page.evaluate(js.as_str()).await?;
    Ok(())
}

async fn wait_target(ctx: &Ctx, page: &Page, target: u32, previous: &str, direct: bool) -> Result<PageState> {
    let mut attempts = 0;

    loop {
        if ctx.stop_requested() { return Err(anyhow!("stopped")); }
        {
            if attempts >= 3 {
                if !ctx.ask(&format!("Page {target} did not load. Check Chromium and press Continue to retry.")).await {
                    return Err(anyhow!("stopped"));
                }
                attempts = 0;
            }
            if let Some(s) = state(page).await {
                if s.page == target && s.rows > 0 && s.fp != previous && !s.busy && !s.captcha && s.login != Some(false) { return Ok(s); }
                if !s.captcha && !s.busy && s.login != Some(false) {
                    ctx.log(format!("Requesting page {target}, attempt {}",attempts+1));
                    if let Err(e) = navigate(page,target,direct || attempts > 0).await { ctx.log(format!("Navigation failed: {e}")); }
                }
            }
            attempts += 1;
        }

        for _ in 0..24 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if ctx.stop_requested() { return Err(anyhow!("stopped")); }
            if let Some(s) = state(page).await {
                if s.captcha {
                    wait_human(ctx,page).await?;
                    // Allow a delayed response to settle before any new navigation.
                    for _ in 0..8 {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        if ctx.stop_requested(){return Err(anyhow!("stopped"))}
                        if let Some(check)=state(page).await {
                            if check.captcha || check.login==Some(false){break}
                            if !check.busy && check.page==target && check.rows>0 && check.fp!=previous {return Ok(check)}
                        }
                    }
                    ctx.log(format!("Rechecking target {target} before retry."));
                    attempts = 1;
                    break;
                }
                if s.login == Some(false) {
                    if !ctx.ask("Log in again and press Continue.").await { return Err(anyhow!("stopped")); }
                    attempts = 1;
                    break;
                }
                if !s.busy && s.page == target && s.rows > 0 && s.fp != previous { return Ok(s); }
            }
        }
    }
}

pub fn manual(settings: Settings) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let exe = runtime.block_on(resolve_browser(&|s| crate::logging::info(&s), &settings))?;
    let profile = data_dir().join("browser-profile");
    let status = std::process::Command::new(exe)
        .arg(format!("--user-data-dir={}",profile.display())).arg("--new-window")
        .arg("--").arg(settings.base_url).status()?;
    if !status.success() { return Err(anyhow!("Chromium exited with {status}")); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_product_in_code() {
        let mut p = SearchParams { trade_type:"Export".into(), hs_code:"egg powder".into(), ..Default::default() };
        assert!(validate(&p).is_err());
        p.hs_code = "0407, 0408".into();
        assert!(validate(&p).is_ok());
    }
}
