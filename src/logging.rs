//! Plain-text log file in the data folder (app.log, rotated at about 2 MB).
use std::io::Write;
use serde::{Deserialize,Serialize};
use std::sync::{LazyLock,Mutex};

const MAX: u64 = 2 * 1024 * 1024;

pub fn log_path() -> std::path::PathBuf { crate::settings::data_dir().join("app.log") }

pub fn write(level: &str, msg: &str) {
    let p = log_path();
    if std::fs::metadata(&p).map(|m| m.len() > MAX).unwrap_or(false) {
        let _ = std::fs::rename(&p, p.with_file_name("app.log.1"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {:5} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), level, msg.replace('\n', " | "));
    }
}
pub fn info(msg: &str) { write("INFO", msg) }
pub fn error(msg: &str) { write("ERROR", msg) }

static EVENTS: Mutex<()> = Mutex::new(());
static SESSION: LazyLock<String> = LazyLock::new(|| format!("{:016x}",rand::random::<u64>()));

#[derive(Clone,Serialize,Deserialize)]
pub struct Event {
    pub id:String,
    pub time:String,
    pub version:String,
    pub session:String,
    pub module:String,
    pub action:String,
    pub success:bool,
    pub count:Option<usize>,
    pub duration_ms:Option<u64>,
    pub code:Option<String>,
    #[serde(default)]
    pub batch:Option<String>,
    #[serde(default)]
    pub job:Option<i64>,
}

pub fn event(module:&'static str,action:&'static str,success:bool,count:Option<usize>,code:Option<&'static str>){
    timed_event(module,action,success,count,None,code);
}

pub fn timed_event(module:&'static str,action:&'static str,success:bool,count:Option<usize>,
    duration:Option<std::time::Duration>,code:Option<&'static str>){
    activity_event(module,action,success,count,duration,code,None,None);
}

pub fn enrichment_event(action:&'static str,success:bool,count:Option<usize>,duration:Option<std::time::Duration>,
    code:Option<&'static str>,batch:&str,job:Option<i64>){
    activity_event("enrichment",action,success,count,duration,code,Some(batch),job);
}

fn activity_event(module:&'static str,action:&'static str,success:bool,count:Option<usize>,
    duration:Option<std::time::Duration>,code:Option<&'static str>,batch:Option<&str>,job:Option<i64>){
    let event=Event {
        id:format!("{:016x}",rand::random::<u64>()),
        time:chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,false),
        version:env!("CARGO_PKG_VERSION").into(),session:SESSION.clone(),module:module.into(),action:action.into(),
        success,count,duration_ms:duration.map(|d|d.as_millis() as u64),code:code.map(str::to_owned),
        batch:batch.map(str::to_owned),job,
    };
    let Ok(_guard)=EVENTS.lock() else{return};
    let path=crate::settings::data_dir().join("activity.jsonl");
    if std::fs::metadata(&path).is_ok_and(|m|m.len()>=MAX) {
        let previous=path.with_file_name("activity.jsonl.1");
        let _=std::fs::remove_file(&previous);
        let _=std::fs::rename(&path,previous);
    }
    if let Ok(mut file)=std::fs::OpenOptions::new().create(true).append(true).open(path) {
        if let Ok(mut line)=serde_json::to_vec(&event) {
            line.push(b'\n');
            let _=file.write_all(&line);
        }
    }
}

pub fn activity()->Vec<Event>{
    activity_at(&crate::settings::data_dir())
}

pub(crate) fn activity_at(dir:&std::path::Path)->Vec<Event>{
    let Ok(_guard)=EVENTS.lock() else{return Vec::new()};
    ["activity.jsonl","activity.jsonl.1"].into_iter().filter_map(|name|std::fs::read_to_string(dir.join(name)).ok())
        .flat_map(|text|text.lines().rev().filter_map(|line|serde_json::from_str(line).ok()).collect::<Vec<_>>()).collect()
}

pub fn clear_old_activity()->std::io::Result<()> {
    let _guard=EVENTS.lock().map_err(|_|std::io::Error::other("Activity log is unavailable"))?;
    let previous=crate::settings::data_dir().join("activity.jsonl.1");
    if previous.exists(){std::fs::remove_file(previous)?;}
    Ok(())
}

/// Logs startup and any panic (with location) so a report can show what went wrong.
pub fn init() {
    write("INFO", &format!("app started, version {}, {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH));
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        write("PANIC", &i.to_string());
        prev(i);
    }));
}
