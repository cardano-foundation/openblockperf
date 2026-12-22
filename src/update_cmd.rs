//! `blockperf update` — shared upgrade path.

use crate::app::CLIENT_VERSION;
use crate::install_paths::{
    verify_sha256sums, BinaryProvenance, InstallLayout, InstallProvenance, UpdateLock,
    DEFAULT_SERVICE_NAME,
};
use crate::release_check::{
    check_github_releases, resolve_archive_name, ParsedVersion, GITHUB_REPO,
};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const STALE_LOCK: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone)]
pub struct UpdateOptions {
    pub install_dir: PathBuf,
    pub check_only: bool,
    pub yes: bool,
    pub version: Option<String>,
    pub local_artifact_dir: Option<PathBuf>,
    pub allow_replace_local: bool,
    /// Allow selecting / installing a `-beta` / prerelease tag.
    pub allow_beta: bool,
    pub github_repo: String,
    /// Skip `blockperf version` smoke (unit tests with stub binaries).
    pub skip_version_smoke: bool,
}

impl Default for UpdateOptions {
    fn default() -> Self {
        Self {
            install_dir: PathBuf::from(crate::install_paths::DEFAULT_INSTALL_DIR),
            check_only: false,
            yes: false,
            version: None,
            local_artifact_dir: None,
            allow_replace_local: false,
            allow_beta: false,
            github_repo: GITHUB_REPO.into(),
            skip_version_smoke: false,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    body: Option<String>,
    draft: Option<bool>,
    prerelease: Option<bool>,
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

pub async fn run_update(opts: UpdateOptions) -> Result<()> {
    let layout = InstallLayout::from_install_dir(&opts.install_dir);
    let current = layout.read_provenance()?;
    let running = service_is_active()? && service_belongs_to_layout(&layout);

    if opts.check_only && opts.version.is_none() && opts.local_artifact_dir.is_none() {
        let notice = check_github_releases(&opts.github_repo).await?;
        println!("Running binary version: {CLIENT_VERSION}");
        println!(
            "Installed version (provenance): {}",
            describe_prov(&current)
        );
        println!(
            "Latest stable: {}",
            notice.latest_stable.as_deref().unwrap_or("(none found)")
        );
        if let Some(b) = &notice.latest_beta {
            println!("Latest beta:   {b}");
        }
        if let Some(banner) = notice.banner_lines() {
            println!("{banner}");
        } else {
            println!("check-only: already on newest known stable (or none newer)");
        }
        return Ok(());
    }

    let candidate = if let Some(dir) = &opts.local_artifact_dir {
        resolve_local_candidate(dir)?
    } else {
        resolve_github_candidate(&opts).await?
    };

    println!(
        "Installed version (provenance): {}",
        describe_prov(&current)
    );
    println!("Running binary version: {CLIENT_VERSION}");
    println!(
        "Candidate: {} ({})",
        candidate.version,
        if candidate.from_local {
            "local artifact"
        } else {
            "official-release"
        }
    );
    if let Some(notes) = &candidate.release_notes {
        if !opts.yes && !opts.check_only {
            println!("--- release notes ---");
            println!("{notes}");
            println!("--- end notes ---");
        }
    }

    if opts.check_only {
        println!("check-only: no changes applied");
        return Ok(());
    }

    if let Some(prov) = &current {
        if matches!(
            prov.source,
            BinaryProvenance::LocalBuild | BinaryProvenance::External
        ) && !candidate.from_local
            && !opts.allow_replace_local
        {
            bail!(
                "installed binary is {:?}; pass --allow-replace-local to install an official release",
                prov.source
            );
        }
    }

    let interactive = !opts.yes && crate::config_migrate::stdin_is_tty();
    if !opts.yes && !interactive {
        bail!("refusing to update without --yes (non-interactive confirmation)");
    }
    if interactive && !confirm_update()? {
        bail!("update aborted");
    }

    let _lock = UpdateLock::acquire(&layout, STALE_LOCK)?;

    // Stage download/verify before touching the install.
    let stage = layout.install_dir.join(".update-stage");
    if stage.exists() {
        fs::remove_dir_all(&stage)?;
    }
    fs::create_dir_all(&stage)?;
    let staged_bin = stage_binary(&candidate, &stage)?;

    if !opts.skip_version_smoke {
        let ver_out = Command::new(&staged_bin)
            .arg("version")
            .output()
            .context("run staged blockperf version")?;
        if !ver_out.status.success() {
            bail!("staged binary failed `blockperf version`");
        }
    }

    fs::create_dir_all(&layout.bin_dir)?;
    if layout.bin_path.is_file() {
        fs::copy(&layout.bin_path, &layout.prev_bin_path)
            .context("retain previous binary as blockperf.prev")?;
    }

    let tmp_bin = layout.bin_path.with_extension("new");
    fs::copy(&staged_bin, &tmp_bin)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&tmp_bin)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&tmp_bin, perms)?;
    }
    fs::rename(&tmp_bin, &layout.bin_path).context("atomic replace of blockperf")?;

