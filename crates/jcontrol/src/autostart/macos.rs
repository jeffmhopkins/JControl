//! The macOS sign-in entry: a per-user LaunchAgent,
//! `~/Library/LaunchAgents/io.github.jeffmhopkins.jcontrol.plist`, written from the
//! `packaging/macos/` template with the running program's path (M10-3, M10-14).
//!
//! On is the file; off is no file, so turning it off leaves no stale LaunchAgent behind.
//! launchd loads every file in that folder at sign-in, which is when it should run, so the
//! file isn't loaded with `launchctl bootstrap` when written: its `RunAtLoad` would start a
//! second JControl beside the one that wrote it, at the first run's default too.
//!
//! The file handling is plain, so it builds and is tested on every OS; only `mod.rs`'s
//! choice of entry is macOS's.

use std::io;
use std::path::{Path, PathBuf};

use super::{AutostartError, Command, Entry};

/// The LaunchAgent's label, which is also the file's name without `.plist`: the bundle id.
pub(super) const LABEL: &str = "io.github.jeffmhopkins.jcontrol";

/// The template, as checked on the hosted runner by the M10-3 spike.
const TEMPLATE: &str =
    include_str!("../../../../packaging/macos/io.github.jeffmhopkins.jcontrol.plist");

/// The template's stand-in for the program's full path, as the program argument. The
/// template's comment names the stand-in too and is left as it is: a path holding `--` would
/// make that comment invalid XML.
const EXECUTABLE: &str = "<string>@EXECUTABLE@</string>";

/// The folder of per-user LaunchAgents under the home folder `home`.
pub(super) fn agents_dir(home: &Path) -> PathBuf {
    home.join("Library").join("LaunchAgents")
}

/// The user's LaunchAgent file in one folder.
pub(super) struct LaunchAgent {
    /// The file.
    path: PathBuf,
}

impl LaunchAgent {
    /// The LaunchAgent in `dir`.
    pub(super) fn new(dir: &Path) -> Self {
        LaunchAgent {
            path: dir.join(format!("{LABEL}.plist")),
        }
    }

    /// The file's text, or `None` when there is none.
    fn text(&self) -> Result<Option<String>, AutostartError> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(self.io(source)),
        }
    }

    fn io(&self, source: io::Error) -> AutostartError {
        AutostartError::Io {
            path: self.path.clone(),
            source,
        }
    }
}

impl Entry for LaunchAgent {
    fn is_on(&self) -> Result<bool, AutostartError> {
        Ok(self.text()?.is_some())
    }

    fn set(&self, on: bool, command: &Command) -> Result<(), AutostartError> {
        if !on {
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(self.io(e)),
                _ => Ok(()),
            };
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| self.io(e))?;
        }
        std::fs::write(&self.path, plist(command)).map_err(|e| self.io(e))
    }

    fn program(&self) -> Result<Option<PathBuf>, AutostartError> {
        Ok(self
            .text()?
            .as_deref()
            .and_then(program_of)
            .map(PathBuf::from))
    }
}

/// The LaunchAgent's text: the template with the program's path, escaped for XML.
fn plist(command: &Command) -> String {
    let program = format!(
        "<string>{}</string>",
        escape(&command.exe.to_string_lossy())
    );
    TEMPLATE.replace(EXECUTABLE, &program)
}

/// The program a LaunchAgent runs: the first string of its `ProgramArguments`, unescaped.
fn program_of(text: &str) -> Option<String> {
    let (_, after) = text.split_once("<key>ProgramArguments</key>")?;
    let (_, value) = after.split_once("<string>")?;
    let (value, _) = value.split_once("</string>")?;
    let value = unescape(value.trim());
    (!value.is_empty()).then_some(value)
}

/// `text` with XML's special characters as entities.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// `text` with XML's five named entities turned back into characters; `&amp;` last, so an
/// escaped entity stays as written.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autostart::AUTOSTART_ARG;

    fn command(exe: &str) -> Command {
        Command {
            exe: PathBuf::from(exe),
        }
    }

    const APP: &str = "/Applications/JControl.app/Contents/MacOS/jcontrol";

    #[test]
    fn the_template_has_one_program_and_the_autostart_argument() {
        assert_eq!(TEMPLATE.matches(EXECUTABLE).count(), 1);
        assert!(TEMPLATE.contains(&format!("<string>{LABEL}</string>")));
        assert!(TEMPLATE.contains(&format!("<string>{AUTOSTART_ARG}</string>")));
    }

    #[test]
    fn the_plist_runs_this_program_at_load_with_the_autostart_argument() {
        let text = plist(&command(APP));
        assert!(!text.contains(EXECUTABLE));
        assert!(text.contains(&format!(
            "<string>{APP}</string>\n\t\t<string>{AUTOSTART_ARG}</string>"
        )));
        assert!(text.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(text.contains("<key>KeepAlive</key>\n\t<false/>"));
        assert_eq!(program_of(&text).as_deref(), Some(APP));
    }

    #[test]
    fn a_path_with_xml_characters_is_escaped_and_read_back() {
        let odd = "/Users/me/Apps & <Tools>/\"J\"'s/jcontrol";
        let text = plist(&command(odd));
        assert!(text.contains(
            "<string>/Users/me/Apps &amp; &lt;Tools&gt;/&quot;J&quot;&apos;s/jcontrol</string>"
        ));
        assert_eq!(program_of(&text).as_deref(), Some(odd));
        // An entity in the path itself comes back as written.
        let entity = "/Users/me/a&amp;b/jcontrol";
        assert_eq!(
            program_of(&plist(&command(entity))).as_deref(),
            Some(entity)
        );
        // The template's comment is left alone, so `--` in a path can't break it.
        let dashes = plist(&command("/Users/me/a--b/jcontrol"));
        assert_eq!(
            dashes.matches("--").count(),
            TEMPLATE.matches("--").count() + 1
        );
    }

    #[test]
    fn a_file_without_program_arguments_names_no_program() {
        assert_eq!(program_of("<plist><dict></dict></plist>"), None);
        assert_eq!(
            program_of("<key>ProgramArguments</key><array><string></string></array>"),
            None
        );
    }

    #[test]
    fn the_file_lives_in_the_users_launch_agents_folder() {
        let dir = agents_dir(Path::new("/Users/me"));
        assert_eq!(dir, Path::new("/Users/me/Library/LaunchAgents"));
        assert_eq!(
            LaunchAgent::new(&dir).path,
            Path::new("/Users/me/Library/LaunchAgents/io.github.jeffmhopkins.jcontrol.plist")
        );
    }

    /// The row's acceptance: on and off leave no stale LaunchAgent.
    #[test]
    fn on_writes_the_file_and_off_removes_it() {
        let home = tempfile::tempdir().expect("tempdir");
        let entry = LaunchAgent::new(&agents_dir(home.path()));
        assert!(!entry.is_on().expect("read"));
        assert_eq!(entry.program().expect("read"), None);

        entry.set(true, &command(APP)).expect("on");
        assert!(entry.is_on().expect("read"));
        assert_eq!(entry.program().expect("read"), Some(PathBuf::from(APP)));

        // On again, from another copy: the file follows it.
        let moved = "/Users/me/Applications/JControl.app/Contents/MacOS/jcontrol";
        entry.set(true, &command(moved)).expect("on");
        assert_eq!(entry.program().expect("read"), Some(PathBuf::from(moved)));

        entry.set(false, &command(APP)).expect("off");
        assert!(!entry.is_on().expect("read"));
        assert!(!entry.path.exists());
        // Off when already off is fine.
        entry.set(false, &command(APP)).expect("off again");
    }
}
