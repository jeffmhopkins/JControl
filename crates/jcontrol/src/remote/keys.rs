//! The headless agent's keys in files (ADR-0024 › Keys on a headless machine).
//!
//! A machine that runs `jcontrol mcp --remote` has no desktop keyring, so it keeps its two
//! keys in files: the machine's identity, its TLS client certificate and key, and the agent's
//! own key, one file per agent name. They live in `$JCONTROL_KEY_DIR` when that is set, or in
//! `$XDG_CONFIG_HOME/jcontrol/` (`~/.config/jcontrol/` without it). The folder is made with
//! mode `0700` and each file with `0600`, and nothing is read from a folder or a file that
//! another user could read: [`KeyDir::check`] says which one, and the mode it needs. This is
//! [R-SEC-001](../../../../docs/RULES.md#R-SEC-001)'s one exception.
//!
//! [`KeyDir`] is both stores the rest of the code already takes: `jc-net`'s [`KeyStore`] for
//! the machine identity, and `jc-core`'s [`SecretStore`] for the agent's key, so the agent
//! key is made and loaded by the same `jc_mcp::agent_key` code a PC's `jcontrol mcp` uses.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use jc_core::settings::{SecretStore, SecretStoreError};
use jc_net::identity::{KeyStore, StoreError};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

/// The environment variable that names the key folder.
pub(crate) const KEY_DIR_VAR: &str = "JCONTROL_KEY_DIR";

/// The machine identity's file: every agent on this machine shares it.
pub(crate) const MACHINE_FILE: &str = "machine.key";

/// The mode the key folder needs: only its owner may list or enter it.
const DIR_MODE: u32 = 0o700;

/// The mode each key file needs: only its owner may read or write it.
const FILE_MODE: u32 = 0o600;

/// The permission bits another user's access shows in: group and others.
const OTHERS: u32 = 0o077;

/// Why the key folder can't be used.
#[derive(Debug, thiserror::Error)]
pub(crate) enum KeyDirError {
    /// Neither `JCONTROL_KEY_DIR`, `XDG_CONFIG_HOME` nor `HOME` is set.
    #[error("no folder for the keys: set {KEY_DIR_VAR} to a folder only you can read, or HOME")]
    NoFolder,
    /// A folder or file another user can read or reach.
    #[error(
        "{} is mode {:04o}, which other users can read; it needs mode {:04o} \
         (chmod {:o} {})",
        path.display(),
        mode,
        needs,
        needs,
        path.display()
    )]
    Open {
        /// The folder or file.
        path: PathBuf,
        /// Its permission bits.
        mode: u32,
        /// The mode it needs.
        needs: u32,
    },
    /// A key path that is a link or not a plain file or folder, which could point anywhere.
    #[error("{} isn't a plain {kind}; remove it, or set {KEY_DIR_VAR}", path.display())]
    NotPlain {
        /// The path.
        path: PathBuf,
        /// "file" or "folder".
        kind: &'static str,
    },
    /// The file system refused.
    #[error("{}: {source}", path.display())]
    Io {
        /// The path it failed on.
        path: PathBuf,
        /// What failed.
        #[source]
        source: io::Error,
    },
}

/// The folder that holds the headless agent's keys.
#[derive(Debug, Clone)]
pub(crate) struct KeyDir {
    path: PathBuf,
}

impl KeyDir {
    /// The folder this process uses, from its environment (see the module's docs).
    ///
    /// # Errors
    ///
    /// [`KeyDirError::NoFolder`] when no variable names one.
    pub(crate) fn from_env() -> Result<Self, KeyDirError> {
        Self::from_vars(|name| std::env::var_os(name))
    }

