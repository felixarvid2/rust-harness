//! Where things are kept (the XDG directories).

use std::{
    env, fs, io,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const NAME: &str = "loriner";

pub fn home() -> PathBuf {
    env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    // The specification says that relative paths are to be ignored.
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
        .join(NAME)
}

pub fn config() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

pub fn data() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

pub fn cache() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
}

/// As seen from a folder, if it is in there.
pub fn under(path: &Path, folder: &Path) -> String {
    path.strip_prefix(folder).map_or_else(|_| short(path), |p| p.display().to_string())
}

/// "~/src/x" for a folder at home.
pub fn short(path: &Path) -> String {
    match path.strip_prefix(home()) {
        Ok(p) if p.as_os_str().is_empty() => "~".into(),
        Ok(p) => format!("~/{}", p.display()),
        Err(_) => path.display().to_string(),
    }
}

/// "~/src/x" and "~" as a whole path.
pub fn expand(text: &str) -> PathBuf {
    let text = text.trim();
    if text == "~" {
        return home();
    }
    match text.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(text),
    }
}

/// Write a file that only the user can read, whole or not at all.
pub fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let done = file.write_all(content).and_then(|()| file.sync_all()).and_then(|()| fs::rename(&tmp, path));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/keys.json");
        write_private(&path, b"1").unwrap();
        write_private(&path, b"2").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"2");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn home_is_a_tilde() {
        assert_eq!(expand("~/a"), home().join("a"));
        assert_eq!(short(&home().join("a/b")), "~/a/b");
        assert_eq!(short(Path::new("/etc")), "/etc");
    }
}
