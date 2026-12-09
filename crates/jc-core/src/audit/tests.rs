use super::*;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn at(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
}

fn entry(time: SystemTime, action: AuditAction, outcome: AuditOutcome) -> AuditEntry {
    AuditEntry {
        time,
        agent: Fingerprint([0xa1; 32]),
        agent_name: "Claude Desktop".to_owned(),
        source_pc: Fingerprint([0xb2; 32]),
        action,
        target: AuditTarget {
            pc: Fingerprint([0xc3; 32]),
            monitor: Some(1),
        },
        outcome,
        machine: None,
    }
}

fn every_kind() -> Vec<AuditEntry> {
    let actions = [
        AuditAction::ListPcs,
        AuditAction::ListMonitors,
        AuditAction::Screenshot { size: None },
        AuditAction::Screenshot {
            size: Some(ImageSize {
                width: 2560,
                height: 1440,
            }),
        },
        AuditAction::MouseMove,
        AuditAction::MouseClick,
        AuditAction::MouseDrag,
        AuditAction::Scroll,
        AuditAction::KeyPress,
        AuditAction::TypeText { chars: 42 },
        AuditAction::Connect,
        AuditAction::SetClipboard { chars: 9 },
        AuditAction::SetClipboardImage { size: None },
        AuditAction::SetClipboardImage {
            size: Some(ImageSize {
                width: 640,
                height: 480,
            }),
        },
        AuditAction::SendFile {
            bytes: 10 * 1024 * 1024 * 1024,
        },
        AuditAction::ListWindows { count: None },
        AuditAction::ListWindows { count: Some(12) },
        AuditAction::ScreenshotWindow { size: None },
        AuditAction::ScreenshotWindow {
            size: Some(ImageSize {
                width: 1296,
                height: 736,
            }),
        },
        AuditAction::FocusWindow,
    ];
    let outcomes = [
        AuditOutcome::Done,
        AuditOutcome::Refused(AgentSwitch::Allow),
        AuditOutcome::Refused(AgentSwitch::Screenshots),
        AuditOutcome::Refused(AgentSwitch::Mouse),
        AuditOutcome::Refused(AgentSwitch::Keyboard),
        AuditOutcome::Refused(AgentSwitch::OtherPcs),
        AuditOutcome::Refused(AgentSwitch::Clipboard),
        AuditOutcome::Refused(AgentSwitch::Files),
        AuditOutcome::NotApproved,
        AuditOutcome::Failed,
        AuditOutcome::WrongLauncher,
        AuditOutcome::Refused(AgentSwitch::Network),
        AuditOutcome::WrongMachine,
        AuditOutcome::WrongVersion,
    ];
    let mut entries = Vec::new();
    let mut millis = 1_765_000_000_000;
    for action in actions {
        for outcome in outcomes {
            entries.push(entry(at(millis), action, outcome));
            millis += 1;
        }
    }
    entries
}

#[test]
fn every_kind_of_entry_round_trips_through_one_line() {
    for e in every_kind() {
        let text = line::encode(&e);
        assert!(text.ends_with('\n'), "{text}");
        assert_eq!(text.matches('\n').count(), 1, "{text}");
        assert_eq!(line::decode(text.trim_end_matches('\n')), Some(e), "{text}");
    }
}

#[test]
fn a_network_agents_entry_names_its_machine_and_address_and_old_lines_still_read() {
    let mut e = entry(at(6), AuditAction::MouseMove, AuditOutcome::Done);
    let local = line::encode(&e);
    e.machine = Some(AuditMachine {
        name: "jb\train\t".to_owned(),
        address: "fe80::1%eth0".to_owned(),
    });
    let text = line::encode(&e);
    assert_eq!(text.matches('\n').count(), 1, "{text}");
    assert_eq!(text.matches('\t').count(), 9, "{text}");
    assert!(text.starts_with(local.trim_end_matches('\n')), "{text}");
    assert_eq!(line::decode(text.trim_end_matches('\n')), Some(e));
    // A machine name without its address is not a whole line.
    let torn = format!("{}\tjbrain", local.trim_end_matches('\n'));
    assert_eq!(line::decode(&torn), None);
}

#[test]
fn a_name_with_tabs_newlines_and_backslashes_stays_on_one_line() {
    let mut e = entry(at(5), AuditAction::MouseMove, AuditOutcome::Done);
    e.agent_name = "a\tb\nc\r\\d\\t".to_owned();
    e.target.monitor = None;
    let text = line::encode(&e);
    assert_eq!(text.matches('\n').count(), 1, "{text}");
    assert_eq!(text.matches('\t').count(), 7, "{text}");
    assert_eq!(line::decode(text.trim_end_matches('\n')), Some(e));
}

