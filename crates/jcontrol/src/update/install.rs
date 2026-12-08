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

/// No installer on this OS.
#[cfg(not(any(windows, target_os = "linux")))]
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
}