    /// As [`Self::from_env`], reading the variables through `var`.
    fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, KeyDirError> {
        let set = |name: &str| {
            var(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let path = if let Some(dir) = set(KEY_DIR_VAR) {
            dir
        } else if let Some(config) = set("XDG_CONFIG_HOME") {
            config.join("jcontrol")
        } else if let Some(home) = set("HOME") {
            home.join(".config").join("jcontrol")
        } else {
            return Err(KeyDirError::NoFolder);
        };
        Ok(Self { path })
    }

    /// The folder at `path`.
    #[cfg(test)]
    pub(crate) fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The folder's path.
    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Makes the folder with mode `0700` if it isn't there, then checks that neither it nor
    /// any key file in it is open to another user. `jcontrol mcp --remote` calls this before
    /// it reads or makes a key, and refuses to start when it fails.
    ///
    /// # Errors
    ///
    /// [`KeyDirError::Open`] naming the first folder or file another user can read, and the
    /// mode it needs; [`KeyDirError::NotPlain`] for a link; [`KeyDirError::Io`] when the
    /// folder can't be made or read.
    pub(crate) fn check(&self) -> Result<(), KeyDirError> {
        self.make()?;
        let entries = fs::read_dir(&self.path).map_err(|source| io_error(&self.path, source))?;
        for entry in entries {
            let path = entry.map_err(|source| io_error(&self.path, source))?.path();
            if is_key_file(&path) {
                check_file(&path)?;
            }
        }
        Ok(())
    }

    /// Makes the folder with mode `0700` if it isn't there, and checks its mode.
    fn make(&self) -> Result<(), KeyDirError> {
        DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(&self.path)
            .map_err(|source| io_error(&self.path, source))?;
        let meta =
            fs::symlink_metadata(&self.path).map_err(|source| io_error(&self.path, source))?;
        if !meta.is_dir() {
            return Err(KeyDirError::NotPlain {
                path: self.path.clone(),
                kind: "folder",
            });
        }
        let mode = meta.permissions().mode() & 0o7777;
        if mode & OTHERS != 0 {
            return Err(KeyDirError::Open {
                path: self.path.clone(),
                mode,
                needs: DIR_MODE,
            });
        }
        Ok(())
    }

    /// The file for the secret named `account`.
    ///
    /// An account name, such as `mcp-agent:Claude Code`, may hold any character, so the file
    /// is named by its letters and digits, for a person listing the folder, and a short hash
    /// of the whole name, so two names never share a file.
    pub(crate) fn file_for(&self, account: &str) -> PathBuf {
        let readable: String = account
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(48)
            .collect();
        let hash = Sha256::digest(account.as_bytes());
        let short: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
        self.path.join(format!("{readable}.{short}.key"))
    }

    /// The machine identity's file.
    pub(crate) fn machine_file(&self) -> PathBuf {
        self.path.join(MACHINE_FILE)
    }

    /// Reads `path`, after checking its mode; `None` when there is no such file.
    pub(crate) fn read(&self, path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, KeyDirError> {
        self.make()?;
        match fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(path, source)),
        }
        check_file(path)?;
        fs::read(path)
            .map(|bytes| Some(Zeroizing::new(bytes)))
            .map_err(|source| io_error(path, source))
    }

    /// Writes `secret` to `path` with mode `0600`: to a new temporary file beside it, then
    /// renamed over it, so a reader never sees half a key.
    pub(crate) fn write(&self, path: &Path, secret: &[u8]) -> Result<(), KeyDirError> {
        self.make()?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        // A temporary file left by a write that died: never written through, since it may
        // be a link someone else put there.
        match fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&tmp, source)),
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(FILE_MODE)
            .open(&tmp)
            .map_err(|source| io_error(&tmp, source))?;
        file.write_all(secret)
            .and_then(|()| file.sync_all())
            .map_err(|source| io_error(&tmp, source))?;
        drop(file);
        fs::rename(&tmp, path).map_err(|source| io_error(path, source))
    }

    /// Deletes `path`; deleting one that isn't there succeeds.
    pub(crate) fn remove(&self, path: &Path) -> Result<(), KeyDirError> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(path, source)),
        }
    }
}

/// A file system error on `path`.
fn io_error(path: &Path, source: io::Error) -> KeyDirError {
    KeyDirError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Whether `path` is one of the folder's key files, which [`KeyDir::check`] checks.
fn is_key_file(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "key")
}

/// Checks that `path` is a plain file only its owner can read or write.
fn check_file(path: &Path) -> Result<(), KeyDirError> {
    let meta = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if !meta.is_file() {
        return Err(KeyDirError::NotPlain {
            path: path.to_owned(),
            kind: "file",
        });
    }
    let mode = meta.permissions().mode() & 0o7777;
    if mode & OTHERS != 0 {
        return Err(KeyDirError::Open {
            path: path.to_owned(),
            mode,
            needs: FILE_MODE,
        });
    }
    Ok(())
}

/// A key folder error as the credential store error `jc-core` takes.
fn secret_error(account: &str, err: KeyDirError) -> SecretStoreError {
    SecretStoreError::Backend {
        account: account.to_owned(),
        source: Box::new(err),
    }
}

impl SecretStore for KeyDir {
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        self.read(&self.file_for(account))
            .map(|secret| secret.map(|secret| secret.to_vec()))
            .map_err(|e| secret_error(account, e))
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), SecretStoreError> {
        self.write(&self.file_for(account), secret)
            .map_err(|e| secret_error(account, e))
    }

    fn delete(&self, account: &str) -> Result<(), SecretStoreError> {
        self.remove(&self.file_for(account))
            .map_err(|e| secret_error(account, e))
    }
}

/// The machine identity, as `jc-net`'s identity store.
#[derive(Debug, Clone)]
pub(crate) struct MachineKey(pub(crate) KeyDir);

