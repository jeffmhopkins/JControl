//! The tray app's own command line: `--help`, `--version`, and refusing an argument it
//! doesn't know, so none of them starts the tray app.

use crate::autostart::AUTOSTART_ARG;

const USAGE: &str = "\
Usage: jcontrol [--help | --version]
       jcontrol mcp [--name <agent name>]

With no arguments, starts JControl: its tray icon and settings window.
`jcontrol mcp` runs JControl's MCP server for an AI agent's MCP client;
`jcontrol mcp --help` says more.";

/// What the command line, less `mcp`, asked for.
#[derive(Debug, PartialEq, Eq)]
enum Args {
    /// Start the tray app.
    Run,
    Help,
    Version,
    /// An argument it doesn't know.
    Unknown(String),
}

fn parse(args: &[String]) -> Args {
    for arg in args {
        match arg.as_str() {
            "--help" | "-h" | "/?" => return Args::Help,
            "--version" | "-V" => return Args::Version,
            // The sign-in entry's own argument.
            known if known == AUTOSTART_ARG => {}
            other => return Args::Unknown(other.to_owned()),
        }
    }
    Args::Run
}

/// Answers `args` (after the program's name) when they don't start the tray app: prints
/// the usage or the version, or the unknown argument and the usage, to stderr, and returns
/// the exit code (0, or 2 for an argument it doesn't know). `None` starts the tray app.
pub(crate) fn answer(args: &[String]) -> Option<i32> {
    let (text, code) = match parse(args) {
        Args::Run => return None,
        Args::Help => (USAGE.to_owned(), 0),
        Args::Version => (format!("jcontrol {}", env!("CARGO_PKG_VERSION")), 0),
        Args::Unknown(arg) => (format!("jcontrol: unknown argument: {arg}\n\n{USAGE}"), 2),
    };
    // A release build on Windows has no console of its own: borrow the terminal's, as
    // `jcontrol mcp` does, so the answer shows where it was asked.
    #[cfg(windows)]
    jc_platform_windows::console::attach_parent_console();
    eprintln!("{text}");
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_cmd::SUBCOMMAND;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|&a| a.to_owned()).collect()
    }

    #[test]
    fn no_arguments_and_the_sign_in_entry_start_the_tray_app() {
        assert_eq!(parse(&args(&[])), Args::Run);
        assert_eq!(parse(&args(&[AUTOSTART_ARG])), Args::Run);
        assert_eq!(answer(&args(&[])), None);
    }

    #[test]
    fn help_and_version_answer_without_starting_it() {
        for flag in ["--help", "-h", "/?"] {
            assert_eq!(parse(&args(&[flag])), Args::Help, "{flag}");
        }
        assert_eq!(parse(&args(&[AUTOSTART_ARG, "--help"])), Args::Help);
        assert_eq!(parse(&args(&["--version"])), Args::Version);
        assert_eq!(parse(&args(&["-V"])), Args::Version);
        assert_eq!(answer(&args(&["--help"])), Some(0));
    }

    #[test]
    fn an_unknown_argument_is_refused_without_starting_it() {
        assert_eq!(
            parse(&args(&["--frobnicate"])),
            Args::Unknown("--frobnicate".into())
        );
        assert_eq!(answer(&args(&["--frobnicate"])), Some(2));
    }

    #[test]
    fn the_usage_names_the_mcp_subcommand() {
        assert!(USAGE.contains(&format!("jcontrol {SUBCOMMAND}")));
    }
}
