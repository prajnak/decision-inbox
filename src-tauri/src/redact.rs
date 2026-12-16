//! Nothing secret-shaped reaches the store. Every string an item carries goes
//! through `redact` before it is written, whatever source it came from.

use regex::{Captures, Regex};
use std::sync::OnceLock;

const MARK: &str = "[redacted]";

fn url_param() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)([?&](?:sk|token|access_token|id_token|key|api_key|apikey|sig|signature|secret|password|code|atlOrigin)=)[^&#\s>|)\]]+",
        )
        .unwrap()
    })
}

fn known_prefix() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"\b(?:xox[a-z]-[A-Za-z0-9-]{10,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]+)",
        )
        .unwrap()
    })
}

fn long_token() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"[A-Za-z0-9_-]{32,}").unwrap())
}

/// A long run that mixes upper case, lower case and digits is treated as a
/// credential. Lower-case hex (commit shas, Gmail ids, sha256 sums) has no
/// upper case, so it survives.
fn looks_like_secret(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_uppercase())
        && s.chars().any(|c| c.is_ascii_lowercase())
        && s.chars().any(|c| c.is_ascii_digit())
}

pub fn redact(input: &str) -> String {
    let s = url_param().replace_all(input, |c: &Captures| format!("{}{}", &c[1], MARK));
    let s = known_prefix().replace_all(&s, MARK);
    long_token()
        .replace_all(&s, |c: &Captures| {
            if looks_like_secret(&c[0]) {
                MARK.to_string()
            } else {
                c[0].to_string()
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_share_keys_from_urls() {
        let out = redact("see https://claude.ai/artifact/QXQ5oBSm2UWMJsQWsitAFW?sk=AbCdEf123456-xyz does this work?");
        assert!(out.contains("https://claude.ai/artifact/QXQ5oBSm2UWMJsQWsitAFW?sk=[redacted]"));
        assert!(!out.contains("AbCdEf123456"));
        assert!(out.ends_with("does this work?"));
    }

    #[test]
    fn strips_a_bare_mixed_case_token() {
        // Synthetic, shaped like a pasted access code after a label.
        let out = redact("hackathon / aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6kM9n");
        assert_eq!(out, "hackathon / [redacted]");
    }

    #[test]
    fn strips_known_token_prefixes() {
        assert_eq!(redact("xoxp-1234567890-abcdefghij"), MARK);
        assert_eq!(redact("ghp_abcdefghijklmnopqrstuvwxyz0123"), MARK);
    }

    #[test]
    fn keeps_ids_and_hashes() {
        let keep = [
            "https://mail.google.com/mail/u/0/#inbox/1a278f57c7f69d37",
            "https://example.slack.com/archives/C0123456789/p1797278930247899",
            "https://github.com/example-org/api/pull/12",
            "Plan sha256 9e6b16b7aa11bb22cc33dd44ee55ff6600112233445566778899aabbccdd59f2",
        ];
        for k in keep {
            assert_eq!(redact(k), k);
        }
    }

    #[test]
    fn strips_jira_tracking_param() {
        let out = redact("https://x.atlassian.net/browse/PROJ-103?atlOrigin=eyJpIjoiNmFjMjVjY2M3NTk5&sourceType=assign");
        assert_eq!(out, "https://x.atlassian.net/browse/PROJ-103?atlOrigin=[redacted]&sourceType=assign");
    }
}
