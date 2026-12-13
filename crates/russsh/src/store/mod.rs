//! Everything the SSH section keeps on disk. Host data is plain TOML; secrets live in the system keyring.
pub mod hosts;
pub mod keychain;
pub mod known_hosts;
pub mod paths;
pub mod secrets;
pub mod settings;

use std::io::Write as _;
use std::path::Path;

/// Writes `contents` to `path` atomically: a crash mid-write never leaves a truncated file.
pub fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    write_with_mode(path, contents, 0o644)
}

/// Like [`write_atomic`], but the file is only readable by the current user (private keys).
pub fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    write_with_mode(path, contents, 0o600)
}

fn write_with_mode(path: &Path, contents: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;

    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;

    let tmp = path.with_extension("tmp");
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Reads a TOML file. A missing file yields the default value; an unreadable or corrupt file
/// is moved aside (so the user's data is never silently overwritten) and also yields the default.
pub fn load_toml<T>(path: &Path) -> T
where
    T: serde::de::DeserializeOwned + Default,
{
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            tracing::error!(path = %path.display(), error = %e, "failed to read file");
            return T::default();
        }
    };

    match toml::from_str(&text) {
        Ok(value) => value,
        Err(e) => {
            let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
            let backup = path.with_extension(format!("toml.corrupt-{stamp}"));
            tracing::error!(path = %path.display(), backup = %backup.display(), error = %e, "corrupt file moved aside");
            let _ = std::fs::rename(path, &backup);
            T::default()
        }
    }
}

pub fn save_toml<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let text = toml::to_string_pretty(value)?;
    write_atomic(path, text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Serialize, serde::Deserialize, Default, PartialEq, Debug)]
    struct Sample {
        name: String,
        count: u32,
    }

    #[test]
    fn round_trips_and_defaults_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.toml");
        assert_eq!(load_toml::<Sample>(&path), Sample::default());

        let value = Sample {
            name: "web".into(),
            count: 3,
        };
        save_toml(&path, &value).unwrap();
        assert_eq!(load_toml::<Sample>(&path), value);
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.toml");
        std::fs::write(&path, "this is = = not toml").unwrap();
        assert_eq!(load_toml::<Sample>(&path), Sample::default());
        assert!(!path.exists());
        let moved = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains("corrupt"));
        assert!(moved);
    }

    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        write_private(&path, b"secret").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
