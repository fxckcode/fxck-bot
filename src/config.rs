//! Settings saved on this machine, so a local install needs no environment variables.
//!
//! An environment variable always wins over the file.

use std::collections::BTreeMap;
use std::env::VarError;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

/// Where the file lives. `None` when the user has no home folder to keep it in.
pub fn path(env: impl Fn(&str) -> Result<String, VarError>) -> Option<PathBuf> {
    let get = |name| env(name).ok().filter(|v| !v.trim().is_empty());
    if let Some(path) = get("FXCKBOT_CONFIG") {
        return Some(path.into());
    }
    let folder = if cfg!(windows) {
        PathBuf::from(get("APPDATA")?)
    } else {
        match get("XDG_CONFIG_HOME") {
            Some(folder) => folder.into(),
            None => PathBuf::from(get("HOME")?).join(".config"),
        }
    };
    Some(folder.join("fxck-bot").join("config.json"))
}

#[derive(Default)]
pub struct Saved(BTreeMap<String, String>);

impl Saved {
    /// A missing file is an empty one.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        // The parser's message could quote a secret, so it is left out.
        serde_json::from_str(&text)
            .ok()
            .map(Self)
            .with_context(|| format!("{} is not a valid settings file", path.display()))
    }

    /// Reads `name` from the environment, then from the file.
    pub fn get(
        &self,
        env: impl Fn(&str) -> Result<String, VarError>,
        name: &str,
    ) -> Result<String, VarError> {
        match env(name) {
            Err(VarError::NotPresent) => self.0.get(name).cloned().ok_or(VarError::NotPresent),
            found => found,
        }
    }
}

/// Writes a file that only its owner can read, replacing any earlier one at once.
///
/// On Windows the user's `AppData` folder already keeps other users out.
pub fn write_private(path: &Path, content: &[u8]) -> Result<()> {
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    // A temporary file is created readable by its owner only.
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist(path)
        .with_context(|| format!("saving {}", path.display()))?;
    Ok(())
}

pub fn save(path: &Path, values: &BTreeMap<String, String>) -> Result<()> {
    write_private(path, &serde_json::to_vec_pretty(values)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Result<String, VarError> {
        Err(VarError::NotPresent)
    }

    #[test]
    fn the_environment_wins_over_the_saved_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("config.json");
        assert_eq!(
            Saved::load(&path).unwrap().get(no_env, "A"),
            Err(VarError::NotPresent)
        );
        save(&path, &BTreeMap::from([("A".into(), "saved".into())])).unwrap();
        let saved = Saved::load(&path).unwrap();
        assert_eq!(saved.get(no_env, "A").unwrap(), "saved");
        assert_eq!(saved.get(|_| Ok("env".into()), "A").unwrap(), "env");
    }

    #[test]
    fn a_broken_file_is_reported_without_its_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"KEY": "sk-secret""#).unwrap();
        let err = Saved::load(&path).err().unwrap();
        assert!(!format!("{err:#}").contains("sk-secret"));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_read_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        save(&path, &BTreeMap::new()).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }

    #[test]
    fn the_path_can_be_chosen() {
        let chosen = path(|name| match name {
            "FXCKBOT_CONFIG" => Ok("here.json".into()),
            _ => Err(VarError::NotPresent),
        });
        assert_eq!(chosen, Some("here.json".into()));
    }
}
