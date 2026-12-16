//! The noise filter: an ordered list of regex rules, first match decides.

use crate::model::Raw;
use anyhow::{Context, Result};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;

pub const DEFAULT_RULES: &str = include_str!("../rules.default.toml");

#[derive(Deserialize)]
struct RuleFile {
    #[serde(default)]
    rule: Vec<RuleSpec>,
}

#[derive(Deserialize)]
struct RuleSpec {
    name: String,
    source: Option<String>,
    from: Option<String>,
    subject: Option<String>,
    label: Option<String>,
    action: String,
    kind: Option<String>,
    #[serde(default)]
    sensitive: bool,
    #[serde(default)]
    needs_direct: bool,
    older_than_days: Option<i64>,
}

struct Rule {
    name: String,
    source: Option<String>,
    from: Option<Regex>,
    subject: Option<Regex>,
    label: Option<Regex>,
    keep: bool,
    kind: String,
    sensitive: bool,
    needs_direct: bool,
    older_than_days: Option<i64>,
}

pub struct Rules(Vec<Rule>);

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Keep { kind: String, sensitive: bool, rule: String, needs_direct: bool },
    Drop { reason: String, sensitive: bool },
}

fn rx(name: &str, field: &str, pat: &Option<String>) -> Result<Option<Regex>> {
    pat.as_ref()
        .map(|p| {
            RegexBuilder::new(p)
                .case_insensitive(true)
                .build()
                .with_context(|| format!("rule \"{name}\": bad {field} pattern"))
        })
        .transpose()
}

/// Regex alternation of the domains of your signed-in addresses, for the
/// `{my_domain}` placeholder. With no address it matches nothing.
fn domain_pattern(me: &[String]) -> String {
    let mut domains: Vec<String> = me
        .iter()
        .filter_map(|a| a.rsplit_once('@').map(|(_, d)| regex::escape(&d.to_lowercase())))
        .collect();
    domains.sort();
    domains.dedup();
    if domains.is_empty() { "[^\\s\\S]".into() } else { format!("(?:{})", domains.join("|")) }
}

impl Rules {
    /// `me` is your own addresses; `{my_domain}` in any pattern becomes their domains.
    pub fn parse(text: &str, me: &[String]) -> Result<Rules> {
        let file: RuleFile = toml::from_str(text).context("rules file is not valid TOML")?;
        let domain = domain_pattern(me);
        let fill = |p: Option<String>| p.map(|p| p.replace("{my_domain}", &domain));
        let mut out = Vec::new();
        for s in file.rule {
            let keep = match s.action.as_str() {
                "keep" => true,
                "drop" => false,
                other => anyhow::bail!("rule \"{}\": action must be keep or drop, got \"{other}\"", s.name),
            };
            out.push(Rule {
                from: rx(&s.name, "from", &fill(s.from.clone()))?,
                subject: rx(&s.name, "subject", &fill(s.subject.clone()))?,
                label: rx(&s.name, "label", &fill(s.label.clone()))?,
                keep,
                kind: s.kind.unwrap_or_else(|| "reply".into()),
                sensitive: s.sensitive,
                needs_direct: s.needs_direct,
                older_than_days: s.older_than_days,
                source: s.source,
                name: s.name,
            });
        }
        Ok(Rules(out))
    }

    pub fn classify(&self, raw: &Raw) -> Verdict {
        for r in &self.0 {
            if r.source.as_deref().is_some_and(|s| s != raw.source) {
                continue;
            }
            if r.from.as_ref().is_some_and(|x| !x.is_match(&raw.from)) {
                continue;
            }
            if r.subject.as_ref().is_some_and(|x| !x.is_match(&raw.subject)) {
                continue;
            }
            if r.label.as_ref().is_some_and(|x| !raw.labels.iter().any(|l| x.is_match(l))) {
                continue;
            }
            if r.older_than_days.is_some_and(|d| raw.age_days <= d) {
                continue;
            }
            if !r.keep {
                return Verdict::Drop { reason: r.name.clone(), sensitive: r.sensitive };
            }
            if r.needs_direct && !raw.direct {
                return Verdict::Drop { reason: format!("{}, but not addressed to you", r.name), sensitive: r.sensitive };
            }
            return Verdict::Keep {
                kind: r.kind.clone(),
                sensitive: r.sensitive,
                rule: r.name.clone(),
                needs_direct: r.needs_direct,
            };
        }
        Verdict::Drop { reason: "no rule matched".into(), sensitive: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(from: &str, subject: &str, labels: &[&str], direct: bool) -> Raw {
        Raw {
            source: "gmail".into(),
            from: from.into(),
            subject: subject.into(),
            labels: labels.iter().map(|s| s.to_string()).collect(),
            direct,
            age_days: 0,
        }
    }

    fn me() -> Vec<String> {
        vec!["me@example.com".into()]
    }

    fn kept(v: &Verdict) -> Option<(&str, bool)> {
        match v {
            Verdict::Keep { kind, sensitive, .. } => Some((kind.as_str(), *sensitive)),
            Verdict::Drop { .. } => None,
        }
    }

    // Subjects below are the real shapes seen in a three-day inbox sweep.
    #[test]
    fn drops_machine_noise() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let noise = [
            ("Azure DevOps <azuredevops@microsoft.com>", "[Build failed] web-release - org/charts:develop - proj - aa1e32e0"),
            ("Azure DevOps <azuredevops@microsoft.com>", "[Build succeeded] api-release - org/api:main"),
            ("Gemini <gemini-notes@google.com>", "Notes: \"Daily Standup\" Dec 15, 2026"),
            ("Someone <someone@example.com>", "Accepted: Platform Architecture Review - Bi-Weekly @ Tue Dec 15"),
            ("Someone <someone@example.com>", "Updated invitation: Daily Sync @ Tue Dec 15, 2026"),
            ("GitHub <noreply@github.com>", "[org/api] Dependabot alerts digest"),
            ("HR System <no-reply@hr.example>", "Daily Email Digest"),
            ("DoNotReply <DoNotReply@notifications.example.com>", "Weekly digest · 41 repos · 356 PRs"),
            ("Reviewer <notifications@github.com>", "Re: [org/api] feat(pipelines): something (PR #12)"),
            ("\"A Person (Jira)\" <jira@org.atlassian.net>", "[JIRA] (PROJ-101) Some ticket"),
            ("\"Someone (via Google Slides)\" <drive-shares-dm-noreply@google.com>", "Presentation shared with you: \"Q3 plan\""),
            ("Claude <no-reply-claude@mail.anthropic.com>", "Someone shared \"a doc\" with you on Claude"),
            ("Sales Person <sales@vendor.example>", "WhatsApp Business API Solutions"),
            ("Hiring <no-reply@ats.example>", "Online Interview scheduled | A Candidate | Some Role"),
        ];
        for (from, subject) in noise {
            let v = r.classify(&mail(from, subject, &["INBOX"], true));
            assert!(kept(&v).is_none(), "should drop: {subject} -> {v:?}");
        }
    }

    #[test]
    fn keeps_approval_gates_and_named_jira() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let cases = [
            ("Azure DevOps <azuredevops@microsoft.com>", "[Run stage approval pending] web - 20261215.1:Promote", "approval"),
            ("Releases <releases@notifications.example.com>", "[Data] model.db 20261214.r25 ready to promote", "approval"),
            ("\"A Person (Jira)\" <jira@org.atlassian.net>", "[JIRA] A Person mentioned you on PROJ-102", "mention"),
            ("\"A Person (Jira)\" <jira@org.atlassian.net>", "[JIRA] A Person assigned PROJ-103 to you", "task"),
            ("A Colleague <a.colleague@example.com>", "Can you review the plan?", "reply"),
        ];
        for (from, subject, kind) in cases {
            let v = r.classify(&mail(from, subject, &["INBOX"], true));
            assert_eq!(kept(&v), Some((kind, false)), "{subject} -> {v:?}");
        }
    }