    let provenance = InstallProvenance {
        source: if candidate.from_local {
            BinaryProvenance::LocalBuild
        } else {
            BinaryProvenance::OfficialRelease
        },
        version: candidate.version.clone(),
        tag: candidate.tag.clone(),
        recorded_at: Some(chrono::Utc::now().to_rfc3339()),
    };
    layout.write_provenance(&provenance)?;

    let _ = fs::remove_dir_all(&stage);

    if running {
        restart_and_verify(&layout)?;
    }

    migrate_config_after_update(&layout, interactive);

    maybe_rerun_host_bench(&layout);

    println!("update complete → {}", layout.bin_path.display());
    Ok(())
}

fn confirm_update() -> Result<bool> {
    print!("Apply this update and fill any missing config defaults? [Y/n] ");
    use std::io::{self, Write};
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let t = line.trim().to_ascii_lowercase();
    if t.is_empty() {
        return Ok(true);
    }
    Ok(matches!(t.as_str(), "y" | "yes"))
}

/// Fill keys an older config never stored. Interactive asks; --yes writes defaults.
fn migrate_config_after_update(layout: &InstallLayout, interactive: bool) {
    if !layout.config_file.is_file() {
        return;
    }
    let result = if interactive {
        crate::config_migrate::prompt_missing_keys(&layout.config_file)
    } else {
        crate::config_migrate::apply_missing_defaults(&layout.config_file)
    };
    match result {
        Ok(audit) if !audit.is_empty() && !interactive => audit.print_applied(),
        Ok(_) => {}
        Err(e) => eprintln!("config migrate after update failed: {e}"),
    }
}

/// Re-run the bench with the newly installed binary when the operator consented.
fn maybe_rerun_host_bench(layout: &InstallLayout) {
    if !layout.config_file.is_file() {
        return;
    }
    let mut settings = crate::config::AppSettings::default();
    if crate::config::apply_config_file(&mut settings, &layout.config_file).is_err() {
        return;
    }
    if !settings.features.host_bench {
        return;
    }
    println!("re-running host bench with the updated binary...");
    let status = Command::new(&layout.bin_path)
        .args([
            "--config",
            &layout.config_file.display().to_string(),
            "host-bench",
            "--install-dir",
            &layout.install_dir.display().to_string(),
        ])
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!(
                "host bench after update exited {s}; samples continue. Sidecar kept for retry."
            );
        }
        Err(e) => {
            eprintln!("host bench after update failed to start: {e}");
        }
    }
}

struct Candidate {
    version: String,
    tag: Option<String>,
    from_local: bool,
    release_notes: Option<String>,
    archive_path: Option<PathBuf>,
    binary_path: Option<PathBuf>,
}

fn describe_prov(p: &Option<InstallProvenance>) -> String {
    match p {
        None => "unknown (no provenance file)".into(),
        Some(p) => format!("{} {}", p.source.as_str(), p.version),
    }
}

fn resolve_local_candidate(dir: &Path) -> Result<Candidate> {
    let mut archive = None;
    let mut binary = None;
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".tar.gz") && name.starts_with("blockperf") {
            archive = Some(entry.path());
        }
        if name == "blockperf" || name == "blockperf.exe" {
            binary = Some(entry.path());
        }
    }
    if let Some(a) = &archive {
        verify_sha256sums(dir, a.file_name().unwrap().to_str().unwrap())?;
    }
    let version = CLIENT_VERSION.to_string();
    Ok(Candidate {
        version,
        tag: None,
        from_local: true,
        release_notes: None,
        archive_path: archive,
        binary_path: binary,
    })
}