#[test]
fn bad_lines_are_not_entries() {
    let good = line::encode(&entry(at(9), AuditAction::Scroll, AuditOutcome::Done));
    let good = good.trim_end_matches('\n');
    assert!(line::decode(good).is_some());
    let cut = &good[..good.len() - 3];
    let extra = format!("{good}\tmore");
    let fields: Vec<&str> = good.split('\t').collect();
    let with = |i: usize, value: &str| {
        let mut f = fields.clone();
        f[i] = value;
        f.join("\t")
    };
    for bad in [
        String::new(),
        cut.to_owned(),
        extra,
        with(0, "soon"),
        with(1, "abc"),
        with(2, "bad\\x"),
        with(4, "teleport"),
        with(4, "scroll:3"),
        with(4, "screenshot:12"),
        with(4, "type_text"),
        with(4, "send_file"),
        with(4, "set_clipboard:x"),
        with(4, "list_windows:many"),
        with(4, "screenshot_window:wide"),
        with(4, "focus_window:3"),
        with(6, "first"),
        with(7, "refused:wifi"),
    ] {
        assert_eq!(line::decode(&bad), None, "{bad}");
    }
}

#[test]
fn the_log_never_holds_typed_text_or_pixels() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = AuditLog::at(dir.path().join(AUDIT_FILE));
    log.append(&entry(
        at(1),
        AuditAction::TypeText { chars: 11 },
        AuditOutcome::Done,
    ))
    .expect("appends");
    let text = fs::read_to_string(log.path()).expect("reads");
    // Only the count is there: an entry has no field that could carry the text or an image.
    assert!(text.contains("\ttype_text:11\t"), "{text}");
}

#[test]
fn append_creates_the_folder_and_adds_lines_in_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = AuditLog::at(dir.path().join("nested").join(AUDIT_FILE));
    assert_eq!(log.entries().expect("reads"), []);
    let entries = every_kind();
    for e in &entries {
        log.append(e).expect("appends");
    }
    assert_eq!(log.entries().expect("reads"), entries);
    let latest = log.latest(3).expect("reads");
    let newest: Vec<_> = entries.iter().rev().take(3).cloned().collect();
    assert_eq!(latest, newest);
    assert_eq!(log.latest(1000).expect("reads").len(), entries.len());
}

#[cfg(unix)]
#[test]
fn the_log_is_readable_by_its_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("tempdir");
    let log = AuditLog::at(dir.path().join(AUDIT_FILE));
    log.append(&entry(at(1), AuditAction::ListPcs, AuditOutcome::Done))
        .expect("appends");
    let mode = fs::metadata(log.path()).expect("stat").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_torn_line_is_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = AuditLog::at(dir.path().join(AUDIT_FILE));
    let first = entry(at(1), AuditAction::ListPcs, AuditOutcome::Done);
    let second = entry(at(2), AuditAction::KeyPress, AuditOutcome::Failed);
    let torn = line::encode(&first);
    fs::write(
        log.path(),
        format!("{}\n{}", &torn[..torn.len() / 2], line::encode(&second)),
    )
    .expect("writes");
    assert_eq!(log.entries().expect("reads"), [second]);
}

#[test]
fn prune_deletes_entries_older_than_30_days_and_unreadable_lines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = AuditLog::at(dir.path().join(AUDIT_FILE));
    let now = SystemTime::UNIX_EPOCH + 100 * DAY;
    let old = entry(
        now - RETENTION - Duration::from_millis(1),
        AuditAction::Scroll,
        AuditOutcome::Done,
    );
    let edge = entry(now - RETENTION, AuditAction::MouseMove, AuditOutcome::Done);
    let new = entry(now - DAY, AuditAction::ListPcs, AuditOutcome::NotApproved);
    let text = format!(
        "{}garbage\n{}{}",
        line::encode(&old),
        line::encode(&edge),
        line::encode(&new)
    );
    fs::write(log.path(), text).expect("writes");

    assert_eq!(log.prune(now).expect("prunes"), 2);
    assert_eq!(log.entries().expect("reads"), [edge.clone(), new.clone()]);
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .expect("lists")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(leftovers, [std::ffi::OsString::from(AUDIT_FILE)]);

    // Nothing more to remove: the file is left as it is.
    let before = fs::read_to_string(log.path()).expect("reads");
    assert_eq!(log.prune(now).expect("prunes"), 0);
    assert_eq!(fs::read_to_string(log.path()).expect("reads"), before);
}

#[test]
fn prune_of_a_missing_log_does_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = AuditLog::at(dir.path().join(AUDIT_FILE));
    assert_eq!(log.prune(SystemTime::now()).expect("prunes"), 0);
    assert!(!log.path().exists());
}

#[test]
fn an_unreadable_log_is_an_error_naming_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    // A folder where the file should be can't be read as text.
    let log = AuditLog::at(dir.path());
    assert!(matches!(log.entries(), Err(AuditError::Read { path, .. }) if path == dir.path()));
    assert!(matches!(
        log.append(&entry(at(1), AuditAction::ListPcs, AuditOutcome::Done)),
        Err(AuditError::Write { .. })
    ));
}
