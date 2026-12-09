//! Hands a checked update file to the OS's installer (ADR-0021).
//!
//! - **Windows:** runs the per-user setup with `/S`. It closes this JControl, installs over it
//!   and starts the new version, with no prompt: the firewall rule from the first install
//!   stays. JControl quits as soon as setup has started. Setup always starts at the user's
//!   normal level, even from a JControl running as administrator, so the new version never
//!   inherits that elevation: an elevated JControl's local channel refuses every
//!   `jcontrol mcp` an agent starts normally.
//! - **Ubuntu:** installs the `.deb` with `pkexec apt-get install --no-remove`, which shows the system's
//!   own password prompt, then starts the new version once this one has quit. Only an install
//!   from the `.deb` (`/usr/bin/jcontrol`) updates this way.
//! - **macOS** (ADR-0030): unzips the `.zip` beside the running `JControl.app`, requires the
//!   new bundle to satisfy the running app's own designated requirement
//!   (`codesign --verify --deep --strict`), swaps the bundles with two renames, and starts the
//!   new one with `open` once this one has quit, as the same user. Any failure leaves the
//!   running app as it was. No prompt and no admin rights: a bundle in a folder the user
//!   can't write doesn't update itself.

use std::path::Path;

use super::UpdateError;

/// Where the `.deb` installs JControl.
#[cfg(any(target_os = "linux", test))]
const DEB_BINARY: &str = "/usr/bin/jcontrol";

/// Runs the installer on `file`. `Ok` means the installer took over and JControl should quit.
#[cfg(windows)]
pub(super) fn run(file: &Path) -> Result<(), UpdateError> {
    jc_platform_windows::elevation::spawn_as_user(file, &["/S"])
        .map(drop)
        .map_err(|e| UpdateError::Install(format!("Couldn't start the installer: {e}")))
}

/// Runs the installer on `file`. `Ok` means the new version is installed and starting, and
/// JControl should quit.
#[cfg(target_os = "linux")]
pub(super) fn run(file: &Path) -> Result<(), UpdateError> {
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().ok();
    if exe.as_deref() != Some(Path::new(DEB_BINARY)) {
        return Err(UpdateError::Install(
            "This JControl wasn't installed from the .deb, so it can't update itself.".to_owned(),
        ));
    }
    let status = Command::new("pkexec")
        // `--no-remove`: refuse rather than let `-y` remove another package.
        .args(["/usr/bin/apt-get", "install", "-y", "--no-remove", "--"])
        .arg(file)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| UpdateError::Install(format!("Couldn't ask for the password: {e}")))?;
    if let Some(why) = pkexec_failure(status.code()) {
        return Err(UpdateError::Install(why));
    }
    // Start the new version a moment after this one quits, so the two never overlap.
    Command::new("/bin/sh")
        .args(["-c", "sleep 2; exec \"$0\"", DEB_BINARY])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| {
            UpdateError::Install(format!(
                "Updated, but couldn't restart JControl: {e}. Start it again from the menu."
            ))
        })
}

/// Swaps in the bundle from `file`. `Ok` means the new version is in place and starts once
/// JControl quits.
#[cfg(target_os = "macos")]
pub(super) fn run(file: &Path) -> Result<(), UpdateError> {
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| UpdateError::Install(format!("Couldn't find the running app: {e}")))?;
    let app = mac::bundle_of(&exe).ok_or_else(|| {
        UpdateError::Install(
            "This JControl isn't running from JControl.app, so it can't update itself.".to_owned(),
        )
    })?;
    mac::install(file, &app, &mac::ditto, &|new| {
        mac::codesign_matches(&app, new)
    })?;
    // Start the new version once this process has gone, so the two never overlap.
    Command::new("/bin/sh")
        .args([
            "-c",
            "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$0\"",
        ])
        .arg(&app)
        .arg(std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| {
            UpdateError::Install(format!(
                "Updated, but couldn't restart JControl: {e}. Open it again from Applications."
            ))
        })
}

/// No installer on this OS.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn run(_file: &Path) -> Result<(), UpdateError> {
    Err(UpdateError::Install(
        "Updates aren't available on this OS.".to_owned(),
    ))
}

