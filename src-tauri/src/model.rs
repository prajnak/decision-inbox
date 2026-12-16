use serde::{Deserialize, Serialize};

/// One thing waiting on the user. `id` is stable per source thread so that
/// local state (done, snoozed, dismissed) survives a refresh.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    /// `gmail:<threadId>`, `github:<owner/repo>#<n>`, `slack:<channel>:<ts>`
    pub id: String,
    #[serde(default)]
    pub source: String,
    /// reply | decision | review | approval | task | mention
    pub kind: String,
    pub who: String,
    /// The ask, in one line.
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub url: String,
    /// Unix seconds of the last activity on the source thread.
    pub ts: i64,
    /// ISO date (YYYY-MM-DD) when a deadline is known.
    #[serde(default)]
    pub due: Option<String>,
    /// A recommended answer, when the importer supplied one.
    #[serde(default)]
    pub suggestion: Option<String>,
    /// People/HR/candidate matter: the subject is stored, the body never is.
    #[serde(default)]
    pub sensitive: bool,
    /// open | snoozed | done | dismissed | filtered
    #[serde(default = "open")]
    pub state: String,
    #[serde(default)]
    pub snooze_until: Option<i64>,
    /// Why the classifier hid it (state = filtered).
    #[serde(default)]
    pub filter_reason: Option<String>,
}

fn open() -> String {
    "open".into()
}

/// What the classifier sees before an item exists.
#[derive(Debug, Clone, Default)]
pub struct Raw {
    pub source: String,
    pub from: String,
    pub subject: String,
    pub labels: Vec<String>,
    /// Addressed to the user directly (To:), not through a list or cc.
    pub direct: bool,
    /// Whole days since the last activity.
    pub age_days: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SourceReport {
    pub source: String,
    pub fetched: usize,
    pub kept: usize,
    pub filtered: usize,
    pub error: Option<String>,
}
