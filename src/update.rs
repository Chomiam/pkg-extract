//! Vérification des nouvelles versions publiées sur GitHub Releases.
//!
//! Le dépôt est fixé à la compilation par la variable `PKGX_REPO` (« owner/repo »,
//! renseignée automatiquement par la GitHub Action), sinon par [`DEFAULT_REPO`].
//! Aucune donnée personnelle n'est envoyée : une simple requête GET anonyme.

use std::time::Duration;

use anyhow::{Context, Result};

/// Dépôt utilisé pour les builds locaux (sans `PKGX_REPO`). Vide = pas de vérification.
pub const DEFAULT_REPO: &str = "Chomiam/pkg-extract";

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn repo() -> Option<&'static str> {
    let r = option_env!("PKGX_REPO").unwrap_or(DEFAULT_REPO);
    (r.contains('/') && !r.is_empty()).then_some(r)
}

#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub url: String,
}

/// « v1.2.3 » → (1, 2, 3) ; les suffixes (-beta…) sont ignorés.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let core = s.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>());
    let major = it.next()?.ok()?;
    let minor = it.next().unwrap_or(Ok(0)).ok()?;
    let patch = it.next().unwrap_or(Ok(0)).ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Renvoie la dernière release si elle est plus récente que la version en cours.
pub fn check() -> Result<Option<Release>> {
    let Some(repo) = repo() else { return Ok(None) };
    if std::env::var_os("PKGX_NO_UPDATE_CHECK").is_some() {
        return Ok(None);
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = ureq::get(&url)
        .set("User-Agent", concat!("pkg-extract/", env!("CARGO_PKG_VERSION")))
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(8))
        .call()
        .context("requête GitHub")?
        .into_string()?;
    let json: serde_json::Value = serde_json::from_str(&body).context("réponse GitHub invalide")?;
    let tag = json["tag_name"].as_str().unwrap_or_default().to_string();
    let url = json["html_url"].as_str().unwrap_or_default().to_string();
    if tag.is_empty() || !is_newer(&tag, CURRENT_VERSION) {
        return Ok(None);
    }
    Ok(Some(Release { tag, url }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.4"), Some((0, 4, 0)));
        assert_eq!(parse_version("v2.0.0-beta.1"), Some((2, 0, 0)));
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.0"));
    }
}
