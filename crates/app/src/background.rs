//! The background service: standing agents that go on when the window is
//! closed. It is a service of the user's own systemd.

use std::{env, fs, path::PathBuf, process::Command};

use loriner_core::{paths, words::tr};

const NAME: &str = "loriner-agents.service";
const UNIT: &str = include_str!("../data/loriner-agents.service");

fn systemctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("systemctl").arg("--user").args(args).output().map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().into());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(format!("systemctl: {}", why.lines().last().unwrap_or(tr("gick inte", "did not work"))))
}

/// It takes some milliseconds to ask.
pub fn is_on() -> bool {
    systemctl(&["is-enabled", NAME]).is_ok_and(|s| s == "enabled")
}

/// For a program that was not installed as a package.
fn own_unit() -> PathBuf {
    let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    config.unwrap_or_else(|| paths::home().join(".config")).join("systemd/user").join(NAME)
}

/// The unit for where this program lies.
fn unit(program: &str) -> String {
    // Systemd has its own meaning for these.
    let program = program.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    UNIT.replace("ExecStart=/usr/bin/loriner", &format!("ExecStart=\"{program}\""))
}

pub fn set(on: bool) -> Result<(), String> {
    if !on {
        return systemctl(&["disable", "--now", NAME]).map(|_| ());
    }
    let packaged = ["/usr/lib/systemd/user", "/etc/systemd/user"].iter().any(|d| PathBuf::from(d).join(NAME).exists());
    let program = env::current_exe().map_err(|e| e.to_string())?;
    if !packaged || program != *"/usr/bin/loriner" {
        let path = own_unit();
        let write = || {
            fs::create_dir_all(path.parent().expect("a folder"))?;
            fs::write(&path, unit(&program.to_string_lossy()))
        };
        write().map_err(|e: std::io::Error| format!("{}: {e}", path.display()))?;
        systemctl(&["daemon-reload"])?;
    }
    systemctl(&["enable", "--now", NAME]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_finds_the_program() {
        assert!(unit("/opt/my %x/loriner").contains("ExecStart=\"/opt/my %%x/loriner\" agents serve\n"));
    }
}
