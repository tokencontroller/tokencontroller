//! One spelling of a repository for every route: `owner/name`, lowercased,
//! such as `kestrel/storefront`. `tc` reads it from a remote URL, telemetry
//! from an attribute, a token entry from its sender, and rules match the
//! same text whichever route a message came by.

/// The repository in a remote URL or a name: its last two path parts,
/// lowercased, such as `kestrel/storefront` for
/// `git@github.com:Kestrel/Storefront.git`,
/// `https://github.com/kestrel/storefront`, `github.com/kestrel/storefront`
/// or `kestrel/storefront`. Azure `DevOps`' `_git` part is skipped; a query,
/// a fragment, a trailing slash and `.git` are dropped. `None` without two
/// path parts.
#[must_use]
pub fn name(raw: &str) -> Option<String> {
    let text = raw.trim().to_lowercase();
    let text = text.split(['?', '#']).next().unwrap_or_default();
    let path = match text.split_once("://") {
        // The host, with any user and port, is the part before the path.
        Some((_, rest)) => rest.split_once('/').map(|(_, path)| path)?,
        // scp-like: git@host:owner/name
        None => text.split_once(':').map_or(text, |(_, path)| path),
    };
    let parts: Vec<&str> = path
        .split('/')
        .map(|part| part.strip_suffix(".git").unwrap_or(part))
        .filter(|part| !part.is_empty() && *part != "_git")
        .collect();
    match parts.as_slice() {
        [.., owner, repository] => Some(format!("{owner}/{repository}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spelling_gives_owner_and_name() {
        for (raw, expected) in [
            (
                "git@github.com:kestrel/storefront.git",
                "kestrel/storefront",
            ),
            (
                "git@github.com:Kestrel/Storefront.git",
                "kestrel/storefront",
            ),
            (
                "https://github.com/kestrel/storefront",
                "kestrel/storefront",
            ),
            (
                "https://github.com/kestrel/storefront.git/",
                "kestrel/storefront",
            ),
            (
                "ssh://git@github.com/kestrel/storefront.git",
                "kestrel/storefront",
            ),
            (
                "https://token:x@github.com/kestrel/storefront.git?ref=main#readme",
                "kestrel/storefront",
            ),
            (
                "ssh://git@gitlab.example.com:2222/platform/web/api.git",
                "web/api",
            ),
            (
                "https://dev.azure.com/kestrel/web/_git/storefront",
                "web/storefront",
            ),
            ("git@gitlab.com:group/sub/app.git", "sub/app"),
            ("github.com/kestrel/storefront", "kestrel/storefront"),
            ("  kestrel/storefront  ", "kestrel/storefront"),
            ("kestrel/storefront", "kestrel/storefront"),
        ] {
            assert_eq!(name(raw).as_deref(), Some(expected), "{raw}");
        }
    }

    #[test]
    fn one_part_is_no_repository() {
        for raw in [
            "",
            "lonely",
            "https://github.com/",
            "https://github.com",
            "https://github.com/kestrel",
            "git@github.com:kestrel",
            "https://github.com/.git/",
            "kestrel/_git",
        ] {
            assert_eq!(name(raw), None, "{raw}");
        }
    }
}
