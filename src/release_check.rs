//! Check GitHub Releases for newer blockperf builds (stable vs beta).

use crate::app::CLIENT_VERSION;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::time::Duration;

pub const GITHUB_REPO: &str = "cardano-foundation/openblockperf";
pub const DEFAULT_CHECK_INTERVAL_SECS: u64 = 6 * 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVersion {
    pub major: u64,
    pub minor: u64,
    /// YYMMDD patch as integer (e.g. 261202).
    pub patch: u64,
    pub pre: Option<String>,
}

impl ParsedVersion {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().trim_start_matches('v');
        let (base, pre) = match s.split_once('-') {
            Some((b, p)) => (b, Some(p.to_string())),
            None => (s, None),
        };
        let mut parts = base.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_stable(&self) -> bool {
        self.pre.is_none()
    }

    pub fn display(&self) -> String {
        match &self.pre {
            None => format!("{}.{}.{}", self.major, self.minor, self.patch),
            Some(p) => format!("{}.{}.{}-{}", self.major, self.minor, self.patch, p),
        }
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (
            self.major,
            self.minor,
            self.patch,
            self.pre.is_some(),
            self.pre.as_deref(),
        )
            .cmp(&(
                other.major,
                other.minor,
                other.patch,
                other.pre.is_some(),
                other.pre.as_deref(),
            ))
    }
}

#[derive(Debug, Clone, Default)]
pub struct UpdateNotice {
    pub current: String,
    pub latest_stable: Option<String>,
    pub latest_beta: Option<String>,
}

impl UpdateNotice {
    pub fn newer_stable_than_current(&self) -> Option<&str> {
        let cur = ParsedVersion::parse(&self.current)?;
        let latest = ParsedVersion::parse(self.latest_stable.as_deref()?)?;
        (latest > cur && latest.is_stable()).then_some(self.latest_stable.as_deref().unwrap())
    }

    /// Loud multi-line banner for CLI stdout / journal.
    pub fn banner_lines(&self) -> Option<String> {
        let newer = self.newer_stable_than_current()?;
        let bar = "#".repeat(72);
        Some(format!(
            "{bar}\n\
             # OpenBlockPerf update available\n\
             #   running:  {}\n\
             #   latest:   {newer} (stable)\n\
             #   apply:    sudo blockperf update --yes\n\
             #   check:    blockperf update --check\n\
             {bar}",
            self.current
        ))
    }
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

/// Query GitHub Releases and pick newest stable / beta tags.
pub async fn check_github_releases(repo: &str) -> Result<UpdateNotice> {
    let client = reqwest::Client::builder()
        .user_agent(format!("openblockperf/{CLIENT_VERSION}"))
        .timeout(Duration::from_secs(8))
        .build()?;
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=30");
    let releases: Vec<GhRelease> = client
        .get(&url)
        .send()
        .await
        .context("github releases request")?
        .error_for_status()
        .context("github releases status")?
        .json()
        .await
        .context("github releases json")?;

    let mut latest_stable: Option<ParsedVersion> = None;
    let mut latest_beta: Option<ParsedVersion> = None;
    for rel in releases {
        if rel.draft {
            continue;
        }
        let Some(parsed) = ParsedVersion::parse(&rel.tag_name) else {
            continue;
        };
        let is_beta = rel.prerelease || !parsed.is_stable();
        if is_beta {
            if latest_beta.as_ref().is_none_or(|b| parsed > *b) {
                latest_beta = Some(parsed);
            }
        } else if latest_stable.as_ref().is_none_or(|s| parsed > *s) {
            latest_stable = Some(parsed);
        }
    }

    Ok(UpdateNotice {
        current: CLIENT_VERSION.to_string(),
        latest_stable: latest_stable.map(|v| v.display()),
        latest_beta: latest_beta.map(|v| v.display()),
    })
}

pub async fn check_default_repo() -> Result<UpdateNotice> {
    check_github_releases(GITHUB_REPO).await
}

/// Print update banner to stdout when a newer stable exists (best-effort).
pub async fn print_cli_update_banner() {
    match check_default_repo().await {
        Ok(notice) => {
            if let Some(banner) = notice.banner_lines() {
                println!("{banner}");
            }
        }
        Err(_) => {
            // Offline / rate-limited: stay quiet on CLI paths.
        }
    }
}

/// Log a prominent update notice for the long-running service.
pub fn log_service_update_banner(notice: &UpdateNotice) {
    if let Some(banner) = notice.banner_lines() {
        for line in banner.lines() {
            tracing::warn!(target: "openblockperf::update", "{line}");
        }
    }
}

pub fn target_triple() -> Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64-unknown-linux-musl"),
        "aarch64" => Ok("aarch64-unknown-linux-musl"),
        other => anyhow::bail!("unsupported arch {other} (need x86_64 or aarch64)"),
    }
}

