//! One-click updates from this repo's GitHub Releases (ADR-0027).
//!
//! Nothing here runs until the user presses **Check for updates** or **Update**, on This PC,
//! About or in the tray menu. A check reads the published releases of [`REPO`] and offers the
//! highest version above the running one; an update downloads that release's file for this
//! platform, refuses it unless its size and SHA-256 match what the releases API listed, and
//! hands it to the OS's installer ([`install`]). The repo is compiled in, and the download
//! follows redirects only to GitHub's own hosts ([`fetch`]).
//!
//! The work runs on a thread of its own; the window reads [`Updater::status`] every frame
//! and the thread wakes it on every change.

mod fetch;
mod install;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui::Context;
use semver::Version;
use serde_json::Value;

/// The repo whose releases JControl updates from, as `owner/name`. Compiled in, so no
/// setting or network can point the updater elsewhere.
pub(crate) const REPO: &str = "jeffmhopkins/JControl";

/// The version running now.
pub(crate) const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// A newer release, and the file of it this PC would install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Offer {
    /// Its version, as the release's tag names it without the `v`.
    pub version: String,
    /// The release's page, for "What's new".
    pub page: String,
    /// The file's name.
    pub file: String,
    /// Where to download it: always under this repo's `releases/download/`.
    pub url: String,
    /// Its size in bytes, as the API listed it.
    pub size: u64,
    /// Its SHA-256, as the API listed it.
    pub sha256: [u8; 32],
}

/// Where an update stands, as This PC and the tray show it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum UpdateStatus {
    /// Nothing checked yet.
    #[default]
    Idle,
    /// Asking GitHub for the releases.
    Checking,
    /// The running version is the newest.
    UpToDate,
    /// A newer version is out.
    Available(Offer),
    /// Downloading it: bytes so far, of the total.
    Downloading {
        /// The version being downloaded.
        version: String,
        /// Bytes so far.
        done: u64,
        /// Bytes in all.
        total: u64,
    },
    /// The installer is running; on Ubuntu the system's password prompt is up.
    Installing(String),
    /// The installer took over: JControl quits so the new version can start.
    Restarting,
    /// The last check or update failed, for this reason; `offer` is what can be tried again.
    Failed {
        /// Why, as a sentence for the window.
        why: String,
        /// The update that failed, if it was one, so Try again updates rather than checks.
        offer: Option<Offer>,
    },
}

impl UpdateStatus {
    /// What a press of the row's button, or the tray line, asks for now.
    pub(crate) fn next_request(&self) -> Option<UpdateRequest> {
        match self {
            UpdateStatus::Idle | UpdateStatus::UpToDate => Some(UpdateRequest::Check),
            UpdateStatus::Available(offer) => Some(UpdateRequest::Install(offer.clone())),
            UpdateStatus::Failed { offer, .. } => Some(match offer {
                Some(o) => UpdateRequest::Install(o.clone()),
                None => UpdateRequest::Check,
            }),
            _ => None,
        }
    }
}

/// What the user asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdateRequest {
    /// Check for a newer release.
    Check,
    /// Download and install this one.
    Install(Offer),
}

