//! Drafts an email in Gmail through the visible Chromium window. You sign in yourself.
//! Nothing is sent until the user presses "Approve and send" in the app.
use crate::scraper::resolve_browser;
use crate::settings::{data_dir, Settings};
use anyhow::{anyhow, Result};
use chromiumoxide::browser::{Browser, BrowserConfig};
use futures::StreamExt;
use serde::Deserialize;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const GMAIL_JS: &str = include_str!("../assets/gmail.js");

pub enum GCmd { Send, SaveDraft, Cancel }
pub enum GEvent {
    Log(String),
    NeedSignIn,
    Ready { to: String, subject: String, body: String },
    Sent,
    Drafted,
    Cancelled,
    Failed(String),
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct GState { signed_in: bool, compose: bool, to: String, subject: String }

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct GResult { ok: bool, why: String }

pub fn pct(s: &str) -> String { crate::db::pct_encode(s) }

/// Gmail's own compose address; it fills To, Subject and body for us.
pub fn compose_url(to: &str, subject: &str, body: &str) -> String {
    format!("https://mail.google.com/mail/?view=cm&fs=1&to={}&su={}&body={}", pct(to.trim()), pct(subject), pct(body))
}

fn script(op: &str) -> String {
    let src = std::fs::read_to_string(data_dir().join("gmail.js")).unwrap_or_else(|_| GMAIL_JS.to_string());
    format!("({})({})", src.trim().trim_end_matches(';'), serde_json::to_string(op).unwrap())
}

async fn eval<T: for<'a> Deserialize<'a> + Default>(page: &chromiumoxide::Page, op: &str) -> T {
    let Ok(v) = page.evaluate(script(op)).await else { return T::default() };
    let s: String = v.into_value().unwrap_or_default();
    serde_json::from_str(&s).unwrap_or_default()
}

pub fn start(to: String, subject: String, body: String, settings: Settings, tx: Sender<GEvent>, rx: Receiver<GCmd>, repaint: Arc<dyn Fn() + Send + Sync>) {
    std::thread::spawn(move || {
        let send = |e: GEvent| { let _ = tx.send(e); repaint(); };
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => { send(GEvent::Failed(e.to_string())); return; }
        };
        let r = rt.block_on(run(&to, &subject, &body, &settings, &send, &rx));
        match r {
            Ok(ev) => send(ev),
            Err(e) => { crate::logging::error(&format!("gmail: {e:#}")); send(GEvent::Failed(format!("{e:#}"))) }
        }
    });
}

async fn run(to: &str, subject: &str, body: &str, settings: &Settings, send: &dyn Fn(GEvent), rx: &Receiver<GCmd>) -> Result<GEvent> {
    let log = |m: String| { crate::logging::info(&format!("gmail: {m}")); send(GEvent::Log(m)); };
    let exe = resolve_browser(&log, settings).await?;
    let mut b = BrowserConfig::builder().chrome_executable(exe).user_data_dir(data_dir().join("browser-profile-gmail")).window_size(1200, 850).with_head();
    if std::env::var_os("TDA_NO_SANDBOX").is_some() { b = b.no_sandbox(); }
    let (mut browser, mut handler) = Browser::launch(b.build().map_err(|e| anyhow!("{e}"))?).await?;
    let h = tokio::spawn(async move { while handler.next().await.is_some() {} });
    let out = flow(&browser, to, subject, body, send, rx, &log).await;
    let _ = browser.close().await;
    h.abort();
    out
}

async fn flow(browser: &Browser, to: &str, subject: &str, body: &str, send: &dyn Fn(GEvent), rx: &Receiver<GCmd>, log: &dyn Fn(String)) -> Result<GEvent> {
    let page = browser.new_page(compose_url(to, subject, body)).await?;
    // wait for sign-in (you do it in the window) and for the compose box
    let t0 = Instant::now();
    let mut warned = false;
    loop {
        if matches!(rx.try_recv(), Ok(GCmd::Cancel) | Err(TryRecvError::Disconnected)) { return Ok(GEvent::Cancelled); }
        let st: GState = eval(&page, "state").await;
        if st.compose { break; }
        if !st.signed_in && !warned { warned = true; send(GEvent::NeedSignIn); }
        if t0.elapsed() > Duration::from_secs(600) { return Err(anyhow!("Gmail compose window did not appear within 10 minutes")); }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    log("compose window ready, waiting for your approval".into());
    send(GEvent::Ready { to: to.into(), subject: subject.into(), body: body.into() });
    let t1 = Instant::now();
    loop {
        match rx.try_recv() {
            Ok(GCmd::Send) => {
                let r: GResult = eval(&page, "send").await;
                if !r.ok { return Err(anyhow!("{}", if r.why.is_empty() { "Send failed" } else { &r.why })); }
                tokio::time::sleep(Duration::from_secs(3)).await;
                log("send pressed after your approval".into());
                return Ok(GEvent::Sent);
            }
            Ok(GCmd::SaveDraft) => {
                let _: GResult = eval(&page, "save").await;
                tokio::time::sleep(Duration::from_secs(4)).await; // Gmail autosaves drafts
                return Ok(GEvent::Drafted);
            }
            Ok(GCmd::Cancel) | Err(TryRecvError::Disconnected) => return Ok(GEvent::Cancelled),
            Err(TryRecvError::Empty) => {}
        }
        if t1.elapsed() > Duration::from_secs(1800) { return Ok(GEvent::Cancelled); }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compose_url_is_encoded() {
        let u = compose_url("a@b.com", "Hi & bye", "Line1\nLine2");
        assert_eq!(u, "https://mail.google.com/mail/?view=cm&fs=1&to=a%40b.com&su=Hi%20%26%20bye&body=Line1%0ALine2");
    }
}
