//! Shell tab-completion: generate and install into standard locations.

use anyhow::{anyhow, bail, Context, Result};
use clap::Command;
use clap_complete::{generate, Shell};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command as ProcCommand;

const BIN_NAME: &str = "blockperf";

/// Generate completion script for `shell` into `out`.
pub fn generate_to(mut cmd: Command, shell: Shell, out: &mut dyn Write) {
    generate(shell, &mut cmd, BIN_NAME, out);
}

/// Install completion into a standard directory, or print to stdout when `to_stdout` is set.
pub fn run_completions(cmd: Command, shell: Shell, to_stdout: bool) -> Result<()> {
    let mut buf = Vec::new();
    generate_to(cmd, shell, &mut buf);
    let body = String::from_utf8(buf).context("completion script is not UTF-8")?;

    if to_stdout {
        io::stdout().write_all(body.as_bytes())?;
        return Ok(());
    }

    let paths = install_candidates(shell)?;
    let mut errors = Vec::new();
    for path in &paths {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match write_atomic(path, &body) {
            Ok(()) => {
                println!(
                    "Installed {shell:?} completion to {}.\n\
                     Open a new shell, or: source {}",
                    path.display(),
                    path.display()
                );
                return Ok(());
            }
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }

    eprintln!("Could not install completion file:");
    for e in &errors {
        eprintln!("  {e}");
    }
    bail!(
        "try `sudo blockperf completions {:?}` for a system path, \
         or `blockperf completions {:?} --stdout` to print the script",
        shell,
        shell
    );
}

/// Init helper: ask the installed binary for bash completion (`--stdout`) and write it.
pub fn install_bash_from_bin(bin: &Path) -> Result<PathBuf> {
    let out = ProcCommand::new(bin)
        .args(["completions", "bash", "--stdout"])
        .output()
        .with_context(|| format!("run {} completions bash --stdout", bin.display()))?;
    if !out.status.success() {
        bail!(
            "completions generation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let body = String::from_utf8_lossy(&out.stdout);
    if body.trim().is_empty() {
        bail!("completions --stdout produced an empty script");
    }
    let paths = install_candidates(Shell::Bash)?;
    let mut last_err = None;
    for path in &paths {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match write_atomic(path, &body) {
            Ok(()) => return Ok(path.clone()),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("no completion install path available")))
}

fn install_candidates(shell: Shell) -> Result<Vec<PathBuf>> {
    let home = effective_home();
    let mut paths = Vec::new();
    match shell {
        Shell::Bash => {
            paths.push(PathBuf::from("/etc/bash_completion.d/blockperf"));
            if let Some(h) = &home {
                paths.push(h.join(".local/share/bash-completion/completions/blockperf"));
            }
        }
        Shell::Zsh => {
            paths.push(PathBuf::from(
                "/usr/local/share/zsh/site-functions/_blockperf",
            ));
            paths.push(PathBuf::from("/usr/share/zsh/site-functions/_blockperf"));
            if let Some(h) = &home {
                paths.push(h.join(".zsh/completions/_blockperf"));
            }
        }
        Shell::Fish => {
            paths.push(PathBuf::from(
                "/usr/share/fish/vendor_completions.d/blockperf.fish",
            ));
            if let Some(h) = &home {
                paths.push(h.join(".config/fish/completions/blockperf.fish"));
            }
        }
        other => {
            bail!(
                "{other:?} has no default install path; use \
                 `blockperf completions {other:?} --stdout > …`"
            );
        }
    }
    Ok(paths)
}

fn effective_home() -> Option<PathBuf> {
    // Prefer the invoking user when run via sudo, so we do not write into /root.
    if let Ok(sudo_user) = env::var("SUDO_USER") {
        let sudo_user = sudo_user.trim();
        if !sudo_user.is_empty() && sudo_user != "root" {
            if let Some(p) = home_for_user(sudo_user) {
                return Some(p);
            }
        }
    }
    env::var_os("HOME").map(PathBuf::from)
}

fn home_for_user(user: &str) -> Option<PathBuf> {
    let out = ProcCommand::new("getent")
        .args(["passwd", user])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    // name:x:uid:gid:gecos:home:shell
    let home = line.trim().split(':').nth(5)?;
    if home.is_empty() {
        None
    } else {
        Some(PathBuf::from(home))
    }
}

fn write_atomic(path: &Path, body: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body).with_context(|| format!("write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("rename onto {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser, Subcommand};

    #[derive(Parser)]
    #[command(name = "blockperf")]
    struct DummyCli {
        #[command(subcommand)]
        command: DummyCmd,
    }

    #[derive(Subcommand)]
    enum DummyCmd {
        Doctor,
        Init,
    }

    #[test]
    fn bash_candidates_include_system_path() {
        let paths = install_candidates(Shell::Bash).unwrap();
        assert!(paths
            .iter()
            .any(|p| p.ends_with("bash_completion.d/blockperf")));
    }

    #[test]
    fn generate_bash_looks_like_completion() {
        let mut buf = Vec::new();
        generate_to(DummyCli::command(), Shell::Bash, &mut buf);
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("blockperf"));
        assert!(!s.is_empty());
    }
}