    #[test]
    fn list_mail_is_not_yours_to_answer() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let cc = mail("A Colleague <a.colleague@example.com>", "Design needs for the platform", &["INBOX"], false);
        assert!(kept(&r.classify(&cc)).is_none());
        let approval = mail("Azure DevOps <azuredevops@microsoft.com>", "[Manual Validation pending]", &["INBOX"], false);
        assert!(kept(&r.classify(&approval)).is_none());
    }

    #[test]
    fn people_mail_is_kept_but_flagged_sensitive() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        for subject in ["Fwd: Resignation - Someone", "Promotion", "Upcoming Leave Schedule-December", "Reminder: Feedback overdue | A Candidate"] {
            let v = r.classify(&mail("Someone <someone@example.com>", subject, &["INBOX"], false));
            assert_eq!(kept(&v).map(|k| k.1), Some(true), "{subject} -> {v:?}");
        }
    }

    #[test]
    fn dropped_recruiting_mail_keeps_no_candidate_name() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let v = r.classify(&mail("Hiring <no-reply@ats.example>", "Online Interview scheduled | A Candidate | Some Role", &["INBOX"], true));
        assert!(matches!(v, Verdict::Drop { sensitive: true, .. }), "{v:?}");
    }

    #[test]
    fn your_own_reports_are_dropped() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let v = r.classify(&mail("me@example.com", "Weekly numbers", &["SENT", "INBOX"], true));
        assert!(kept(&v).is_none());
    }

    #[test]
    fn colleague_domain_comes_from_your_own_address() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let ask = |from: &str| r.classify(&mail(from, "Can you look at this?", &["INBOX"], true));
        assert_eq!(kept(&ask("A Colleague <a@example.com>")), Some(("reply", false)));
        assert!(kept(&ask("Stranger <s@elsewhere.org>")).is_none());
        let nobody = Rules::parse(DEFAULT_RULES, &[]).unwrap();
        assert!(kept(&nobody.classify(&mail("A Colleague <a@example.com>", "Hi", &["INBOX"], true))).is_none());
    }

    #[test]
    fn every_review_request_is_kept() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let raw = Raw { source: "github".into(), from: "someone".into(), subject: "fix: a thing".into(), ..Default::default() };
        assert_eq!(kept(&r.classify(&raw)), Some(("review", false)));
    }

    #[test]
    fn stale_gates_and_stale_review_requests_age_out() {
        let r = Rules::parse(DEFAULT_RULES, &me()).unwrap();
        let mut gate = mail("Releases <releases@notifications.example.com>", "[Data] model.db 20261211.r21 ready to promote", &["INBOX"], true);
        gate.age_days = 3;
        assert!(kept(&r.classify(&gate)).is_none());
        let mut pr = Raw { source: "github".into(), from: "someone".into(), subject: "fix: a thing".into(), ..Default::default() };
        pr.age_days = 14;
        assert!(kept(&r.classify(&pr)).is_some());
        pr.age_days = 15;
        assert!(kept(&r.classify(&pr)).is_none());
    }

    #[test]
    fn bad_rules_say_which_rule() {
        let err = Rules::parse("[[rule]]\nname = \"x\"\nfrom = \"(\"\naction = \"drop\"\n", &[]).err().unwrap();
        assert!(format!("{err:#}").contains("rule \"x\""));
    }
}