async fn resolve_github_candidate(opts: &UpdateOptions) -> Result<Candidate> {
    let client = reqwest::Client::builder()
        .user_agent(format!("openblockperf/{CLIENT_VERSION}"))
        .build()?;

    let (tag, release) = if let Some(v) = &opts.version {
        let tag = if v.starts_with('v') {
            v.clone()
        } else {
            format!("v{v}")
        };
        let parsed =
            ParsedVersion::parse(&tag).ok_or_else(|| anyhow!("invalid version/tag {tag}"))?;
        if !parsed.is_stable() && !opts.allow_beta {
            bail!("refusing beta/pre-release {tag}; pass --allow-beta to install it");
        }
        let url = format!(
            "https://api.github.com/repos/{}/releases/tags/{}",
            opts.github_repo, tag
        );
        let release: GhRelease = client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .with_context(|| format!("fetch release metadata from {url}"))?;
        (tag, release)
    } else {
        // Prefer GitHub "latest" (stable). With --allow-beta, pick newest
        // including prereleases via the releases list.
        if opts.allow_beta {
            let notice = check_github_releases(&opts.github_repo).await?;
            let ver = notice
                .latest_beta
                .or(notice.latest_stable)
                .ok_or_else(|| anyhow!("no GitHub releases found"))?;
            let tag = format!("v{ver}");
            let url = format!(
                "https://api.github.com/repos/{}/releases/tags/{}",
                opts.github_repo, tag
            );
            let release: GhRelease = client
                .get(&url)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
                .with_context(|| format!("fetch release metadata from {url}"))?;
            (tag, release)
        } else {
            let url = format!(
                "https://api.github.com/repos/{}/releases/latest",
                opts.github_repo
            );
            let release: GhRelease = client
                .get(&url)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
                .with_context(|| format!("fetch release metadata from {url}"))?;
            let tag = release.tag_name.clone();
            let parsed = ParsedVersion::parse(&tag)
                .ok_or_else(|| anyhow!("unrecognized latest tag {tag}"))?;
            if !parsed.is_stable() {
                bail!("latest release {tag} is not stable; pass --allow-beta or --version");
            }
            (tag, release)
        }
    };

    if release.draft.unwrap_or(false) {
        bail!("refusing draft release {tag}");
    }
    if release.prerelease.unwrap_or(false) && !opts.allow_beta {
        bail!("refusing prerelease {tag}; pass --allow-beta");
    }

    let names: Vec<String> = release.assets.iter().map(|a| a.name.clone()).collect();
    let archive_name = resolve_archive_name(&tag, &names)?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == archive_name)
        .ok_or_else(|| anyhow!("release {tag} has no asset {archive_name}"))?;
    let sums = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS")
        .ok_or_else(|| anyhow!("release {tag} has no SHA256SUMS"))?;

    let stage = opts.install_dir.join(".update-download");
    if stage.exists() {
        fs::remove_dir_all(&stage)?;
    }
    fs::create_dir_all(&stage)?;

    download(
        &client,
        &asset.browser_download_url,
        &stage.join(&archive_name),
    )
    .await?;
    download(
        &client,
        &sums.browser_download_url,
        &stage.join("SHA256SUMS"),
    )
    .await?;
    verify_sha256sums(&stage, &archive_name)?;

    let version = tag.trim_start_matches('v').to_string();
    Ok(Candidate {
        version,
        tag: Some(tag),
        from_local: false,
        release_notes: release.body,
        archive_path: Some(stage.join(archive_name)),
        binary_path: None,
    })
}

fn stage_binary(candidate: &Candidate, stage: &Path) -> Result<PathBuf> {
    if let Some(bin) = &candidate.binary_path {
        let dest = stage.join("blockperf");
        fs::copy(bin, &dest)?;
        return Ok(dest);
    }
    let archive = candidate
        .archive_path
        .as_ref()
        .ok_or_else(|| anyhow!("candidate has neither archive nor binary"))?;
    let status = Command::new("tar")
        .args(["-xzf"])
        .arg(archive)
        .current_dir(stage)
        .status()
        .context("extract archive with tar")?;
    if !status.success() {
        bail!("tar extract failed for {}", archive.display());
    }
    // Release tarballs nest: blockperf-vX.Y.Z-<triple>/blockperf
    find_named_file(stage, "blockperf").ok_or_else(|| {
        anyhow!(
            "archive did not contain blockperf binary (searched under {})",
            stage.display()
        )
    })
}

/// Depth-first search for a regular file with the given basename (installer uses `find -name`).
fn find_named_file(root: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = path.file_name().and_then(|s| s.to_str());
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() && file_name == Some(name) {
                return Some(path);
            }
        }
    }
    None
}

async fn download(client: &reqwest::Client, url: &str, dest: &Path) -> Result<()> {
    let bytes = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    fs::write(dest, &bytes).with_context(|| format!("write {}", dest.display()))?;
    Ok(())
}

fn service_is_active() -> Result<bool> {
    let out = Command::new("systemctl")
        .args(["is-active", "--quiet", "openblockperf.service"])
        .status();
    match out {
        Ok(s) => Ok(s.success()),
        Err(_) => Ok(false),
    }
}

/// True when the live unit is this install (WorkingDirectory or ExecStart).
/// Temp-dir update tests must not restart a host collector.
fn service_belongs_to_layout(layout: &InstallLayout) -> bool {
    let out = Command::new("systemctl")
        .args([
            "show",
            DEFAULT_SERVICE_NAME,
            "-p",
            "WorkingDirectory",
            "-p",
            "ExecStart",
            "--no-pager",
        ])
        .output();
    let Ok(out) = out else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let install = layout.install_dir.display().to_string();
    let bin = layout.bin_path.display().to_string();
    text.contains(&install) || text.contains(&bin)
}

