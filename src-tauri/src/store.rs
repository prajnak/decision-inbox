//! SQLite store. Sources own the content of an item; the user owns its state.

use crate::model::Item;
use crate::redact::redact;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::Path;

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    init(&conn)?;
    Ok(conn)
}

pub fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS items (
            id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            kind TEXT NOT NULL,
            who TEXT NOT NULL,
            title TEXT NOT NULL,
            detail TEXT NOT NULL DEFAULT '',
            url TEXT NOT NULL,
            ts INTEGER NOT NULL,
            due TEXT,
            suggestion TEXT,
            sensitive INTEGER NOT NULL DEFAULT 0,
            state TEXT NOT NULL DEFAULT 'open',
            snooze_until INTEGER,
            filter_reason TEXT,
            auto_resolved INTEGER NOT NULL DEFAULT 0,
            pinned INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    Ok(())
}

/// Redact secrets from every string. People matters are stored like any
/// other mail; `sensitive` only labels them in the UI.
pub fn sanitize(mut it: Item) -> Item {
    it.who = redact(&it.who);
    it.title = redact(&it.title);
    it.detail = redact(&it.detail);
    it.url = redact(&it.url);
    it.suggestion = it.suggestion.map(|s| redact(&s));
    it
}

/// Insert or refresh an item from a source.
///
/// The source decides between open and filtered. A state the user set wins,
/// except that new activity on a thread reopens one marked done. Dismissed
/// means "never show this thread again" and stays put. Reopening an item pins
/// it, so a filtered item moved to the inbox by hand stays there.
pub fn upsert(conn: &Connection, incoming: Item) -> Result<()> {
    let it = sanitize(incoming);
    let prior: Option<(String, i64, i64, bool)> = conn
        .query_row("SELECT state, ts, auto_resolved, pinned FROM items WHERE id = ?1", [&it.id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    // Pinned: the user pulled it out of Filtered, so the filter no longer applies to it.
    let pinned = prior.as_ref().is_some_and(|p| p.3);
    let source_state = if it.state == "filtered" && !pinned { "filtered" } else { "open" };
    let prior = prior.map(|(s, t, a, _)| (s, t, a));
    let state = match &prior {
        None => source_state.to_string(),
        Some((s, _, _)) if s == "dismissed" || s == "snoozed" => s.clone(),
        // Closed by a refresh because the source stopped listing it: it is back.
        Some((s, _, auto)) if s == "done" && *auto == 1 => source_state.to_string(),
        Some((s, old_ts, _)) if s == "done" => {
            if it.ts > *old_ts && source_state == "open" { "open".into() } else { "done".into() }
        }
        Some(_) => source_state.to_string(),
    };
    conn.execute(
        "INSERT INTO items (id, source, kind, who, title, detail, url, ts, due, suggestion, sensitive, state, filter_reason, auto_resolved)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,0)
         ON CONFLICT(id) DO UPDATE SET
            source=excluded.source, kind=excluded.kind, who=excluded.who, title=excluded.title,
            detail=excluded.detail, url=excluded.url, ts=excluded.ts, due=excluded.due,
            suggestion=excluded.suggestion, sensitive=excluded.sensitive, state=excluded.state,
            filter_reason=excluded.filter_reason,
            auto_resolved=CASE WHEN excluded.state='done' THEN auto_resolved ELSE 0 END",
        params![
            it.id, it.source, it.kind, it.who, it.title, it.detail, it.url, it.ts, it.due,
            it.suggestion, it.sensitive, state, it.filter_reason
        ],
    )?;
    Ok(())
}

/// Close open items a source no longer lists (the PR got its review, the mail
/// left the inbox). `since` limits this to the window the source was asked for.
pub fn resolve_missing(conn: &Connection, source: &str, seen: &HashSet<String>, since: i64) -> Result<usize> {
    let mut stmt = conn.prepare("SELECT id FROM items WHERE source = ?1 AND state = 'open' AND ts >= ?2")?;
    let ids: Vec<String> = stmt.query_map(params![source, since], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut n = 0;
    for id in ids.iter().filter(|id| !seen.contains(*id)) {
        n += conn.execute("UPDATE items SET state='done', auto_resolved=1 WHERE id = ?1", [id])?;
    }
    Ok(n)
}

pub fn set_state(conn: &Connection, id: &str, state: &str, snooze_until: Option<i64>) -> Result<()> {
    anyhow::ensure!(
        matches!(state, "open" | "done" | "snoozed" | "dismissed"),
        "unknown state \"{state}\""
    );
    anyhow::ensure!(state != "snoozed" || snooze_until.is_some(), "a snooze needs a wake time");
    let until = if state == "snoozed" { snooze_until } else { None };
    let n = conn.execute(
        "UPDATE items SET state = ?2, snooze_until = ?3, auto_resolved = 0,
                pinned = CASE WHEN ?2 = 'open' THEN 1 ELSE pinned END
         WHERE id = ?1",
        params![id, state, until],
    )?;
    anyhow::ensure!(n == 1, "no item with id {id}");
    Ok(())
}

pub fn list(conn: &Connection, now: i64) -> Result<Vec<Item>> {
    conn.execute(
        "UPDATE items SET state='open', snooze_until=NULL WHERE state='snoozed' AND snooze_until <= ?1",
        [now],
    )?;
    let mut stmt = conn.prepare(
        "SELECT id, source, kind, who, title, detail, url, ts, due, suggestion, sensitive, state, snooze_until, filter_reason
         FROM items ORDER BY ts DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Item {
            id: r.get(0)?,
            source: r.get(1)?,
            kind: r.get(2)?,
            who: r.get(3)?,
            title: r.get(4)?,
            detail: r.get(5)?,
            url: r.get(6)?,
            ts: r.get(7)?,
            due: r.get(8)?,
            suggestion: r.get(9)?,
            sensitive: r.get(10)?,
            state: r.get(11)?,
            snooze_until: r.get(12)?,
            filter_reason: r.get(13)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        c
    }

    fn item(id: &str, ts: i64) -> Item {
        Item {
            id: id.into(),
            source: "slack".into(),
            kind: "reply".into(),
            who: "A Colleague".into(),
            title: "Can you hold the removal?".into(),
            detail: "context".into(),
            url: "https://example.slack.com/archives/C1/p1".into(),
            ts,
            due: None,
            suggestion: None,
            sensitive: false,
            state: "open".into(),
            snooze_until: None,
            filter_reason: None,
        }
    }

    fn state(c: &Connection, id: &str) -> String {
        list(c, 0).unwrap().into_iter().find(|i| i.id == id).unwrap().state
    }

    #[test]
    fn done_survives_a_refresh_and_reopens_on_new_activity() {
        let c = db();
        upsert(&c, item("a", 100)).unwrap();
        set_state(&c, "a", "done", None).unwrap();
        upsert(&c, item("a", 100)).unwrap();
        assert_eq!(state(&c, "a"), "done");
        upsert(&c, item("a", 200)).unwrap();
        assert_eq!(state(&c, "a"), "open");
    }

    #[test]
    fn dismissed_never_comes_back() {
        let c = db();
        upsert(&c, item("a", 100)).unwrap();
        set_state(&c, "a", "dismissed", None).unwrap();
        upsert(&c, item("a", 999)).unwrap();
        assert_eq!(state(&c, "a"), "dismissed");
    }

    #[test]
    fn snooze_wakes_at_its_time() {
        let c = db();
        upsert(&c, item("a", 100)).unwrap();
        set_state(&c, "a", "snoozed", Some(500)).unwrap();
        assert_eq!(list(&c, 499).unwrap()[0].state, "snoozed");
        assert_eq!(list(&c, 500).unwrap()[0].state, "open");
        assert!(set_state(&c, "a", "snoozed", None).is_err());
    }

    #[test]
    fn items_the_source_drops_are_closed_and_return_if_relisted() {
        let c = db();
        upsert(&c, item("a", 100)).unwrap();
        upsert(&c, item("b", 100)).unwrap();
        upsert(&c, item("old", 10)).unwrap();
        let seen: HashSet<String> = ["a".to_string()].into();
        assert_eq!(resolve_missing(&c, "slack", &seen, 50).unwrap(), 1);
        assert_eq!(state(&c, "a"), "open");
        assert_eq!(state(&c, "b"), "done");
        assert_eq!(state(&c, "old"), "open", "outside the fetch window, left alone");
        upsert(&c, item("b", 100)).unwrap();
        assert_eq!(state(&c, "b"), "open", "relisted with no new activity still returns");
    }

    #[test]
    fn sensitive_items_keep_their_subject_and_body() {
        let c = db();
        let mut it = item("hr", 100);
        it.sensitive = true;
        it.title = "Fwd: Resignation - A Person".into();
        it.detail = "body text".into();
        it.suggestion = Some("advice".into());
        upsert(&c, it).unwrap();
        let got = &list(&c, 0).unwrap()[0];
        assert_eq!(got.title, "Fwd: Resignation - A Person");
        assert_eq!(got.detail, "body text");
        assert_eq!(got.suggestion.as_deref(), Some("advice"));
    }

    #[test]
    fn secrets_are_redacted_on_the_way_in() {
        let c = db();
        let mut it = item("s", 100);
        it.detail = "link https://claude.ai/artifact/abc?sk=Zz9Yy8Xx7 ok".into();
        upsert(&c, it).unwrap();
        assert!(list(&c, 0).unwrap()[0].detail.contains("sk=[redacted]"));
    }

    #[test]
    fn a_filtered_item_moved_to_the_inbox_by_hand_stays_there() {
        let c = db();
        let mut it = item("f", 100);
        it.state = "filtered".into();
        upsert(&c, it.clone()).unwrap();
        set_state(&c, "f", "open", None).unwrap();
        upsert(&c, it).unwrap();
        assert_eq!(state(&c, "f"), "open");
    }

    #[test]
    fn a_filtered_item_can_be_promoted_by_the_source() {
        let c = db();
        let mut it = item("f", 100);
        it.state = "filtered".into();
        upsert(&c, it).unwrap();
        assert_eq!(state(&c, "f"), "filtered");
        upsert(&c, item("f", 100)).unwrap();
        assert_eq!(state(&c, "f"), "open");
    }
}
