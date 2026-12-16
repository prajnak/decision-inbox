mod collect;
mod model;
mod redact;
mod rules;
mod store;
mod tools;

use collect::Collected;
use model::{Item, SourceReport};
use rules::Rules;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{Manager, State};

const WINDOW_DAYS: u32 = 4;
const SNAPSHOT_FILE: &str = "slack-snapshot.json";
const RULES_FILE: &str = "rules.toml";

struct AppState {
    db: Mutex<Connection>,
    dir: PathBuf,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn load_rules(dir: &std::path::Path, me: &[String]) -> anyhow::Result<Rules> {
    let custom = dir.join(RULES_FILE);
    if custom.is_file() {
        let body = std::fs::read_to_string(&custom)?;
        return Rules::parse(&body, me).map_err(|e| e.context(format!("in {}", custom.display())));
    }
    Rules::parse(rules::DEFAULT_RULES, me)
}

/// Write one source's items, then close what the source no longer lists.
fn apply(conn: &Connection, c: &Collected, since: i64) -> anyhow::Result<()> {
    let mut seen = HashSet::new();
    for it in &c.items {
        seen.insert(it.id.clone());
        store::upsert(conn, it.clone())?;
    }
    store::resolve_missing(conn, &c.report.source, &seen, since)?;
    Ok(())
}

fn failed(source: &str, e: anyhow::Error) -> SourceReport {
    SourceReport { source: source.into(), error: Some(text(e)), ..Default::default() }
}

#[derive(Serialize)]
struct Meta {
    data_dir: String,
    rules_file: String,
    custom_rules: bool,
    snapshot_file: String,
    slack_snapshot_at: Option<String>,
    last_refresh: Option<i64>,
    tools: Vec<(String, Option<String>)>,
}

#[tauri::command]
fn list_items(state: State<'_, AppState>) -> Result<Vec<Item>, String> {
    let db = state.db.lock().unwrap();
    store::list(&db, now()).map_err(text)
}

#[tauri::command]
fn set_state(state: State<'_, AppState>, id: String, to: String, snooze_until: Option<i64>) -> Result<(), String> {
    let db = state.db.lock().unwrap();
    store::set_state(&db, &id, &to, snooze_until).map_err(text)
}

#[tauri::command]
fn meta(state: State<'_, AppState>) -> Result<Meta, String> {
    let db = state.db.lock().unwrap();
    Ok(Meta {
        data_dir: state.dir.display().to_string(),
        rules_file: state.dir.join(RULES_FILE).display().to_string(),
        custom_rules: state.dir.join(RULES_FILE).is_file(),
        snapshot_file: state.dir.join(SNAPSHOT_FILE).display().to_string(),
        slack_snapshot_at: store::get_meta(&db, "slack_snapshot_at").map_err(text)?,
        last_refresh: store::get_meta(&db, "last_refresh").map_err(text)?.and_then(|s| s.parse().ok()),
        tools: ["gog", "gh"]
            .iter()
            .map(|t| (t.to_string(), tools::resolve(t).map(|p| p.display().to_string())))
            .collect(),
    })
}

/// Pull every source. One source failing does not stop the others: its error
/// comes back in the report and its existing items are left as they were.
#[tauri::command]
async fn refresh(state: State<'_, AppState>) -> Result<Vec<SourceReport>, String> {
    let dir = state.dir.clone();
    type Pulled = (Vec<(&'static str, anyhow::Result<Collected>)>, Option<anyhow::Result<(Collected, String)>>);
    let pulled: Pulled = tauri::async_runtime::spawn_blocking(move || {
        let me = collect::my_addresses();
        let rules = match load_rules(&dir, &me) {
            Ok(r) => r,
            Err(e) => {
                let msg = text(e);
                return (
                    vec![("gmail", Err(anyhow::anyhow!(msg.clone()))), ("github", Err(anyhow::anyhow!(msg)))],
                    None,
                );
            }
        };
        let (mail, prs) = std::thread::scope(|s| {
            let m = s.spawn(|| collect::gmail(WINDOW_DAYS, &rules, &me));
            let g = s.spawn(|| collect::github(&rules));
            (m.join(), g.join())
        });
        let flat = |r: std::thread::Result<anyhow::Result<Collected>>| {
            r.unwrap_or_else(|_| Err(anyhow::anyhow!("collector crashed")))
        };
        let snap_path = dir.join(SNAPSHOT_FILE);
        let snap = snap_path.is_file().then(|| collect::snapshot(&snap_path));
        (vec![("gmail", flat(mail)), ("github", flat(prs))], snap)
    })
    .await
    .map_err(|e| e.to_string())?;

    let db = state.db.lock().unwrap();
    let since = now() - i64::from(WINDOW_DAYS) * 86_400;
    let mut reports = Vec::new();
    for (source, result) in pulled.0 {
        reports.push(match result {
            // GitHub lists every open request whatever its age, so nothing is out of window.
            Ok(c) => match apply(&db, &c, if source == "github" { 0 } else { since }) {
                Ok(()) => c.report,
                Err(e) => failed(source, e),
            },
            Err(e) => failed(source, e),
        });
    }
    reports.push(match pulled.1 {
        // No snapshot is a normal state, not a failure; the sidebar says so.
        None => SourceReport { source: "slack".into(), ..Default::default() },
        Some(Ok((c, generated_at))) => match apply(&db, &c, 0)
            .and_then(|()| store::set_meta(&db, &format!("{}_snapshot_at", c.report.source), &generated_at))
        {
            Ok(()) => c.report,
            Err(e) => failed("slack", e),
        },
        Some(Err(e)) => failed("slack", e),
    });
    store::set_meta(&db, "last_refresh", &now().to_string()).map_err(text)?;
    Ok(reports)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = store::open(&dir.join("inbox.sqlite3")).map_err(|e| text(e))?;
            app.manage(AppState { db: Mutex::new(db), dir });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![list_items, set_state, meta, refresh])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