fn restart_and_verify(layout: &InstallLayout) -> Result<()> {
    let _ = Command::new("systemctl").args(["daemon-reload"]).status();
    let status = Command::new("systemctl")
        .args(["restart", "openblockperf.service"])
        .status()
        .context("systemctl restart openblockperf")?;
    if !status.success() {
        restore_prev(layout)?;
        bail!("restart failed; restored previous binary");
    }
    std::thread::sleep(Duration::from_secs(2));
    let active = Command::new("systemctl")
        .args(["is-active", "--quiet", "openblockperf.service"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !active {
        restore_prev(layout)?;
        let _ = Command::new("systemctl")
            .args(["restart", "openblockperf.service"])
            .status();
        bail!("new binary did not stay active; restored previous binary");
    }
    Ok(())
}

fn restore_prev(layout: &InstallLayout) -> Result<()> {
    if layout.prev_bin_path.is_file() {
        fs::copy(&layout.prev_bin_path, &layout.bin_path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install_paths::sha256_file;

    #[tokio::test]
    async fn update_from_local_artifact_with_rollback_file() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("opt");
        let layout = InstallLayout::from_install_dir(&install);
        fs::create_dir_all(&layout.bin_dir).unwrap();
        // Fake "old" binary
        fs::write(&layout.bin_path, b"old-bin").unwrap();
        layout
            .write_provenance(&InstallProvenance {
                source: BinaryProvenance::OfficialRelease,
                version: "0.0.9".into(),
                tag: Some("v0.0.9".into()),
                recorded_at: None,
            })
            .unwrap();

        let arts = dir.path().join("arts");
        fs::create_dir_all(&arts).unwrap();
        let fake = arts.join("blockperf");
        fs::write(&fake, b"new-bin-bytes").unwrap();

        let opts = UpdateOptions {
            install_dir: install.clone(),
            check_only: false,
            yes: true,
            version: None,
            local_artifact_dir: Some(arts),
            allow_replace_local: false,
            allow_beta: false,
            github_repo: GITHUB_REPO.into(),
            skip_version_smoke: true,
        };
        run_update(opts).await.unwrap();
        assert_eq!(fs::read(&layout.bin_path).unwrap(), b"new-bin-bytes");
        assert_eq!(fs::read(&layout.prev_bin_path).unwrap(), b"old-bin");
        let prov = layout.read_provenance().unwrap().unwrap();
        assert_eq!(prov.source, BinaryProvenance::LocalBuild);
        let _ = sha256_file(&layout.bin_path).unwrap();
    }

    #[test]
    fn refuse_replace_local_without_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let layout = InstallLayout::from_install_dir(dir.path());
        layout
            .write_provenance(&InstallProvenance {
                source: BinaryProvenance::LocalBuild,
                version: "0.1.0-dev".into(),
                tag: None,
                recorded_at: None,
            })
            .unwrap();
        assert_eq!(
            layout.read_provenance().unwrap().unwrap().source,
            BinaryProvenance::LocalBuild
        );
    }

    #[test]
    fn stage_binary_finds_nested_release_layout() {
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("stage");
        fs::create_dir_all(&stage).unwrap();

        // Mimic CI layout: blockperf-v3.11.261203-x86_64-unknown-linux-musl/blockperf
        let nested = stage.join("blockperf-v3.11.261203-x86_64-unknown-linux-musl");
        fs::create_dir_all(&nested).unwrap();
        let nested_bin = nested.join("blockperf");
        fs::write(&nested_bin, b"nested-bin").unwrap();
        fs::write(nested.join("LICENSE"), b"license").unwrap();

        // Tar that nesting (as release archives do), then extract into a fresh stage.
        let archive = dir.path().join("release.tar.gz");
        let status = Command::new("tar")
            .args([
                "-czf",
                archive.to_str().unwrap(),
                "-C",
                stage.to_str().unwrap(),
                "blockperf-v3.11.261203-x86_64-unknown-linux-musl",
            ])
            .status()
            .unwrap();
        assert!(status.success());

        let extract = dir.path().join("extract");
        fs::create_dir_all(&extract).unwrap();
        let candidate = Candidate {
            version: "3.11.261203".into(),
            tag: Some("v3.11.261203".into()),
            from_local: false,
            release_notes: None,
            archive_path: Some(archive),
            binary_path: None,
        };
        let found = stage_binary(&candidate, &extract).unwrap();
        assert_eq!(fs::read(&found).unwrap(), b"nested-bin");
        assert_eq!(
            found.file_name().and_then(|s| s.to_str()),
            Some("blockperf")
        );
    }

    #[test]
    fn find_named_file_recursive() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("blockperf"), b"x").unwrap();
        let found = find_named_file(dir.path(), "blockperf").unwrap();
        assert!(found.ends_with("a/b/blockperf"));
        assert!(find_named_file(dir.path(), "missing").is_none());
    }
}