pub fn archive_name_for_tag(tag: &str) -> Result<String> {
    let tag = if tag.starts_with('v') {
        tag.to_string()
    } else {
        format!("v{tag}")
    };
    Ok(format!("blockperf-{tag}-{}.tar.gz", target_triple()?))
}

/// Prefer `blockperf-<tag>-<triple>.tar.gz`; if absent (legacy beta CI quirk that
/// dropped `-pre` from the asset name), accept `blockperf-<tag-without-pre>-…`
/// or any matching musl archive for this arch in `asset_names`.
pub fn resolve_archive_name(tag: &str, asset_names: &[String]) -> Result<String> {
    let primary = archive_name_for_tag(tag)?;
    if asset_names.iter().any(|n| n == &primary) {
        return Ok(primary);
    }
    let tag = if tag.starts_with('v') {
        tag.to_string()
    } else {
        format!("v{tag}")
    };
    let base = tag.split('-').next().unwrap_or(tag.as_str());
    let alt = format!("blockperf-{base}-{}.tar.gz", target_triple()?);
    if alt != primary && asset_names.iter().any(|n| n == &alt) {
        return Ok(alt);
    }
    let triple = target_triple()?;
    let suffix = format!("-{triple}.tar.gz");
    if let Some(found) = asset_names
        .iter()
        .find(|n| n.starts_with("blockperf-") && n.ends_with(&suffix))
    {
        return Ok(found.clone());
    }
    anyhow::bail!("release {tag} has no asset matching {primary} (or arch fallback)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stable_and_beta() {
        let s = ParsedVersion::parse("v3.11.261202").unwrap();
        assert!(s.is_stable());
        assert_eq!(s.display(), "3.11.261202");
        let b = ParsedVersion::parse("3.12.270315-beta").unwrap();
        assert!(!b.is_stable());
        assert_eq!(b.pre.as_deref(), Some("beta"));
    }

    #[test]
    fn ordering_prefers_newer_patch() {
        let a = ParsedVersion::parse("3.11.261201").unwrap();
        let b = ParsedVersion::parse("3.11.261202").unwrap();
        assert!(b > a);
    }

    #[test]
    fn banner_when_newer() {
        let n = UpdateNotice {
            current: "3.11.261201".into(),
            latest_stable: Some("3.11.261202".into()),
            latest_beta: None,
        };
        let banner = n.banner_lines().unwrap();
        assert!(banner.contains("3.11.261202"));
        assert!(banner.contains("######"));
    }

    #[test]
    fn no_banner_when_current() {
        let n = UpdateNotice {
            current: "3.11.261202".into(),
            latest_stable: Some("3.11.261202".into()),
            latest_beta: None,
        };
        assert!(n.banner_lines().is_none());
    }

    #[test]
    fn resolve_archive_falls_back_when_pre_stripped() {
        let triple = target_triple().unwrap();
        let stripped = format!("blockperf-v3.11.261202-{triple}.tar.gz");
        let names = vec![stripped.clone(), "SHA256SUMS".into()];
        // Primary would be …-beta-…; published asset dropped -beta (CI quirk).
        let got = resolve_archive_name("v3.11.261202-beta", &names).unwrap();
        assert_eq!(got, stripped);
    }
}
