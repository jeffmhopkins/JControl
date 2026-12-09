//! The two requests an update makes, over HTTPS with the OS's trusted certificates: the
//! releases list from GitHub's API, and the release file, following redirects by hand so
//! they can only lead to GitHub's own hosts (ADR-0021).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};

use super::{CURRENT, Offer, REPO, UpdateError, is_release_download};

/// The most the releases list may hold, in bytes.
const LIST_LIMIT: u64 = 4 * 1024 * 1024;
/// The most redirects a download follows.
const MAX_REDIRECTS: usize = 5;
/// The hosts a download may be redirected to: GitHub's release-file stores.
const FILE_HOSTS: [&str; 2] = [
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// An HTTPS-only client on rustls (aws-lc-rs, as `jc-net` uses) that trusts the OS's own
/// root certificates (`rustls-native-certs`: the Windows store, or the system bundle on
/// Linux) and follows no redirect by itself.
fn agent(timeout: Duration) -> Result<Agent, UpdateError> {
    let roots: Vec<Certificate<'static>> = rustls_native_certs::load_native_certs()
        .certs
        .iter()
        .map(|der| Certificate::from_der(der.as_ref()).to_owned())
        .collect();
    if roots.is_empty() {
        return Err(UpdateError::NoRoots);
    }
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::from(roots))
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    Ok(Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(timeout))
        .user_agent(format!("JControl/{CURRENT}"))
        .build()
        .new_agent())
}

fn network(e: ureq::Error) -> UpdateError {
    UpdateError::Network(Box::new(e))
}

/// The repo's releases, newest first, as the API lists them. A draft isn't listed without a
/// token, which JControl never has.
pub(super) fn releases() -> Result<Value, UpdateError> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let mut response = agent(Duration::from_secs(30))?
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(network)?;
    let text = response
        .body_mut()
        .with_config()
        .limit(LIST_LIMIT)
        .read_to_string()
        .map_err(network)?;
    serde_json::from_str(&text).map_err(|_| UpdateError::Answer("not JSON"))
}

/// Whether a download may be redirected to `url`: this repo's release downloads, or GitHub's
/// file stores, over HTTPS.
pub(super) fn allowed_redirect(url: &str) -> bool {
    if is_release_download(url) {
        return true;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    FILE_HOSTS.iter().any(|h| host.eq_ignore_ascii_case(h))
}

/// The folder updates download into: only this user can write it.
fn folder() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("JControl"));
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches/JControl"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|d| d.join("jcontrol"));
    base.map(|b| b.join("updates"))
}

/// Downloads `offer`'s file, checks it, and returns where it was saved. `progress` gets the
/// bytes so far and the total. The folder is emptied first, so an earlier update's file,
/// which Windows can't delete while its installer runs, goes on the next one.
pub(super) fn download(
    offer: &Offer,
    progress: &impl Fn(u64, u64),
) -> Result<PathBuf, UpdateError> {
    if !is_release_download(&offer.url) {
        return Err(UpdateError::Redirect);
    }
    let dir = folder()
        .ok_or_else(|| UpdateError::Save(std::io::Error::other("no folder for downloads")))?;
    // Ignore a missing folder; anything else that stops the clean-up shows on create below.
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(UpdateError::Save)?;
    let path = dir.join(&offer.file);
    let agent = agent(Duration::from_secs(30 * 60))?;
    let mut url = offer.url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let response = agent.get(&url).call().map_err(network)?;
        if response.status().is_redirection() {
            let next = response
                .headers()
                .get("location")
                .and_then(|l| l.to_str().ok())
                .filter(|l| allowed_redirect(l))
                .ok_or(UpdateError::Redirect)?;
            url = next.to_owned();
            continue;
        }
        // One byte over the listed size, so a longer file is caught as a mismatch below.
        let reader = response
            .into_body()
            .into_with_config()
            .limit(offer.size.saturating_add(1))
            .reader();
        let saved = save(reader, &path, offer, progress);
        if saved.is_err() {
            let _ = fs::remove_file(&path);
        }
        return saved.map(|()| path);
    }
    Err(UpdateError::Redirect)
}

/// Writes `body` to `path` and checks its size and SHA-256 against `offer`.
pub(super) fn save(
    mut body: impl Read,
    path: &Path,
    offer: &Offer,
    progress: &impl Fn(u64, u64),
) -> Result<(), UpdateError> {
    let mut file = File::create(path).map_err(UpdateError::Save)?;
    let mut hash = Sha256::new();
    let mut done = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    let mut last_shown = 0u64;
    loop {
        let n = body.read(&mut buf).map_err(UpdateError::Read)?;
        if n == 0 {
            break;
        }
        let chunk = buf.get(..n).ok_or(UpdateError::Mismatch)?;
        hash.update(chunk);
        file.write_all(chunk).map_err(UpdateError::Save)?;
        done += n as u64;
        if done > offer.size {
            return Err(UpdateError::Mismatch);
        }
        // About every 256 KiB, so the window isn't woken for every read.
        if done - last_shown >= 256 * 1024 || done == offer.size {
            progress(done, offer.size);
            last_shown = done;
        }
    }
    file.sync_all().map_err(UpdateError::Save)?;
    if done != offer.size || hash.finalize().as_slice() != offer.sha256 {
        return Err(UpdateError::Mismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(body: &[u8]) -> Offer {
        Offer {
            version: "0.1.3".into(),
            page: String::new(),
            file: "f".into(),
            url: "https://github.com/jeffmhopkins/JControl/releases/download/v0.1.3/f".into(),
            size: body.len() as u64,
            sha256: Sha256::digest(body).into(),
        }
    }

    #[test]
    fn a_matching_download_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let body = vec![7u8; 300 * 1024];
        let seen = std::cell::Cell::new(0);
        save(&body[..], &path, &offer(&body), &|done, total| {
            assert_eq!(total, body.len() as u64);
            seen.set(done);
        })
        .unwrap();
        assert_eq!(seen.get(), body.len() as u64);
        assert_eq!(fs::read(&path).unwrap(), body);
    }

    #[test]
    fn a_changed_short_or_long_download_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let body = b"the installer".to_vec();
        let o = offer(&body);
        let none = |_, _| {};
        assert!(matches!(
            save(&b"the installeR"[..], &path, &o, &none),
            Err(UpdateError::Mismatch)
        ));
        assert!(matches!(
            save(&body[..5], &path, &o, &none),
            Err(UpdateError::Mismatch)
        ));
        assert!(matches!(
            save(&b"the installer, and more"[..], &path, &o, &none),
            Err(UpdateError::Mismatch)
        ));
    }

    #[test]
    fn redirects_stay_on_github() {
        assert!(allowed_redirect(
            "https://objects.githubusercontent.com/github-production-release-asset/1/2?x=y"
        ));
        assert!(allowed_redirect(
            "https://release-assets.githubusercontent.com/github-production-release-asset/1"
        ));
        assert!(allowed_redirect(
            "https://github.com/jeffmhopkins/JControl/releases/download/v0.1.3/f"
        ));
        for bad in [
            "http://objects.githubusercontent.com/x",
            "https://objects.githubusercontent.com.evil.example/x",
            "https://evil.example/objects.githubusercontent.com/x",
            "https://user@evil.example/x",
            "https://objects.githubusercontent.com@evil.example/x",
            "https://raw.githubusercontent.com/x",
            "/relative",
        ] {
            assert!(!allowed_redirect(bad), "{bad}");
        }
    }
}
