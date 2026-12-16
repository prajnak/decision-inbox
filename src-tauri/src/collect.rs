//! Source adapters. Gmail and GitHub are read live through their CLIs.
//! Slack has no local credential, so it arrives as a snapshot file that goes
//! through the same importer anything else can use.

use crate::model::{Item, Raw, SourceReport};
use crate::rules::{Rules, Verdict};
use crate::tools;
use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

pub struct Collected {
    pub items: Vec<Item>,
    pub report: SourceReport,
}

fn blank(source: &str) -> Item {
    Item {
        id: String::new(),
        source: source.into(),
        kind: "reply".into(),
        who: String::new(),
        title: String::new(),
        detail: String::new(),
        url: String::new(),
        ts: 0,
        due: None,
        suggestion: None,
        sensitive: false,
        state: "open".into(),
        snooze_until: None,
        filter_reason: None,
    }
}

/// "Jane Doe <jane@x.com>" -> "Jane Doe"; a bare address stays as it is.
pub fn display_name(from: &str) -> String {
    let name = from.split('<').next().unwrap_or(from).trim().trim_matches(|c| c == '"' || c == '\'');
    if name.is_empty() {
        from.trim().trim_matches(|c| c == '<' || c == '>').to_string()
    } else {
        name.to_string()
    }
}

fn age_days(ts: i64) -> i64 {
    if ts <= 0 { 0 } else { (chrono::Utc::now().timestamp() - ts).max(0) / 86_400 }
}

fn tally(source: &str, items: &[Item], fetched: usize) -> SourceReport {
    let filtered = items.iter().filter(|i| i.state == "filtered").count();
    SourceReport { source: source.into(), fetched, kept: items.len() - filtered, filtered, error: None }
}

// ---- Gmail ---------------------------------------------------------------

#[derive(Deserialize)]
struct GogPage {
    #[serde(default, rename = "nextPageToken")]
    next: Option<String>,
    #[serde(default)]
    threads: Vec<GogThread>,
}

#[derive(Deserialize)]
struct GogThread {
    id: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    from: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    labels: Vec<String>,
}

fn gmail_search(query: &str) -> Result<Vec<GogThread>> {
    let mut all = Vec::new();
    let mut page: Option<String> = None;
    for _ in 0..10 {
        let mut args = vec!["gmail", "search", query, "--max", "100", "-j"];
        if let Some(p) = &page {
            args.extend(["--page", p.as_str()]);
        }
        let out = tools::run("gog", &args)?;
        let parsed: GogPage = serde_json::from_str(&out).context("gog returned something that is not its usual JSON")?;
        all.extend(parsed.threads);
        match parsed.next {
            Some(n) if !n.is_empty() => page = Some(n),
            _ => break,
        }
    }
    Ok(all)
}

fn local_ts(s: &str) -> i64 {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
        .ok()
        .and_then(|n| Local.from_local_datetime(&n).single())
        .map(|d| d.timestamp())
        .unwrap_or(0)
}

fn header<'a>(msg: &'a Value, name: &str) -> &'a str {
    msg["payload"]["headers"]
        .as_array()
        .and_then(|hs| {
            hs.iter().find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        })
        .and_then(|h| h["value"].as_str())
        .unwrap_or("")
}

fn is_sent(msg: &Value) -> bool {
    msg["labelIds"].as_array().is_some_and(|l| l.iter().any(|x| x == "SENT"))
}

fn unescape(s: &str) -> String {
    s.replace("&#39;", "'").replace("&quot;", "\"").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
}

/// What the thread's messages say about whose turn it is.
pub struct ThreadFacts {
    pub you_spoke_last: bool,
    pub who: String,
    pub snippet: String,
    pub ts: i64,
    /// To: line of the last message someone else sent.
    pub to: String,
}