impl KeyStore for MachineKey {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        self.0
            .read(&self.0.machine_file())
            .map_err(|e| StoreError::new(e.to_string()))
    }

    fn save(&self, secret: &[u8]) -> Result<(), StoreError> {
        self.0
            .write(&self.0.machine_file(), secret)
            .map_err(|e| StoreError::new(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("metadata").permissions().mode() & 0o7777
    }

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
    }

    #[test]
    fn the_folder_comes_from_the_environment_in_order() {
        let vars = |set: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                set.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        const ALL: &[(&str, &str)] = &[
            (KEY_DIR_VAR, "/srv/keys"),
            ("XDG_CONFIG_HOME", "/home/a/.cfg"),
            ("HOME", "/home/a"),
        ];
        assert_eq!(
            KeyDir::from_vars(vars(ALL)).expect("dir").path(),
            Path::new("/srv/keys")
        );
        assert_eq!(
            KeyDir::from_vars(vars(&ALL[1..])).expect("dir").path(),
            Path::new("/home/a/.cfg/jcontrol")
        );
        assert_eq!(
            KeyDir::from_vars(vars(&ALL[2..])).expect("dir").path(),
            Path::new("/home/a/.config/jcontrol")
        );
        // An empty variable counts as unset.
        assert_eq!(
            KeyDir::from_vars(vars(&[(KEY_DIR_VAR, ""), ("HOME", "/home/a")]))
                .expect("dir")
                .path(),
            Path::new("/home/a/.config/jcontrol")
        );
        assert!(matches!(
            KeyDir::from_vars(vars(&[])),
            Err(KeyDirError::NoFolder)
        ));
    }

    #[test]
    fn keys_are_made_0600_in_a_0700_folder_and_read_back() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let dir = KeyDir::at(scratch.path().join("keys"));
        dir.check().expect("made");
        assert_eq!(mode(dir.path()), 0o700);

        dir.set("mcp-agent:JBrain", b"agent key").expect("set");
        let file = dir.file_for("mcp-agent:JBrain");
        assert_eq!(mode(&file), 0o600);
        assert_eq!(
            dir.get("mcp-agent:JBrain").expect("get").as_deref(),
            Some(&b"agent key"[..])
        );
        // Replacing it leaves no temporary file behind, and keeps the mode.
        dir.set("mcp-agent:JBrain", b"new key").expect("set again");
        assert_eq!(mode(&file), 0o600);
        assert_eq!(
            fs::read_dir(dir.path()).expect("list").count(),
            1,
            "only the key file"
        );
        dir.delete("mcp-agent:JBrain").expect("delete");
        assert_eq!(dir.get("mcp-agent:JBrain").expect("get"), None);
        dir.delete("mcp-agent:JBrain")
            .expect("deleting nothing succeeds");

        let machine = MachineKey(dir.clone());
        assert_eq!(machine.load().expect("load"), None);
        machine.save(b"identity").expect("save");
        assert_eq!(mode(&dir.machine_file()), 0o600);
        assert_eq!(
            machine.load().expect("load").as_deref().map(Vec::as_slice),
            Some(&b"identity"[..])
        );
        dir.check().expect("all 0600");
    }

    #[test]
    fn each_agent_name_has_its_own_file() {
        let dir = KeyDir::at("/k");
        let a = dir.file_for("mcp-agent:Claude Code");
        let b = dir.file_for("mcp-agent:Claude-Code");
        assert_ne!(a, b, "the hash tells them apart");
        let name = a.file_name().and_then(|n| n.to_str()).expect("name");
        assert!(name.starts_with("mcp-agent-Claude-Code."), "{name}");
        assert!(name.ends_with(".key"), "{name}");
        assert_ne!(dir.file_for("x"), dir.machine_file());
        assert!(
            !dir.file_for("../../etc/passwd")
                .strip_prefix("/k")
                .expect("inside")
                .to_string_lossy()
                .contains('/'),
            "an account never leaves the folder"
        );
    }

    #[test]
    fn a_folder_others_can_read_is_refused_naming_it_and_the_mode() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let dir = KeyDir::at(scratch.path().join("keys"));
        dir.check().expect("made");
        chmod(dir.path(), 0o755);
        let err = dir.check().expect_err("refused");
        let text = err.to_string();
        assert!(text.contains(&dir.path().display().to_string()), "{text}");
        assert!(text.contains("0755") && text.contains("0700"), "{text}");
        assert!(dir.get("mcp-agent:a").is_err(), "nothing is read from it");
    }

    #[test]
    fn a_key_file_others_can_read_is_refused_naming_it_and_the_mode() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let dir = KeyDir::at(scratch.path().join("keys"));
        let machine = MachineKey(dir.clone());
        machine.save(b"identity").expect("save");
        chmod(&dir.machine_file(), 0o644);
        let text = dir.check().expect_err("refused").to_string();
        assert!(text.contains(MACHINE_FILE), "{text}");
        assert!(text.contains("0644") && text.contains("0600"), "{text}");
        assert!(machine.load().is_err(), "never read");
    }

    #[test]
    fn a_link_in_place_of_a_key_is_refused() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let dir = KeyDir::at(scratch.path().join("keys"));
        dir.check().expect("made");
        let elsewhere = scratch.path().join("elsewhere");
        fs::write(&elsewhere, b"x").expect("write");
        chmod(&elsewhere, 0o600);
        std::os::unix::fs::symlink(&elsewhere, dir.machine_file()).expect("link");
        assert!(matches!(dir.check(), Err(KeyDirError::NotPlain { .. })));
        assert!(MachineKey(dir).load().is_err());
    }
}