/// Why a check or an update failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum UpdateError {
    /// GitHub couldn't be reached, or answered with an error.
    #[error("Couldn't reach GitHub. Check the internet connection.")]
    Network(#[source] Box<ureq::Error>),
    /// Reading the download failed part way.
    #[error("The download stopped part way. Try again.")]
    Read(#[source] std::io::Error),
    /// The releases API's answer isn't what it documents.
    #[error("GitHub's answer didn't make sense: {0}")]
    Answer(&'static str),
    /// A redirect led somewhere other than GitHub.
    #[error("The download was sent somewhere other than GitHub, so it was refused.")]
    Redirect,
    /// The OS has no trusted root certificates JControl could read.
    #[error("Couldn't read this PC's trusted certificates, so GitHub can't be checked.")]
    NoRoots,
    /// The download isn't the file the release lists.
    #[error("The download didn't match the release's checksum, so it was refused.")]
    Mismatch,
    /// The update file couldn't be saved.
    #[error("Couldn't save the update: {0}")]
    Save(#[source] std::io::Error),
    /// The installer couldn't run, or failed.
    #[error("{0}")]
    Install(String),
}

/// The platform's file in a release of `version`, by its exact name.
pub(crate) fn file_name(version: &Version) -> Option<String> {
    let core = format!("{}.{}.{}", version.major, version.minor, version.patch);
    if cfg!(windows) {
        Some(format!("JControl-{core}-setup.exe"))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(format!("jcontrol_{core}-1_amd64.deb"))
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(format!("JControl-{core}-macos-arm64.zip"))
    } else {
        None
    }
}

/// The version a release's tag names: `v1.2.3` or `v1.2.3-alpha.1`.
fn tag_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v')?).ok()
}

/// Whether `url` is a download of this repo's releases, the only place an update comes from.
pub(crate) fn is_release_download(url: &str) -> bool {
    url.strip_prefix("https://github.com/")
        .and_then(|rest| {
            rest.get(..REPO.len())
                .filter(|r| r.eq_ignore_ascii_case(REPO))
                .map(|_| &rest[REPO.len()..])
        })
        .is_some_and(|rest| rest.starts_with("/releases/download/") && !rest.contains(".."))
}

/// Reads a digest as the API gives it, `sha256:<64 hex>`.
fn parse_digest(digest: &str) -> Option<[u8; 32]> {
    let hex = digest.strip_prefix("sha256:")?;
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Whether `url` is a release page of this repo, the only page What's new opens.
fn is_release_page(url: &str) -> bool {
    url.strip_prefix("https://github.com/")
        .and_then(|rest| {
            rest.get(..REPO.len())
                .filter(|r| r.eq_ignore_ascii_case(REPO))
                .map(|_| &rest[REPO.len()..])
        })
        .is_some_and(|rest| rest.starts_with("/releases/") && !rest.contains(".."))
}

/// Whether `url` is this repo's page or a page under it: the only pages JControl opens.
fn is_repo_page(url: &str) -> bool {
    url.strip_prefix("https://github.com/")
        .and_then(|rest| {
            rest.get(..REPO.len())
                .filter(|r| r.eq_ignore_ascii_case(REPO))
                .map(|_| &rest[REPO.len()..])
        })
        .is_some_and(|rest| {
            (rest.is_empty() || rest.starts_with('/'))
                && !rest.contains("..")
                && !rest.contains(char::is_whitespace)
        })
}

/// Opens one of this repo's pages in the user's browser: What's new, and About's links.
/// eframe is built without its `links` feature, so `Context::open_url` would do nothing;
/// the OS's own opener does it instead (`explorer` on Windows, `xdg-open` on Linux). Refuses
/// any other page. JControl itself connects to nothing here.
pub(crate) fn open_page(url: &str) {
    if !is_repo_page(url) {
        eprintln!("jcontrol: refused to open {url}: not a page of {REPO}");
        return;
    }
    let opener = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(opener).arg(url).spawn() {
        eprintln!("jcontrol: {url} couldn't be opened: {e}");
    }
}

/// Picks the release to offer from the releases API's answer: the highest published
/// version above `current` that has this platform's file with a digest. A newer release
/// without that file, such as one for another OS only, is passed over. `Ok(None)` when
/// `current` is the newest; an error when newer releases exist but none has a usable file.
pub(crate) fn pick(
    releases: &Value,
    current: &Version,
    file_for: impl Fn(&Version) -> Option<String>,
) -> Result<Option<Offer>, UpdateError> {
    let list = releases
        .as_array()
        .ok_or(UpdateError::Answer("not a list of releases"))?;
    let mut newer: Vec<(Version, &Value)> = list
        .iter()
        .filter(|r| r["draft"] != Value::Bool(true))
        .filter_map(|r| Some((tag_version(r["tag_name"].as_str()?)?, r)))
        .filter(|(v, _)| v > current)
        .collect();
    newer.sort_by(|(a, _), (b, _)| b.cmp(a));
    let mut first_error = None;
    for (version, release) in newer {
        match offer(&version, release, &file_for) {
            Ok(o) => return Ok(Some(o)),
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    first_error.map_or(Ok(None), Err)
}

/// The offer for `release`, if it has this platform's file, pinned to this repo, with a
/// size and digest.
fn offer(
    version: &Version,
    release: &Value,
    file_for: &impl Fn(&Version) -> Option<String>,
) -> Result<Offer, UpdateError> {
    let file = file_for(version).ok_or(UpdateError::Answer("no file for this platform"))?;
    let asset = release["assets"]
        .as_array()
        .and_then(|assets| assets.iter().find(|a| a["name"].as_str() == Some(&file)))
        .ok_or(UpdateError::Answer(
            "the newest release has no file for this PC",
        ))?;
    let url = asset["browser_download_url"]
        .as_str()
        .filter(|u| is_release_download(u))
        .ok_or(UpdateError::Answer(
            "the file isn't one of this repo's releases",
        ))?;
    let sha256 = asset["digest"]
        .as_str()
        .and_then(parse_digest)
        .ok_or(UpdateError::Answer("the file has no SHA-256"))?;
    let size = asset["size"]
        .as_u64()
        .filter(|s| *s > 0)
        .ok_or(UpdateError::Answer("the file has no size"))?;
    Ok(Offer {
        version: version.to_string(),
        page: release["html_url"]
            .as_str()
            .filter(|p| is_release_page(p))
            .unwrap_or_default()
            .to_owned(),
        file,
        url: url.to_owned(),
        size,
        sha256,
    })
}

/// Runs checks and updates on a thread of their own, one at a time.
#[derive(Debug, Default)]
pub(crate) struct Updater {
    status: Arc<Mutex<UpdateStatus>>,
    busy: Arc<AtomicBool>,
}

impl Updater {
    /// Where the update stands now.
    pub(crate) fn status(&self) -> UpdateStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Starts `request`, unless one is under way. Every change of status wakes `ctx`.
    pub(crate) fn start(&self, ctx: &Context, request: UpdateRequest) {
        if self.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let status = Arc::clone(&self.status);
        let busy = Arc::clone(&self.busy);
        let ctx = ctx.clone();
        let set = move |s: UpdateStatus| {
            *status.lock().unwrap_or_else(PoisonError::into_inner) = s;
            ctx.request_repaint();
        };
        let spawned = std::thread::Builder::new()
            .name("jcontrol-update".to_owned())
            .spawn(move || {
                let end = run(request, &set);
                set(end);
                busy.store(false, Ordering::Release);
            });
        if let Err(e) = spawned {
            self.busy.store(false, Ordering::Release);
            *self.status.lock().unwrap_or_else(PoisonError::into_inner) = UpdateStatus::Failed {
                why: format!("Couldn't start the update: {e}"),
                offer: None,
            };
        }
    }
}

/// Does `request`, reporting progress through `set`, and returns where it ended.
fn run(request: UpdateRequest, set: &impl Fn(UpdateStatus)) -> UpdateStatus {
    match request {
        UpdateRequest::Check => {
            set(UpdateStatus::Checking);
            match check() {
                Ok(Some(offer)) => UpdateStatus::Available(offer),
                Ok(None) => UpdateStatus::UpToDate,
                Err(e) => UpdateStatus::Failed {
                    why: e.to_string(),
                    offer: None,
                },
            }
        }
        UpdateRequest::Install(offer) => {
            let progress = |done, total| {
                set(UpdateStatus::Downloading {
                    version: offer.version.clone(),
                    done,
                    total,
                });
            };
            let installed = fetch::download(&offer, &progress).and_then(|path| {
                set(UpdateStatus::Installing(offer.version.clone()));
                install::run(&path)
            });
            match installed {
                Ok(()) => UpdateStatus::Restarting,
                Err(e) => UpdateStatus::Failed {
                    why: e.to_string(),
                    offer: Some(offer),
                },
            }
        }
    }
}

/// Asks GitHub for the releases and picks the one to offer.
fn check() -> Result<Option<Offer>, UpdateError> {
    let current = Version::parse(CURRENT).map_err(|_| UpdateError::Answer("own version"))?;
    let releases = fetch::releases()?;
    pick(&releases, &current, file_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DIGEST: &str = "sha256:22a3fdcd3b80e6e274130fe6e7bdf448ce4edd9be025997c381d16e6fb812d2e";

    fn release(tag: &str, draft: bool, file: &str) -> Value {
        json!({
            "tag_name": tag,
            "draft": draft,
            "prerelease": true,
            "html_url": format!("https://github.com/jeffmhopkins/JControl/releases/tag/{tag}"),
            "assets": [{
                "name": file,
                "size": 8_021_882,
                "digest": DIGEST,
                "browser_download_url":
                    format!("https://github.com/jeffmhopkins/JControl/releases/download/{tag}/{file}"),
            }],
        })
    }

    fn exe(v: &Version) -> Option<String> {
        Some(format!(
            "JControl-{}.{}.{}-setup.exe",
            v.major, v.minor, v.patch
        ))
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn offers_the_highest_published_version_above_the_running_one() {
        let list = json!([
            release("v0.1.1", false, "JControl-0.1.1-setup.exe"),
            release("v0.1.3", false, "JControl-0.1.3-setup.exe"),
            release("v0.1.4", true, "JControl-0.1.4-setup.exe"),
            release("v0.1.2", false, "JControl-0.1.2-setup.exe"),
        ]);
        let offer = pick(&list, &v("0.1.2"), exe).unwrap().unwrap();
        assert_eq!(offer.version, "0.1.3");
        assert_eq!(offer.file, "JControl-0.1.3-setup.exe");
        assert_eq!(offer.size, 8_021_882);
        assert_eq!(offer.sha256[..2], [0x22, 0xa3]);
        assert!(
            offer
                .url
                .ends_with("/releases/download/v0.1.3/JControl-0.1.3-setup.exe")
        );
    }

    #[test]
    fn nothing_newer_is_up_to_date() {
        let list = json!([release("v0.1.2", false, "JControl-0.1.2-setup.exe")]);
        assert_eq!(pick(&list, &v("0.1.2"), exe).unwrap(), None);
        assert_eq!(pick(&json!([]), &v("0.1.2"), exe).unwrap(), None);
        // A pre-release of the running version is older than it.
        let list = json!([release("v0.1.2-alpha.1", false, "JControl-0.1.2-setup.exe")]);
        assert_eq!(pick(&list, &v("0.1.2"), exe).unwrap(), None);
    }

    #[test]
    fn a_suffixed_tag_names_the_file_by_its_core_version() {
        let list = json!([release("v0.2.0-alpha.1", false, "JControl-0.2.0-setup.exe")]);
        let offer = pick(&list, &v("0.1.2"), exe).unwrap().unwrap();
        assert_eq!(offer.version, "0.2.0-alpha.1");
        assert_eq!(offer.file, "JControl-0.2.0-setup.exe");
    }

    #[test]
    fn refuses_a_release_without_this_platforms_file_or_its_digest() {
        let list = json!([release("v0.1.3", false, "jcontrol_0.1.3-1_amd64.deb")]);
        assert!(pick(&list, &v("0.1.2"), exe).is_err());
        let mut r = release("v0.1.3", false, "JControl-0.1.3-setup.exe");
        r["assets"][0]["digest"] = Value::Null;
        assert!(pick(&json!([r]), &v("0.1.2"), exe).is_err());
        let mut r = release("v0.1.3", false, "JControl-0.1.3-setup.exe");
        r["assets"][0]["digest"] = json!("sha512:00");
        assert!(pick(&json!([r]), &v("0.1.2"), exe).is_err());
    }

    #[test]
    fn passes_over_a_newer_release_without_this_platforms_file() {
        let list = json!([
            release("v0.1.4", false, "jcontrol_0.1.4-1_amd64.deb"),
            release("v0.1.3", false, "JControl-0.1.3-setup.exe"),
        ]);
        let offer = pick(&list, &v("0.1.2"), exe).unwrap().unwrap();
        assert_eq!(offer.version, "0.1.3");
    }

    #[test]
    fn whats_new_opens_only_this_repos_release_pages() {
        let mut r = release("v0.1.3", false, "JControl-0.1.3-setup.exe");
        r["html_url"] = json!("https://evil.example/jeffmhopkins/JControl/releases/tag/v0.1.3");
        let offer = pick(&json!([r]), &v("0.1.2"), exe).unwrap().unwrap();
        assert_eq!(offer.page, "");
        assert!(is_release_page(
            "https://github.com/jeffmhopkins/JControl/releases/tag/v0.1.3"
        ));
        assert!(!is_release_page(
            "https://github.com/jeffmhopkins/JControl/issues/1"
        ));
    }

    #[test]
    fn opens_only_this_repos_pages() {
        for ok in [
            "https://github.com/jeffmhopkins/JControl",
            "https://github.com/jeffmhopkins/JControl/releases",
            "https://github.com/jeffmhopkins/JControl/releases/tag/v0.1.4",
        ] {
            assert!(is_repo_page(ok), "{ok}");
        }
        for bad in [
            "https://github.com/jeffmhopkins/JControlEvil",
            "https://github.com/someone/JControl",
            "http://github.com/jeffmhopkins/JControl",
            "https://evil.example/jeffmhopkins/JControl",
            "https://github.com/jeffmhopkins/JControl/../x",
            "https://github.com/jeffmhopkins/JControl/ x",
            "file:///etc/passwd",
        ] {
            assert!(!is_repo_page(bad), "{bad}");
        }
    }

    #[test]
    fn refuses_a_file_from_anywhere_but_this_repos_releases() {
        let mut r = release("v0.1.3", false, "JControl-0.1.3-setup.exe");
        r["assets"][0]["browser_download_url"] = json!(
            "https://github.com/someone/JControl/releases/download/v0.1.3/JControl-0.1.3-setup.exe"
        );
        assert!(pick(&json!([r]), &v("0.1.2"), exe).is_err());
    }

    #[test]
    fn release_downloads_are_pinned_to_the_repo() {
        assert!(is_release_download(
            "https://github.com/jeffmhopkins/JControl/releases/download/v0.1.1/a.deb"
        ));
        assert!(is_release_download(
            "https://github.com/jeffmhopkins/jcontrol/releases/download/v0.1.1/a.deb"
        ));
        for bad in [
            "http://github.com/jeffmhopkins/JControl/releases/download/v0.1.1/a.deb",
            "https://github.com/jeffmhopkins/JControlX/releases/download/v0.1.1/a.deb",
            "https://github.com/jeffmhopkins/JControl/archive/v0.1.1.zip",
            "https://github.com/jeffmhopkins/JControl/releases/download/../../x/a.deb",
            "https://github.com.evil.example/jeffmhopkins/JControl/releases/download/a",
            "https://evil.example/jeffmhopkins/JControl/releases/download/v0.1.1/a.deb",
        ] {
            assert!(!is_release_download(bad), "{bad}");
        }
    }

    #[test]
    fn digests_parse_only_as_sha256_hex() {
        assert_eq!(parse_digest(DIGEST).unwrap()[31], 0x2e);
        assert_eq!(parse_digest("sha256:zz"), None);
        assert_eq!(parse_digest(&DIGEST.replace('2', "g")), None);
        assert_eq!(parse_digest(&DIGEST[7..]), None);
    }

    #[test]
    fn each_platform_has_its_file() {
        let name = file_name(&v("0.1.3-alpha.1"));
        if cfg!(windows) {
            assert_eq!(name.as_deref(), Some("JControl-0.1.3-setup.exe"));
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(name.as_deref(), Some("jcontrol_0.1.3-1_amd64.deb"));
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert_eq!(name.as_deref(), Some("JControl-0.1.3-macos-arm64.zip"));
        }
    }

    #[test]
    fn a_press_checks_updates_or_retries_by_status() {
        let offer = Offer {
            version: "0.1.3".into(),
            page: String::new(),
            file: "f".into(),
            url: "u".into(),
            size: 1,
            sha256: [0; 32],
        };
        assert_eq!(
            UpdateStatus::Idle.next_request(),
            Some(UpdateRequest::Check)
        );
        assert_eq!(
            UpdateStatus::UpToDate.next_request(),
            Some(UpdateRequest::Check)
        );
        assert_eq!(
            UpdateStatus::Available(offer.clone()).next_request(),
            Some(UpdateRequest::Install(offer.clone()))
        );
        let failed = UpdateStatus::Failed {
            why: String::new(),
            offer: Some(offer.clone()),
        };
        assert_eq!(failed.next_request(), Some(UpdateRequest::Install(offer)));
        assert_eq!(UpdateStatus::Checking.next_request(), None);
        assert_eq!(
            UpdateStatus::Installing("0.1.3".into()).next_request(),
            None
        );
    }
}
