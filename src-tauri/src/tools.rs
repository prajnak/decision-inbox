//! Finding and running the CLIs the collectors lean on.
//!
//! An app launched from Finder gets launchd's bare PATH, not the shell's, so
//! `gog` and `gh` are resolved to absolute paths: first by asking the login
//! shell, then by looking in the usual install directories.

use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn usual_dirs() -> Vec<PathBuf> {
    let h = home();
    vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        h.join(".local/bin"),
        h.join("go/bin"),
        h.join(".cargo/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ]
}

fn from_login_shell(name: &str) -> Option<PathBuf> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let out = Command::new(shell).args(["-l", "-c", &format!("command -v {name}")]).output().ok()?;
    let line = String::from_utf8_lossy(&out.stdout).lines().last()?.trim().to_string();
    let p = PathBuf::from(line);
    (p.is_absolute() && p.is_file()).then_some(p)
}

pub fn resolve(name: &str) -> Option<PathBuf> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
    cache
        .entry(name.to_string())
        .or_insert_with(|| {
            from_login_shell(name).or_else(|| usual_dirs().into_iter().map(|d| d.join(name)).find(|p| p.is_file()))
        })
        .clone()
}

fn child_path(tool: &Path) -> String {
    let mut dirs: Vec<PathBuf> = tool.parent().map(|p| vec![p.to_path_buf()]).unwrap_or_default();
    dirs.extend(usual_dirs());
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    std::env::join_paths(dirs).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Run a CLI and return its stdout. A missing tool or a non-zero exit becomes
/// an error that names the tool and carries its stderr.
pub fn run(name: &str, args: &[&str]) -> Result<String> {
    let Some(tool) = resolve(name) else {
        bail!("`{name}` was not found. Install it, or make sure your login shell can see it.");
    };
    let out = Command::new(&tool)
        .args(args)
        .env("PATH", child_path(&tool))
        .output()
        .with_context(|| format!("could not start {}", tool.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        let first = err.lines().next().unwrap_or("no error output");
        bail!("`{name}` failed: {first}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
