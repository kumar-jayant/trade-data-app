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
    let db = Db::open(&db_path())?;
    let (search_id, mut next_page) = match resume {
        Some((id, last)) => (id, last + 1),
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
            let _ = db.update_search(search_id, status, (next_page as i64) - 1, 0);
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
    page.goto(search_url.as_str()).await?;
    loop {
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
        page.goto(search_url.as_str()).await?;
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
    let total_pages = st.total.max(1);
    let last_page = if settings.max_pages > 0 { total_pages.min(settings.max_pages) } else { total_pages };
    ctx.log(format!("Results found: {} page(s){}.", total_pages,
        if last_page < total_pages { format!(", collecting the first {last_page}") } else { String::new() }));

    // resuming: jump to the page after the last stored one
    if *next_page > 1 {
        ctx.log(format!("Resuming at page {}.", *next_page));
        st = goto_page(ctx, &page, *next_page).await?;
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
        db.insert_page(search_id, *next_page as i64, &ex.headers, &ex.rows, &params.trade_type, settings)?;
        db.update_search(search_id, "running", *next_page as i64, last_page as i64)?;
        let total_rows: i64 =
            db.conn.query_row("SELECT COUNT(*) FROM records WHERE search_id=?1", [search_id], |r| r.get(0))?;
        ctx.send(Event::Progress { search_id, page: *next_page, total: last_page, rows: total_rows });

        if *next_page >= last_page {
            db.update_search(search_id, "done", last_page as i64, last_page as i64)?;
            return Ok(format!("Done: {} rows stored from {} page(s).", total_rows, last_page));
        }
        if ctx.stop_requested() {
            db.update_search(search_id, "stopped", *next_page as i64, last_page as i64)?;
            return Err(anyhow!("stopped"));
        }

        // polite pause, then next page
        let (lo, hi) = (settings.min_delay_s.max(0.0), settings.max_delay_s.max(settings.min_delay_s));
        let pause = if hi > lo { rand::thread_rng().gen_range(lo..hi) } else { lo };
        tokio::time::sleep(Duration::from_secs_f64(pause)).await;

        let target = *next_page + 1;
        let prev_fp = st.fp.clone();
        let clicked: String = page
            .evaluate("(function(){var n=document.querySelector('.layui-laypage-next');if(!n||n.classList.contains('layui-disabled'))return 'none';n.click();return 'clicked';})()")
            .await?
            .into_value()?;
        if clicked == "none" {
            db.update_search(search_id, "done", *next_page as i64, last_page as i64)?;
            return Ok(format!("Done: no further pages after page {}.", *next_page));
        }
        st = wait_for_page(ctx, &page, target, &prev_fp).await?;
        *next_page = target;
    }
}

/// Wait until the results table has rows; handle captcha, logout and slow loading.
async fn wait_for_table(ctx: &Ctx, page: &Page) -> Result<PageState> {
    let mut waited = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Some(st) = state(page).await {
            if st.captcha {
                if !ctx.ask("A captcha is showing. Solve it in the browser window, then click Continue.").await {
                    return Err(anyhow!("stopped"));
                }
                continue;
            }
            if st.login == Some(false) {
                if !ctx.ask("The website shows you as logged out. Log in again in the browser window, then click Continue.").await {
                    return Err(anyhow!("stopped"));
                }
                continue;
            }
            if st.rows > 0 {
                return Ok(st);
            }
        }
        waited += 1;
        if waited >= 120 {
            if !ctx
                .ask("No results table appeared after 2 minutes (no data, a captcha, or a slow site). Check the browser window, then click Continue to keep waiting.")
                .await
            {
                return Err(anyhow!("stopped"));
            }
            waited = 0;
        }
    }
}

/// After clicking Next: wait until the pager shows `target` and the rows changed.
async fn wait_for_page(ctx: &Ctx, page: &Page, target: u32, prev_fp: &str) -> Result<PageState> {
    let mut waited = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(600)).await;
        if let Some(st) = state(page).await {
            if st.captcha {
                if !ctx.ask("A captcha is showing. Solve it in the browser window, then click Continue.").await {
                    return Err(anyhow!("stopped"));
                }
                continue;
            }
            if st.login == Some(false) {
                if !ctx.ask("The website shows you as logged out. Log in again in the browser window, then click Continue.").await {
                    return Err(anyhow!("stopped"));
                }
                // after logging in the table may be gone; the page jump below restores it
                return goto_page(ctx, page, target).await;
            }
            if st.page == target && st.rows > 0 && st.fp != prev_fp {
                return Ok(st);
            }
        }
        waited += 1;
        if waited >= 100 {
            if !ctx
                .ask(&format!("Page {target} did not load within a minute. Check the browser window (internet, captcha), then click Continue to retry."))
                .await
            {
                return Err(anyhow!("stopped"));
            }
            return goto_page(ctx, page, target).await;
        }
    }
}

async fn goto_page(ctx: &Ctx, page: &Page, target: u32) -> Result<PageState> {
    let js = format!(
        "(function(){{var i=document.querySelector('.layui-laypage-skip-input');var b=document.querySelector('.layui-laypage-skip-button');\
         if(!i||!b)return 'none';i.value='{target}';i.dispatchEvent(new Event('input',{{bubbles:true}}));b.click();return 'ok';}})()"
    );
    let r: String = page.evaluate(js.as_str()).await?.into_value()?;
    if r == "none" {
        return wait_for_table(ctx, page).await;
    }
    let mut waited = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(600)).await;
        if let Some(st) = state(page).await {
            if st.page == target && st.rows > 0 {
                return Ok(st);
            }
        }
        waited += 1;
        if waited >= 100 {
            if !ctx.ask(&format!("Could not open page {target}. Check the browser window, then click Continue to retry.")).await {
                return Err(anyhow!("stopped"));
            }
            waited = 0;
        }
    }
}
