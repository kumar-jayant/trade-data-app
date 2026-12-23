//! Local companion CLI. No SQL, paths, credentials or shell commands from jobs.
use crate::{db::Db, settings};
use anyhow::{ensure, Result};
use rusqlite::params;
use serde_json::{json, Value};

#[derive(Debug)]
pub struct Message(pub &'static str);
impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Message {}
fn valid(ok: bool, msg: &'static str) -> Result<()> {
    ensure!(ok, Message(msg));
    Ok(())
}

pub(crate) fn doctor(path: &std::path::Path) -> Result<String> {
    valid(
        path.is_absolute() && path.is_file(),
        "Choose the Obscura executable in Settings",
    )?;
    let output = crate::process::run(
        std::process::Command::new(path).arg("--version"),
        Vec::new(),
        std::time::Duration::from_secs(10),
        || Ok(true),
    )
    .map_err(|_| Message("Could not start Obscura"))?;
    let version = String::from_utf8(output.stdout)?.trim().to_string();
    valid(
        output.status.success()
            && version.to_lowercase().starts_with("obscura ")
            && !version.to_lowercase().contains("stealth"),
        "Use the standard Obscura build",
    )?;
    Ok(version)
}
pub(crate) fn fail(db: &Db, job: &str, reason: &str) -> Result<Value> {
    valid(
        matches!(
            reason,
            "CAPTCHA"
                | "LOGIN"
                | "BLOCKED"
                | "TIMEOUT"
                | "NETWORK"
                | "TERMS"
                | "ERROR"
                | "AI_LIMIT"
                | "AI_AUTH"
                | "INVALID_RESULT"
                | "AI_PROCESS"
                | "TLS_UNKNOWN_ISSUER"
        ),
        "Unknown failure code",
    )?;
    let n=db.conn.execute("UPDATE enrichment SET state='Failed',reason=?,active=0,lease='',last_run=date('now'),completed_at=unixepoch() WHERE state='Running' AND lease=? AND lease<>''",params![reason,job])?;
    valid(n == 1, "Inactive job")?;
    Ok(json!({"state":"Failed","reason":reason}))
}
pub(crate) fn public_page(url: &str) -> bool {
    crate::contacts::public_link(url)
        && reqwest::Url::parse(url).is_ok_and(|u| {
            u.scheme() == "https"
                && u.port().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
        })
        && url.len() <= 2048
}

pub(crate) fn fetch_page(
    db: &Db,
    job: &str,
    url: &str,
    obscura: &std::path::Path,
    workspace: Option<&std::path::Path>,
    mut active: impl FnMut() -> Result<bool>,
) -> Result<Value> {
    valid(public_page(url), "Use a public HTTPS page without tokens")?;
    valid(
        obscura.is_absolute() && obscura.is_file(),
        "Choose the Obscura executable in Settings",
    )?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(settings::data_dir().join("enrich.lock"))?;
    lock.try_lock()
        .map_err(|_| Message("One request at a time"))?;
    let pause:i64=db.conn.query_row("SELECT pause_ms FROM enrichment WHERE lease=? AND lease<>'' AND state='Running' AND pages<page_limit",[job],|r|r.get(0))
        .map_err(|_|Message("Inactive job or page limit reached"))?;
    let until = std::time::Instant::now()
        + std::time::Duration::from_millis(pause.clamp(1000, 60000) as u64);
    while std::time::Instant::now() < until {
        anyhow::ensure!(active()?, "CANCELLED");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    valid(db.conn.execute("UPDATE enrichment SET pages=pages+1,touched=unixepoch() WHERE lease=? AND state='Running' AND pages<page_limit",[job])?==1,"Job paused or stopped")?;
    let mut command = std::process::Command::new(obscura);
    if let Some(dir) = workspace {
        command
            .current_dir(dir)
            .arg("--storage-dir")
            .arg(dir.join("obscura-storage"));
    }
    command.env_remove("OBSCURA_ALLOW_PRIVATE_NETWORK").args([
        "fetch",
        url,
        "--dump",
        "text",
        "--timeout",
        "15",
        "--obey-robots",
    ]);
    let response = crate::process::run(
        &mut command,
        Vec::new(),
        std::time::Duration::from_secs(20),
        &mut active,
    )?;
    let text = String::from_utf8_lossy(&response.stdout);
    let lower = format!("{} {}", text, String::from_utf8_lossy(&response.stderr)).to_lowercase();
    for (code, terms) in [
        ("CAPTCHA", ["captcha", "verify you are human"]),
        ("LOGIN", ["login required", "sign in to continue"]),
        ("BLOCKED", ["access denied", "too many requests"]),
    ] {
        if terms.iter().any(|x| lower.contains(*x)) {
            return fail(db, job, code);
        }
    }
    if !response.status.success() {
        return fail(
            db,
            job,
            if lower.contains("unknownissuer") {
                "TLS_UNKNOWN_ISSUER"
            } else if lower.contains("robots.txt") {
                "TERMS"
            } else {
                "NETWORK"
            },
        );
    }
    Ok(json!({"source_url":url,"untrusted_text":text.chars().take(10000).collect::<String>()}))
}