/// Mail is yours to answer when you are on the To: line and the audience is
/// small. A status update to fifteen people is not a question to you.
pub fn addressed_to(to: &str, me: &[String]) -> bool {
    const SMALL_AUDIENCE: usize = 6;
    let to = to.to_lowercase();
    to.matches('@').count() <= SMALL_AUDIENCE && me.iter().any(|m| to.contains(&m.to_lowercase()))
}

/// The addresses `gog` is signed in as.
pub fn my_addresses() -> Vec<String> {
    let Ok(out) = tools::run("gog", &["auth", "list", "-j"]) else { return Vec::new() };
    serde_json::from_str::<Value>(&out)
        .ok()
        .and_then(|v| v["accounts"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|a| a["email"].as_str().map(str::to_string))
        .collect()
}

/// Of several approval mails that differ only in their run or version number,
/// only the newest is still a live gate.
pub fn supersede(items: &mut [Item]) {
    let key = |i: &Item| format!("{}|{}", i.who, i.title.chars().filter(|c| !c.is_ascii_digit()).collect::<String>());
    let mut newest: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for i in items.iter().filter(|i| i.kind == "approval" && i.state == "open") {
        let e = newest.entry(key(i)).or_insert(i.ts);
        *e = (*e).max(i.ts);
    }
    for i in items.iter_mut().filter(|i| i.kind == "approval" && i.state == "open") {
        if newest.get(&key(i)).is_some_and(|n| i.ts < *n) {
            i.state = "filtered".into();
            i.filter_reason = Some("superseded by a newer run".into());
        }
    }
}

pub fn thread_facts(thread: &Value) -> Option<ThreadFacts> {
    let msgs = thread["thread"]["messages"].as_array()?;
    let last = msgs.last()?;
    let last_other = msgs.iter().rev().find(|m| !is_sent(m)).unwrap_or(last);
    Some(ThreadFacts {
        you_spoke_last: is_sent(last),
        who: display_name(header(last_other, "From")),
        snippet: unescape(last_other["snippet"].as_str().unwrap_or("")),
        ts: last["internalDate"].as_str().and_then(|s| s.parse::<i64>().ok()).map(|ms| ms / 1000).unwrap_or(0),
        to: header(last_other, "To").to_string(),
    })
}

pub fn gmail(days: u32, rules: &Rules, me: &[String]) -> Result<Collected> {
    let base = format!("in:inbox newer_than:{days}d");
    let threads = gmail_search(&base)?;
    let direct: HashSet<String> = gmail_search(&format!("{base} to:me"))?.into_iter().map(|t| t.id).collect();
    let fetched = threads.len();
    let mut items = Vec::new();
    // (index into items, thread id, needs_direct) for threads worth reading in full.
    let mut to_read: Vec<(usize, String, bool)> = Vec::new();
    for t in threads {
        let raw = Raw {
            source: "gmail".into(),
            from: t.from.clone(),
            subject: t.subject.clone(),
            labels: t.labels.clone(),
            direct: direct.contains(&t.id),
            age_days: age_days(local_ts(&t.date)),
        };
        let mut it = blank("gmail");
        it.id = format!("gmail:{}", t.id);
        it.who = display_name(&t.from);
        it.title = if t.subject.trim().is_empty() { "(no subject)".into() } else { t.subject.clone() };
        it.url = format!("https://mail.google.com/mail/u/0/#inbox/{}", t.id);
        it.ts = local_ts(&t.date);
        match rules.classify(&raw) {
            // A filtered row keeps its subject and the reason, never a body.
            Verdict::Drop { reason, sensitive } => {
                it.state = "filtered".into();
                it.filter_reason = Some(reason);
                it.sensitive = sensitive;
            }
            Verdict::Keep { kind, sensitive, needs_direct, .. } => {
                it.kind = kind;
                it.sensitive = sensitive;
                to_read.push((items.len(), t.id.clone(), needs_direct));
            }
        }
        items.push(it);
    }

    // Read the kept threads a few at a time. One that cannot be read stays in
    // the inbox without its excerpt; it does not sink the whole source.
    const PARALLEL: usize = 6;
    for chunk in to_read.chunks(PARALLEL) {
        let facts: Vec<Option<ThreadFacts>> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(_, id, _)| {
                    s.spawn(move || {
                        let out = tools::run("gog", &["gmail", "thread", "get", id, "-j"]).ok()?;
                        thread_facts(&serde_json::from_str::<Value>(&out).ok()?)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().ok().flatten()).collect()
        });
        for ((idx, _, needs_direct), f) in chunk.iter().zip(facts) {
            let Some(f) = f else { continue };
            let it = &mut items[*idx];
            if f.ts > 0 {
                it.ts = f.ts;
            }
            if !f.who.is_empty() {
                it.who = f.who;
            }
            if f.you_spoke_last {
                it.state = "filtered".into();
                it.filter_reason = Some("you replied last".into());
            } else if *needs_direct && !me.is_empty() && !addressed_to(&f.to, me) {
                it.state = "filtered".into();
                it.filter_reason = Some("sent to a wide audience, not to you".into());
            } else {
                it.detail = f.snippet;
            }
        }
    }
    supersede(&mut items);
    let report = tally("gmail", &items, fetched);
    Ok(Collected { items, report })
}

// ---- GitHub --------------------------------------------------------------

#[derive(Deserialize)]
struct GhPr {
    number: u64,
    title: String,
    url: String,
    #[serde(rename = "updatedAt")]
    updated_at: String,
    author: GhAuthor,
    repository: GhRepo,
}

#[derive(Deserialize)]
struct GhAuthor {
    #[serde(default)]
    login: String,
}

/// Four or more open requests from one author with the same title are one
/// decision, not thirty. They become a single row that links to the set.
pub fn bundle(items: Vec<Item>) -> Vec<Item> {
    const BULK: usize = 4;
    let subject = |i: &Item| i.title.split_once(' ').map(|x| x.1.to_string()).unwrap_or_default();
    let mut groups: std::collections::BTreeMap<(String, String), Vec<Item>> = Default::default();
    let mut out = Vec::new();
    for i in items {
        if i.state == "open" {
            groups.entry((i.who.clone(), subject(&i))).or_default().push(i);
        } else {
            out.push(i);
        }
    }
    for ((who, title), members) in groups {
        if members.len() < BULK {
            out.extend(members);
            continue;
        }
        let mut repos: Vec<&str> = members.iter().filter_map(|m| m.title.split('#').next()).collect();
        repos.sort_unstable();
        let mut it = blank("github");
        it.kind = "review".into();
        it.id = format!("github:bulk:{who}:{title}");
        it.title = format!("{} pull requests: {title}", members.len());
        it.detail = format!("Same change across: {}.", repos.join(", "));
        it.url = format!("https://github.com/pulls?q=is%3Aopen+is%3Apr+review-requested%3A%40me+author%3A{who}");
        it.ts = members.iter().map(|m| m.ts).max().unwrap_or(0);
        it.who = who;
        out.push(it);
    }
    out
}

#[derive(Deserialize)]
struct GhRepo {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
    name: String,
}

pub fn parse_github(json: &str, rules: &Rules) -> Result<Vec<Item>> {
    let prs: Vec<GhPr> = serde_json::from_str(json).context("gh returned something that is not its usual JSON")?;
    Ok(prs
        .into_iter()
        .map(|pr| {
            let ts = DateTime::parse_from_rfc3339(&pr.updated_at).map(|d| d.timestamp()).unwrap_or(0);
            let raw = Raw {
                source: "github".into(),
                from: pr.author.login.clone(),
                subject: pr.title.clone(),
                age_days: age_days(ts),
                ..Default::default()
            };
            let mut it = blank("github");
            it.id = format!("github:{}#{}", pr.repository.name_with_owner, pr.number);
            it.who = pr.author.login;
            it.title = format!("{}#{} {}", pr.repository.name, pr.number, pr.title);
            it.url = pr.url;
            it.ts = ts;
            match rules.classify(&raw) {
                Verdict::Keep { kind, .. } => it.kind = kind,
                Verdict::Drop { reason, .. } => {
                    it.state = "filtered".into();
                    it.filter_reason = Some(reason);
                }
            }
            it
        })
        .collect())
}

pub fn github(rules: &Rules) -> Result<Collected> {
    let out = tools::run(
        "gh",
        &[
            "search", "prs", "--review-requested=@me", "--state=open", "--limit", "100",
            "--json", "repository,number,title,author,updatedAt,url",
        ],
    )?;
    let parsed = parse_github(&out, rules)?;
    let fetched = parsed.len();
    let items = bundle(parsed);
    let report = tally("github", &items, fetched);
    Ok(Collected { items, report })
}

// ---- Snapshot import (Slack today; any source that can write JSON) -------

#[derive(Deserialize)]
pub struct Snapshot {
    pub source: String,
    pub generated_at: String,
    pub items: Vec<Item>,
}

pub fn parse_snapshot(text: &str) -> Result<Snapshot> {
    let mut snap: Snapshot = serde_json::from_str(text).context("snapshot is not valid")?;
    anyhow::ensure!(
        matches!(snap.source.as_str(), "slack" | "gmail" | "github"),
        "snapshot source must be slack, gmail or github, got \"{}\"",
        snap.source
    );
    let prefix = format!("{}:", snap.source);
    for it in &mut snap.items {
        anyhow::ensure!(it.id.starts_with(&prefix), "item id \"{}\" must start with \"{prefix}\"", it.id);
        it.source = snap.source.clone();
        if it.state != "filtered" {
            it.state = "open".into();
        }
        it.snooze_until = None;
    }
    Ok(snap)
}

pub fn snapshot(path: &Path) -> Result<(Collected, String)> {
    let text = std::fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let snap = parse_snapshot(&text)?;
    let report = tally(&snap.source, &snap.items, snap.items.len());
    Ok((Collected { items: snap.items, report }, snap.generated_at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::DEFAULT_RULES;
    use serde_json::json;

    #[test]
    fn display_names() {
        assert_eq!(display_name("Jane Doe <jane@x.com>"), "Jane Doe");
        assert_eq!(display_name("\"Jane (Jira)\" <jira@x.net>"), "Jane (Jira)");
        assert_eq!(display_name("jane@x.com"), "jane@x.com");
        assert_eq!(display_name("<jane@x.com>"), "jane@x.com");
    }

    fn msg(from: &str, sent: bool, snippet: &str, ms: &str) -> Value {
        json!({
            "internalDate": ms, "snippet": snippet,
            "labelIds": if sent { json!(["SENT"]) } else { json!(["INBOX"]) },
            "payload": {"headers": [{"name": "From", "value": from}, {"name": "X-Odd"}]}
        })
    }

    #[test]
    fn a_thread_you_answered_last_is_not_waiting_on_you() {
        let t = json!({"thread": {"messages": [
            msg("Boss <boss@x.com>", false, "can you look?", "1000000"),
            msg("Me <me@x.com>", true, "done", "2000000"),
        ]}});
        let f = thread_facts(&t).unwrap();
        assert!(f.you_spoke_last);
        assert_eq!(f.who, "Boss");
    }

    #[test]
    fn a_thread_someone_else_answered_last_is() {
        let t = json!({"thread": {"messages": [
            msg("Me <me@x.com>", true, "plan is up", "1000000"),
            msg("Boss <boss@x.com>", false, "Could we grab 30 minutes? It&#39;s urgent", "2000000"),
        ]}});
        let f = thread_facts(&t).unwrap();
        assert!(!f.you_spoke_last);
        assert_eq!(f.who, "Boss");
        assert_eq!(f.snippet, "Could we grab 30 minutes? It's urgent");
        assert_eq!(f.ts, 2000);
    }

    #[test]
    fn github_prs_become_review_items() {
        let rules = Rules::parse(DEFAULT_RULES, &[]).unwrap();
        let fresh = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let json = format!(
            r#"[{{"author":{{"login":"dev"}},"number":7,"repository":{{"name":"api","nameWithOwner":"org/api"}},
            "title":"fix: a thing","updatedAt":"{fresh}","url":"https://github.com/org/api/pull/7"}},
            {{"author":{{"login":"dev"}},"number":8,"repository":{{"name":"api","nameWithOwner":"org/api"}},
            "title":"old one","updatedAt":"2020-01-01T00:00:00Z","url":"https://github.com/org/api/pull/8"}}]"#
        );
        let items = parse_github(&json, &rules).unwrap();
        assert_eq!(items[1].state, "filtered", "quiet for years");
        assert_eq!(items[0].id, "github:org/api#7");
        assert_eq!(items[0].kind, "review");
        assert_eq!(items[0].title, "api#7 fix: a thing");
        assert_eq!(items[0].state, "open");
    }

    fn pr(repo: &str, who: &str, title: &str, ts: i64) -> Item {
        let mut it = blank("github");
        it.id = format!("github:org/{repo}#1");
        it.who = who.into();
        it.title = format!("{repo}#1 {title}");
        it.ts = ts;
        it
    }

    #[test]
    fn the_same_change_across_many_repos_is_one_row() {
        let mut prs: Vec<Item> = ["a", "b", "c", "d", "e"].iter().map(|r| pr(r, "secbot", "chore: move the base image", 10)).collect();
        prs[2].ts = 99;
        prs.push(pr("api", "dev", "fix: a thing", 5));
        prs.push(pr("gui", "dev", "fix: another", 5));
        let out = bundle(prs);
        assert_eq!(out.len(), 3);
        let bulk = out.iter().find(|i| i.id.starts_with("github:bulk:")).unwrap();
        assert_eq!(bulk.title, "5 pull requests: chore: move the base image");
        assert_eq!(bulk.detail, "Same change across: a, b, c, d, e.");
        assert_eq!(bulk.ts, 99);
        assert!(bulk.url.contains("author%3Asecbot"));
    }

    #[test]
    fn only_the_newest_of_a_run_of_gate_mails_stays_open() {
        let gate = |title: &str, ts: i64| {
            let mut it = blank("gmail");
            it.kind = "approval".into();
            it.who = "Releases".into();
            it.title = title.into();
            it.ts = ts;
            it
        };
        let mut items = vec![
            gate("[Data] model.db 20261214.r24 ready to promote", 10),
            gate("[Data] model.db 20261214.r25 ready to promote", 20),
            gate("[Data] events.db 20261215.r2 ready to promote", 5),
        ];
        supersede(&mut items);
        let states: Vec<&str> = items.iter().map(|i| i.state.as_str()).collect();
        assert_eq!(states, ["filtered", "open", "open"]);
    }

    #[test]
    fn mail_to_a_crowd_is_not_addressed_to_you() {
        let me = vec!["Me@x.com".to_string()];
        assert!(addressed_to("Me <me@x.com>, Boss <boss@x.com>", &me));
        assert!(!addressed_to("Boss <boss@x.com>", &me));
        let crowd = (0..7).map(|i| format!("p{i}@x.com")).collect::<Vec<_>>().join(", ") + ", me@x.com";
        assert!(!addressed_to(&crowd, &me));
    }

    #[test]
    fn snapshot_ids_must_belong_to_their_source() {
        let good = r#"{"source":"slack","generated_at":"2026-12-15T15:00:00+05:30","items":[
            {"id":"slack:C1:1.2","source":"x","kind":"decision","who":"A","title":"t","url":"https://s","ts":5,"state":"done"}]}"#;
        let snap = parse_snapshot(good).unwrap();
        assert_eq!(snap.items[0].source, "slack");
        assert_eq!(snap.items[0].state, "open", "a snapshot cannot set user state");
        let bad = good.replace("slack:C1", "gmail:C1");
        assert!(parse_snapshot(&bad).is_err());
    }
}
