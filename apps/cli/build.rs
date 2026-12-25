//! Puts the commit a release was built from into `tc --version`, such as
//! `tc 1.0.0 (098ba58)`, so two builds of the one version 1.0.0 can be told
//! apart. GitHub Actions names the commit in `GITHUB_SHA`; a build anywhere
//! else shows the version alone.

use std::io::Write;

fn main() -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "cargo::rerun-if-env-changed=GITHUB_SHA")?;
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let commit: String = std::env::var("GITHUB_SHA")
        .unwrap_or_default()
        .trim()
        .chars()
        .take(7)
        .collect();
    let text = if commit.len() == 7 && commit.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("{version} ({commit})")
    } else {
        version
    };
    writeln!(out, "cargo::rustc-env=TC_VERSION_TEXT={text}")
}