/// Why `pkexec apt-get install` failed, by its exit code, or `None` when it succeeded.
#[cfg(any(target_os = "linux", test))]
fn pkexec_failure(code: Option<i32>) -> Option<String> {
    match code {
        Some(0) => None,
        // pkexec: the prompt was dismissed, or the password wasn't accepted.
        Some(126 | 127) => Some("The update needs your password. Nothing was changed.".to_owned()),
        Some(c) => Some(format!("Installing the update failed (apt-get exit {c}).")),
        None => Some("Installing the update was stopped.".to_owned()),
    }
}

/// The Mac's bundle swap (ADR-0030), in steps that take the unzip and the signature check as
/// arguments, so the tests run them on a temp folder on any OS.
#[cfg(any(target_os = "macos", test))]
mod mac {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::UpdateError;

    /// The bundle's name in the release `.zip` (ADR-0026).
    const BUNDLE: &str = "JControl.app";

    /// The `.app` bundle that `exe` runs from: `<X>.app/Contents/MacOS/<exe>`.
    pub(super) fn bundle_of(exe: &Path) -> Option<PathBuf> {
        let macos = exe.parent()?;
        let contents = macos.parent()?;
        let app = contents.parent()?;
        let is_app = app.extension().is_some_and(|e| e == "app");
        (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
            .then(|| app.to_path_buf())
    }

    /// The unzip folder's name beside the app, before the process id.
    const STAGE_PREFIX: &str = ".JControl-update-";

    /// Removes unzip folders an earlier update left beside the app when it was stopped part
    /// way, its own included. Only folders with JControl's own prefix are touched.
    fn remove_leftovers(folder: &Path) {
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let stale = entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(STAGE_PREFIX));
            if stale && entry.file_type().is_ok_and(|t| t.is_dir()) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Whether macOS runs `app` from App Translocation's read-only copy: a downloaded app
    /// that was opened where it was unzipped, never moved.
    pub(super) fn is_translocated(app: &Path) -> bool {
        app.components()
            .any(|c| c.as_os_str() == "AppTranslocation")
    }

    fn failed(what: &str, e: impl std::fmt::Display) -> UpdateError {
        UpdateError::Install(format!("{what}: {e}. Nothing was changed."))
    }

    /// Unzips `zip` beside `app`, checks the new bundle with `verify`, and swaps it in. On
    /// any error the running app is left as it was and the unzip folder is deleted.
    pub(super) fn install(
        zip: &Path,
        app: &Path,
        unzip: &dyn Fn(&Path, &Path) -> Result<(), String>,
        verify: &dyn Fn(&Path) -> Result<(), String>,
    ) -> Result<(), UpdateError> {
        let folder = app
            .parent()
            .ok_or_else(|| failed("Couldn't find the app's folder", app.display()))?;
        let stage = folder.join(format!("{STAGE_PREFIX}{}", std::process::id()));
        remove_leftovers(folder);
        fs::create_dir(&stage).map_err(|e| {
            UpdateError::Install(if is_translocated(app) {
                "macOS is running JControl from a temporary copy, so it can't update itself. \
                 Move JControl to Applications, open it from there, and update again."
                    .to_owned()
            } else {
                format!(
                    "JControl can't update itself in {} ({e}). Download the new version from \
                     the releases page and replace the app by hand.",
                    folder.display()
                )
            })
        })?;
        let swapped = stage_and_swap(zip, app, &stage, unzip, verify);
        // The old bundle (moved into the unzip folder by the swap) goes with it.
        let _ = fs::remove_dir_all(&stage);
        swapped
    }

    fn stage_and_swap(
        zip: &Path,
        app: &Path,
        stage: &Path,
        unzip: &dyn Fn(&Path, &Path) -> Result<(), String>,
        verify: &dyn Fn(&Path) -> Result<(), String>,
    ) -> Result<(), UpdateError> {
        let unzipped = stage.join("new");
        fs::create_dir(&unzipped).map_err(|e| failed("Couldn't unzip the update", e))?;
        unzip(zip, &unzipped).map_err(|e| failed("Couldn't unzip the update", e))?;
        let new = unzipped.join(BUNDLE);
        if !new.is_dir() {
            return Err(failed("The update has no JControl.app", zip.display()));
        }
        verify(&new).map_err(|e| failed("The update's signature isn't this app's", e))?;
        swap(app, &new, &stage.join("old.app")).map_err(|e| failed("Couldn't replace the app", e))
    }

    /// Moves `app` to `aside` and `new` to where `app` was. If the second move fails, `app`
    /// goes back.
    pub(super) fn swap(app: &Path, new: &Path, aside: &Path) -> std::io::Result<()> {
        fs::rename(app, aside)?;
        if let Err(e) = fs::rename(new, app) {
            // Undoes the first rename, in the same folder it just succeeded in.
            let _ = fs::rename(aside, app);
            return Err(e);
        }
        Ok(())
    }

    /// Unzips `zip` into `into` with the system's `ditto`, which keeps the bundle's
    /// signature intact.
    #[cfg(target_os = "macos")]
    pub(super) fn ditto(zip: &Path, into: &Path) -> Result<(), String> {
        let out = std::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(zip)
            .arg(into)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    /// Whether `new` is validly signed and satisfies `running`'s own designated requirement,
    /// which names the bundle id and the signing certificate's hash (ADR-0026).
    #[cfg(target_os = "macos")]
    pub(super) fn codesign_matches(running: &Path, new: &Path) -> Result<(), String> {
        use std::process::Command;

        let codesign = |args: &[&std::ffi::OsStr]| -> Result<String, String> {
            let out = Command::new("/usr/bin/codesign")
                .args(args)
                .output()
                .map_err(|e| e.to_string())?;
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if out.status.success() {
                Ok(text)
            } else {
                Err(text.trim().to_owned())
            }
        };
        // The running app must itself be validly signed: a build that isn't has no
        // requirement to hold the update to.
        codesign(&[
            "--verify".as_ref(),
            "--strict".as_ref(),
            running.as_os_str(),
        ])
        .map_err(|e| format!("the running app isn't signed ({e})"))?;
        let shown = codesign(&["-d".as_ref(), "-r-".as_ref(), running.as_os_str()])?;
        let requirement = designated(&shown).ok_or("the running app has no requirement")?;
        let test = format!("={requirement}");
        codesign(&[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            "-R".as_ref(),
            test.as_ref(),
            new.as_os_str(),
        ])
        .map(drop)
    }

    /// The requirement in `codesign -d -r-`'s `designated => <requirement>` line.
    pub(super) fn designated(shown: &str) -> Option<&str> {
        shown
            .lines()
            .find_map(|l| l.strip_prefix("designated => "))
            .map(str::trim)
            .filter(|r| !r.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkexec_outcomes_read_as_sentences() {
        assert_eq!(pkexec_failure(Some(0)), None);
        assert!(pkexec_failure(Some(126)).unwrap().contains("password"));
        assert!(pkexec_failure(Some(100)).unwrap().contains("exit 100"));
        assert!(pkexec_failure(None).is_some());
        assert_eq!(DEB_BINARY, "/usr/bin/jcontrol");
    }

    mod mac_swap {
        use std::fs;
        use std::path::{Path, PathBuf};

        use super::super::mac::{bundle_of, designated, install, is_translocated, swap};

        /// A fake bundle at `app` whose executable holds `marker`.
        fn bundle(app: &Path, marker: &str) {
            let macos = app.join("Contents/MacOS");
            fs::create_dir_all(&macos).unwrap();
            fs::write(macos.join("jcontrol"), marker).unwrap();
        }

        fn marker(app: &Path) -> String {
            fs::read_to_string(app.join("Contents/MacOS/jcontrol")).unwrap()
        }

        /// An unzip that "extracts" a new JControl.app holding `marker`.
        fn unzip_to(marker: &'static str) -> impl Fn(&Path, &Path) -> Result<(), String> {
            move |_zip, into| {
                bundle(&into.join("JControl.app"), marker);
                Ok(())
            }
        }

        fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let app = dir.path().join("JControl.app");
            bundle(&app, "old");
            let zip = dir.path().join("JControl-0.2.0-macos-arm64.zip");
            fs::write(&zip, "zip").unwrap();
            (dir, app, zip)
        }

        fn only_the_app(dir: &Path) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| !n.ends_with(".zip"))
                .collect();
            names.sort();
            names
        }

        #[test]
        fn finds_the_bundle_the_executable_runs_from() {
            assert_eq!(
                bundle_of(Path::new(
                    "/Applications/JControl.app/Contents/MacOS/jcontrol"
                )),
                Some(PathBuf::from("/Applications/JControl.app"))
            );
            assert_eq!(bundle_of(Path::new("/usr/local/bin/jcontrol")), None);
            assert_eq!(
                bundle_of(Path::new("/x/JControl/Contents/MacOS/jcontrol")),
                None
            );
            assert_eq!(
                bundle_of(Path::new("/x/JControl.app/Contents/jcontrol")),
                None
            );
        }

        #[test]
        fn a_checked_bundle_replaces_the_app_and_leaves_nothing_behind() {
            let (dir, app, zip) = setup();
            let checked = std::cell::RefCell::new(None);
            let verify = |new: &Path| {
                *checked.borrow_mut() = Some(marker(new));
                Ok(())
            };
            install(&zip, &app, &unzip_to("new"), &verify).unwrap();
            assert_eq!(checked.into_inner().as_deref(), Some("new"));
            assert_eq!(marker(&app), "new");
            assert_eq!(only_the_app(dir.path()), ["JControl.app"]);
        }

        #[test]
        fn a_failed_signature_check_leaves_the_running_app_untouched() {
            let (dir, app, zip) = setup();
            let refuse = |_: &Path| Err("not satisfied".to_owned());
            let e = install(&zip, &app, &unzip_to("evil"), &refuse).unwrap_err();
            assert!(e.to_string().contains("signature"), "{e}");
            assert!(e.to_string().contains("Nothing was changed"), "{e}");
            assert_eq!(marker(&app), "old");
            assert_eq!(only_the_app(dir.path()), ["JControl.app"]);
        }

        #[test]
        fn a_bad_zip_leaves_the_running_app_untouched() {
            let (dir, app, zip) = setup();
            let ok = |_: &Path| Ok(());
            let broken = |_: &Path, _: &Path| Err("not a zip".to_owned());
            assert!(install(&zip, &app, &broken, &ok).is_err());
            let empty = |_: &Path, _: &Path| Ok(());
            let e = install(&zip, &app, &empty, &ok).unwrap_err();
            assert!(e.to_string().contains("no JControl.app"), "{e}");
            assert_eq!(marker(&app), "old");
            assert_eq!(only_the_app(dir.path()), ["JControl.app"]);
        }

        #[test]
        fn a_failed_second_rename_puts_the_app_back() {
            let (dir, app, _) = setup();
            let aside = dir.path().join("aside.app");
            let missing = dir.path().join("missing.app");
            assert!(swap(&app, &missing, &aside).is_err());
            assert_eq!(marker(&app), "old");
            assert!(!aside.exists());
        }

        #[test]
        fn an_unwritable_folder_says_so_and_changes_nothing() {
            let dir = tempfile::tempdir().unwrap();
            // The app's "folder" is a file, so nothing can be made in it.
            let blocker = dir.path().join("Applications");
            fs::write(&blocker, "").unwrap();
            let app = blocker.join("JControl.app");
            let ok = |_: &Path| Ok(());
            let e = install(&blocker, &app, &unzip_to("new"), &ok).unwrap_err();
            assert!(e.to_string().contains("can't update itself"), "{e}");
        }

        #[test]
        fn removes_an_earlier_updates_leftover_folder() {
            let (dir, app, zip) = setup();
            let leftover = dir.path().join(".JControl-update-1");
            fs::create_dir_all(leftover.join("new")).unwrap();
            fs::write(dir.path().join(".JControl-update-note"), "a file, kept").unwrap();
            install(&zip, &app, &unzip_to("new"), &|_: &Path| Ok(())).unwrap();
            assert!(!leftover.exists());
            assert!(dir.path().join(".JControl-update-note").exists());
            assert_eq!(marker(&app), "new");
        }

        #[test]
        fn knows_a_translocated_app() {
            assert!(is_translocated(Path::new(
                "/private/var/folders/x/T/AppTranslocation/1A2B/d/JControl.app"
            )));
            assert!(!is_translocated(Path::new("/Applications/JControl.app")));
        }

        #[test]
        fn reads_the_designated_requirement() {
            let shown = "Executable=/Applications/JControl.app/Contents/MacOS/jcontrol\n\
                designated => identifier \"io.github.jeffmhopkins.jcontrol\" and certificate leaf = H\"04eb\"\n";
            assert_eq!(
                designated(shown),
                Some(
                    "identifier \"io.github.jeffmhopkins.jcontrol\" and certificate leaf = H\"04eb\""
                )
            );
            assert_eq!(designated("Executable=/x\n"), None);
            assert_eq!(designated("designated => \n"), None);
        }
    }
}
