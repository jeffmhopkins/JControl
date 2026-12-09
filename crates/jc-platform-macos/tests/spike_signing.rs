//! M10-3 spike, run by the `test-macos` check on the hosted runner: does free, self-signed
//! code signing keep JControl's designated requirement the same across builds, does a
//! per-user LaunchAgent load, and are the `Info.plist` and LaunchAgent templates valid?
//!
//! It runs without the test harness so that everything it prints shows in the check's log;
//! the findings and the quoted output are in `design/m10-3/spike.md` in the project files.
//! It fails when a claim ADR-0023 relies on doesn't hold: a template isn't a valid property
//! list, the two builds couldn't both be signed or their designated requirements differ, or
//! the LaunchAgent didn't start the program with `--autostart`. On any other OS it does
//! nothing.
//!
//! It never touches the login keychain: the certificate lives in a throwaway keychain in a
//! temporary folder, deleted at the end with everything else it made.

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// The bundle id the templates use.
    const BUNDLE_ID: &str = "io.github.jeffmhopkins.jcontrol";
    /// The certificate's common name, and the signing identity's name.
    const CN: &str = "JControl Spike Signing";
    /// The throwaway keychain's password and the PKCS#12 file's: neither protects anything.
    const PASSWORD: &str = "spike";

    /// Runs `program` with `args`, prints the command and everything it wrote, and returns its
    /// stdout and stderr together, or `None` when it couldn't start or failed.
    fn sh(program: &str, args: &[&str]) -> Option<String> {
        println!("$ {program} {}", args.join(" "));
        let out = match Command::new(program).args(args).output() {
            Ok(out) => out,
            Err(e) => {
                println!("  (couldn't run: {e})");
                return None;
            }
        };
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for line in text.lines() {
            println!("  {line}");
        }
        println!("  -> {}", out.status);
        out.status.success().then_some(text)
    }

    fn path(p: &Path) -> &str {
        p.to_str().expect("a UTF-8 temporary path")
    }

    pub fn run() {
        // It adds a keychain to the user's search list and loads a LaunchAgent for a moment:
        // fine on a throwaway runner, not on a developer's Mac.
        if std::env::var_os("CI").is_none() {
            println!("M10-3 spike: runs only in CI (CI is unset)");
            return;
        }
        let dir = std::env::temp_dir().join(format!("jc-m10-3-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("the spike folder");
        println!("== M10-3 spike in {}", dir.display());
        sh("sw_vers", &[]);

        let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/macos");
        let plists_ok = check_templates(&templates);
        let requirement_ok = signing(&dir, &templates);
        let launched = launch_agent(&dir, &templates);

        let _ = fs::remove_dir_all(&dir);
        println!("== templates valid: {plists_ok}");
        println!("== designated requirement stable: {requirement_ok:?}");
        println!("== LaunchAgent started the program: {launched}");
        assert!(plists_ok, "a template isn't a valid property list");
        assert_ne!(
            requirement_ok, None,
            "the two builds couldn't both be signed: see the log above"
        );
        assert_eq!(
            requirement_ok,
            Some(true),
            "the designated requirement changed between two builds"
        );
        assert!(
            launched,
            "the LaunchAgent didn't start the program with --autostart"
        );
    }

    /// Lints both templates with `plutil`.
    fn check_templates(templates: &Path) -> bool {
        println!("== 1. Info.plist and LaunchAgent templates");
        let info = templates.join("Info.plist");
        let agent = templates.join(format!("{BUNDLE_ID}.plist"));
        let ok = sh("plutil", &["-lint", path(&info), path(&agent)]).is_some();
        sh("plutil", &["-p", path(&info)]);
        ok
    }

    /// Makes a self-signed code-signing certificate in a throwaway keychain, signs two
    /// different builds of a bundle with it, and compares their designated requirements.
    /// `None` when the setup failed before both were signed.
    fn signing(dir: &Path, templates: &Path) -> Option<bool> {
        println!("== 2. Self-signed certificate and the designated requirement");
        let key = dir.join("key.pem");
        let cert = dir.join("cert.pem");
        let p12 = dir.join("cert.p12");
        let ext = dir.join("ext.cnf");
        let keychain = dir.join("spike.keychain-db");
        fs::write(
            &ext,
            "[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n\
             [dn]\nCN=JControl Spike Signing\n\
             [ext]\nbasicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\n\
             extendedKeyUsage=critical,codeSigning\n",
        )
        .ok()?;
        sh("openssl", &["version"]);
        sh(
            "openssl",
            &[
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "3650",
                "-keyout",
                path(&key),
                "-out",
                path(&cert),
                "-config",
                path(&ext),
            ],
        )?;
        sh(
            "openssl",
            &[
                "pkcs12",
                "-export",
                "-inkey",
                path(&key),
                "-in",
                path(&cert),
                "-out",
                path(&p12),
                "-passout",
                &format!("pass:{PASSWORD}"),
                "-name",
                CN,
                // macOS's importer reads only the older PKCS#12 ciphers and MAC, which
                // OpenSSL 3 and later no longer write by default.
                "-certpbe",
                "PBE-SHA1-3DES",
                "-keypbe",
                "PBE-SHA1-3DES",
                "-macalg",
                "sha1",
            ],
        )?;
        sh(
            "security",
            &["create-keychain", "-p", PASSWORD, path(&keychain)],
        )?;
        sh(
            "security",
            &["unlock-keychain", "-p", PASSWORD, path(&keychain)],
        )?;
        sh(
            "security",
            &[
                "import",
                path(&p12),
                "-k",
                path(&keychain),
                "-P",
                PASSWORD,
                "-T",
                "/usr/bin/codesign",
            ],
        )?;
        // Lets codesign use the key without a password prompt.
        sh(
            "security",
            &[
                "set-key-partition-list",
                "-S",
                "apple-tool:,apple:,codesign:",
                "-s",
                "-k",
                PASSWORD,
                path(&keychain),
            ],
        );
        // codesign finds an identity only in a keychain on the user's search list.
        let _listed = SearchList::add(&keychain)?;
        sh(
            "security",
            &["find-identity", "-v", "-p", "codesigning", path(&keychain)],
        );
        sh(
            "security",
            &["find-identity", "-p", "codesigning", path(&keychain)],
        );
        let identity = sh(
            "openssl",
            &[
                "x509",
                "-in",
                path(&cert),
                "-noout",
                "-fingerprint",
                "-sha1",
            ],
        )
        .and_then(|t| t.split('=').nth(1).map(|f| f.trim().replace(':', "")))?;

        // Two builds: two different executables, as two releases would be.
        let me = std::env::current_exe().ok()?;
        let first = bundle(dir, "first", &me, templates)?;
        let second = bundle(dir, "second", Path::new("/bin/echo"), templates)?;
        let mut requirements = Vec::new();
        for app in [&first, &second] {
            sh(
                "codesign",
                &[
                    "--force",
                    "--sign",
                    &identity,
                    "--keychain",
                    path(&keychain),
                    "--identifier",
                    BUNDLE_ID,
                    "--options",
                    "runtime",
                    "--timestamp=none",
                    path(app),
                ],
            )?;
            sh(
                "codesign",
                &["--verify", "--deep", "--strict", "--verbose=2", path(app)],
            );
            sh("codesign", &["-d", "--verbose=2", path(app)]);
            let requirement = sh("codesign", &["-d", "-r-", path(app)])?;
            requirements.push(
                requirement
                    .lines()
                    .find(|l| l.starts_with("designated =>"))
                    .unwrap_or_default()
                    .to_owned(),
            );
            sh(
                "spctl",
                &["--assess", "--type", "execute", "--verbose=4", path(app)],
            );
        }
        sh("security", &["delete-keychain", path(&keychain)]);
        println!("first:  {}", requirements[0]);
        println!("second: {}", requirements[1]);
        Some(!requirements[0].is_empty() && requirements[0] == requirements[1])
    }

    /// The user's keychain search list with one more keychain on it, put back on drop.
    struct SearchList(Vec<String>);

    impl SearchList {
        fn add(keychain: &Path) -> Option<Self> {
            let before: Vec<String> = sh("security", &["list-keychains", "-d", "user"])?
                .lines()
                .map(|l| l.trim().trim_matches('"').to_owned())
                .filter(|l| !l.is_empty())
                .collect();
            let mut with: Vec<&str> = vec![path(keychain)];
            with.extend(before.iter().map(String::as_str));
            let mut args = vec!["list-keychains", "-d", "user", "-s"];
            args.extend(with);
            sh("security", &args)?;
            Some(Self(before))
        }
    }

    impl Drop for SearchList {
        fn drop(&mut self) {
            let mut args = vec!["list-keychains", "-d", "user", "-s"];
            args.extend(self.0.iter().map(String::as_str));
            sh("security", &args);
        }
    }

    /// A `.app` bundle named `name` whose executable is a copy of `exe`.
    fn bundle(dir: &Path, name: &str, exe: &Path, templates: &Path) -> Option<PathBuf> {
        let app = dir.join(name).join("JControl.app");
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).ok()?;
        fs::copy(exe, macos.join("jcontrol")).ok()?;
        let info = fs::read_to_string(templates.join("Info.plist")).ok()?;
        fs::write(
            app.join("Contents/Info.plist"),
            info.replace("@VERSION@", "0.0.0"),
        )
        .ok()?;
        Some(app)
    }

    /// Loads the LaunchAgent template into the runner's GUI session, pointing at a script
    /// that leaves a mark, and whether the mark shows the program started with `--autostart`.
    fn launch_agent(dir: &Path, templates: &Path) -> bool {
        println!("== 3. LaunchAgent");
        let mark = dir.join("started");
        let script = dir.join("start.sh");
        let label = format!("{BUNDLE_ID}.spike");
        let Ok(template) = fs::read_to_string(templates.join(format!("{BUNDLE_ID}.plist"))) else {
            return false;
        };
        let _ = fs::write(
            &script,
            format!("#!/bin/sh\necho \"$@\" > '{}'\n", path(&mark)),
        );
        sh("chmod", &["+x", path(&script)]);
        let plist = dir.join(format!("{label}.plist"));
        let _ = fs::write(
            &plist,
            template.replace("@EXECUTABLE@", path(&script)).replace(
                &format!("<string>{BUNDLE_ID}</string>"),
                &format!("<string>{label}</string>"),
            ),
        );
        sh("plutil", &["-lint", path(&plist)]);
        let uid = sh("id", &["-u"])
            .map(|u| u.trim().to_owned())
            .unwrap_or_default();
        let domain = format!("gui/{uid}");
        sh("launchctl", &["bootstrap", &domain, path(&plist)]);
        std::thread::sleep(std::time::Duration::from_secs(3));
        sh("launchctl", &["print", &format!("{domain}/{label}")]);
        let launched = match fs::read_to_string(&mark) {
            Ok(args) => {
                println!("LaunchAgent ran the program with: {}", args.trim());
                args.split_whitespace().any(|a| a == "--autostart")
            }
            Err(e) => {
                println!("LaunchAgent left no mark: {e}");
                false
            }
        };
        sh("launchctl", &["bootout", &format!("{domain}/{label}")]);
        launched
    }
}
