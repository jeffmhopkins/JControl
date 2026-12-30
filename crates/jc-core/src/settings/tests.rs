use super::*;

fn fp(digit: char) -> Fingerprint {
    let nibble = u8::try_from(digit.to_digit(16).expect("a hex digit")).expect("small");
    Fingerprint([nibble << 4 | nibble; 32])
}

fn pc(digit: char, name: &str) -> PairedPc {
    PairedPc {
        fingerprint: fp(digit),
        name: name.to_owned(),
        last_address: None,
        swap_command_ctrl: true,
    }
}

const SECRET: TagSecret = TagSecret::from_bytes([7; TAG_SECRET_LEN]);

/// A store whose every call fails, to check the settings are left unchanged.
struct BrokenStore;

impl SecretStore for BrokenStore {
    fn get(&self, _: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Err(SecretStoreError::Unavailable("down".into()))
    }
    fn set(&self, _: &str, _: &[u8]) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable("down".into()))
    }
    fn delete(&self, _: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable("down".into()))
    }
}

#[test]
fn fingerprints_are_64_hex_digits_stored_lowercase() {
    let entry = |fingerprint: &str| {
        format!(
            "schema = {SETTINGS_SCHEMA}\nname = \"Desk\"\n[[paired]]\nfingerprint = \"{fingerprint}\"\nname = \"Laptop\"\n"
        )
    };
    let loaded = Settings::from_toml(&entry(&"AB".repeat(32))).expect("parses");
    assert_eq!(
        loaded.settings.paired()[0].fingerprint,
        Fingerprint([0xab; 32])
    );
    let text = loaded.settings.to_toml().expect("encodes");
    assert!(text.contains(&"ab".repeat(32)), "{text}");
    for bad in ["", "ab", &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
        assert!(
            matches!(
                Settings::from_toml(&entry(bad)),
                Err(InvalidSettings::Toml(_))
            ),
            "{bad}"
        );
    }
}

#[test]
fn toml_round_trips_with_schema_first() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    settings
        .set_last_address(&fp('a'), "192.168.1.20:47100".parse().expect("addr"))
        .expect("sets");
    settings
        .pair(pc('b', "Den"), &SECRET, &store)
        .expect("pairs");

    let text = settings.to_toml().expect("encodes");
    assert!(
        text.starts_with(&format!("schema = {SETTINGS_SCHEMA}\n")),
        "{text}"
    );
    assert!(
        text.contains("last_address = \"192.168.1.20:47100\""),
        "{text}"
    );
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.settings, settings);
    assert_eq!(loaded.migrated_from, None);
}

#[test]
fn the_file_never_holds_the_secret() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(
            pc('a', "Laptop"),
            &TagSecret::from_bytes([0x5a; TAG_SECRET_LEN]),
            &store,
        )
        .expect("pairs");
    let text = settings.to_toml().expect("encodes");
    assert!(!text.to_lowercase().contains("5a5a"), "{text}");
    assert!(!text.contains("secret"), "{text}");
}

#[test]
fn hand_written_file_loads() {
    let text = format!(
        "schema = {SETTINGS_SCHEMA}\nname = \"Desk\"\n\n[[paired]]\nfingerprint = \"{}\"\nname = \"Laptop\"\n",
        "C".repeat(64)
    );
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.settings.name, "Desk");
    assert_eq!(loaded.settings.paired(), &[pc('c', "Laptop")]);
}

#[test]
fn a_file_with_nothing_paired_loads() {
    let text = format!("schema = {SETTINGS_SCHEMA}\nname = \"Desk\"\n");
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.settings, Settings::new("Desk"));
}

#[test]
fn bad_files_are_refused() {
    let newer = SETTINGS_SCHEMA + 1;
    let dup = format!(
        "schema = {SETTINGS_SCHEMA}\nname = \"D\"\n[[paired]]\nfingerprint = \"{0}\"\nname = \"x\"\n[[paired]]\nfingerprint = \"{0}\"\nname = \"y\"\n",
        "a".repeat(64)
    );
    let bad_fp = format!(
        "schema = {SETTINGS_SCHEMA}\nname = \"D\"\n[[paired]]\nfingerprint = \"zz\"\nname = \"x\"\n"
    );
    let cases: [(&str, String); 6] = [
        ("not toml", "name = ".to_owned()),
        ("no schema", "name = \"D\"\n".to_owned()),
        ("newer", format!("schema = {newer}\nname = \"D\"\n")),
        ("no name", format!("schema = {SETTINGS_SCHEMA}\n")),
        ("duplicate", dup),
        ("bad fingerprint", bad_fp),
    ];
    for (what, text) in cases {
        let err = Settings::from_toml(&text).expect_err(what);
        match what {
            "no schema" => assert!(matches!(err, InvalidSettings::MissingSchema)),
            "newer" => assert!(matches!(err, InvalidSettings::NewerSchema { .. })),
            "duplicate" => assert!(matches!(err, InvalidSettings::DuplicatePairing(_))),
            _ => assert!(matches!(err, InvalidSettings::Toml(_)), "{what}: {err:?}"),
        }
    }
}

#[test]
fn save_then_load_through_a_new_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nested").join(SETTINGS_FILE);
    assert!(Settings::load(&path).expect("loads").is_none());

    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    settings.save(&path).expect("saves");
    settings.name = "Desk 2".to_owned();
    settings.save(&path).expect("saves over");

    let loaded = Settings::load(&path).expect("loads").expect("present");
    assert_eq!(loaded.settings, settings);
    let leftovers: Vec<_> = fs::read_dir(path.parent().expect("parent"))
        .expect("lists")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(leftovers, [std::ffi::OsString::from(SETTINGS_FILE)]);
}

#[test]
fn a_refused_file_is_left_untouched() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(SETTINGS_FILE);
    let text = format!(
        "schema = {}\nname = \"Newer\"\nlayout = 1\n",
        SETTINGS_SCHEMA + 1
    );
    fs::write(&path, &text).expect("writes");
    let err = Settings::load(&path).expect_err("refused");
    assert!(matches!(
        err,
        SettingsError::Invalid {
            source: InvalidSettings::NewerSchema { .. },
            ..
        }
    ));
    assert_eq!(fs::read_to_string(&path).expect("reads"), text);
}

#[test]
fn pairing_stores_the_secret_and_reads_it_back() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    assert_eq!(
        settings.tag_secret(&fp('a'), &store).expect("secret"),
        SECRET
    );
    assert_eq!(
        store
            .get(&format!("pairing-tag:{}", "a".repeat(64)))
            .expect("reads"),
        Some(SECRET.as_bytes().to_vec())
    );
}

#[test]
fn pairing_again_replaces_in_place() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    settings
        .pair(pc('b', "Den"), &SECRET, &store)
        .expect("pairs");
    let fresh = TagSecret::from_bytes([9; TAG_SECRET_LEN]);
    settings
        .pair(pc('a', "Laptop 2"), &fresh, &store)
        .expect("re-pairs");
    assert_eq!(settings.paired(), &[pc('a', "Laptop 2"), pc('b', "Den")]);
    assert_eq!(
        settings.tag_secret(&fp('a'), &store).expect("secret"),
        fresh
    );
    assert_eq!(store.len(), 2);
}

#[test]
fn unpairing_removes_the_entry_and_the_secret() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    assert_eq!(
        settings.unpair(&fp('a'), &store).expect("unpairs"),
        pc('a', "Laptop")
    );
    assert!(settings.paired().is_empty());
    assert!(store.is_empty());
    assert!(matches!(
        settings.unpair(&fp('a'), &store),
        Err(PairingError::NotPaired(_))
    ));
}

#[test]
fn a_failing_store_leaves_the_settings_unchanged() {
    let good = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &good)
        .expect("pairs");
    let before = settings.clone();

    assert!(matches!(
        settings.pair(pc('b', "Den"), &SECRET, &BrokenStore),
        Err(PairingError::Store(_))
    ));
    assert!(matches!(
        settings.unpair(&fp('a'), &BrokenStore),
        Err(PairingError::Store(_))
    ));
    assert_eq!(settings, before);
}

#[test]
fn tag_secret_needs_a_pairing_and_a_valid_secret() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    assert!(matches!(
        settings.tag_secret(&fp('a'), &store),
        Err(PairingError::NotPaired(_))
    ));
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    let account = tag_secret_account(&fp('a'));
    store.set(&account, b"short").expect("writes");
    assert!(matches!(
        settings.tag_secret(&fp('a'), &store),
        Err(PairingError::BadSecret(_))
    ));
    store.delete(&account).expect("deletes");
    assert!(matches!(
        settings.tag_secret(&fp('a'), &store),
        Err(PairingError::NoSecret(_))
    ));
}

#[test]
fn peer_name_and_address_need_a_pairing() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    let addr: SocketAddr = "[fe80::1]:47100".parse().expect("addr");
    assert!(matches!(
        settings.set_last_address(&fp('a'), addr),
        Err(PairingError::NotPaired(_))
    ));
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    settings.set_last_address(&fp('a'), addr).expect("sets");
    settings
        .set_paired_name(&fp('a'), "Laptop 2")
        .expect("renames");
    let entry = settings.paired_pc(&fp('a')).expect("paired");
    assert_eq!(entry.last_address, Some(addr));
    assert_eq!(entry.name, "Laptop 2");
}

#[test]
fn error_messages_carry_no_secret() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    store
        .set(&tag_secret_account(&fp('a')), &[0x5a; 3])
        .expect("writes");
    let err = settings.tag_secret(&fp('a'), &store).expect_err("bad");
    let shown = format!("{err} {err:?}");
    assert!(!shown.contains("90"), "{shown}"); // 0x5a as decimal
    assert!(!shown.to_lowercase().contains("5a"), "{shown}");
}

fn one_monitor() -> jc_proto::msg::Monitors {
    jc_proto::msg::Monitors(vec![jc_proto::msg::Monitor {
        name: "Panel".to_owned(),
        origin: jc_proto::msg::Position { x: 0, y: 0 },
        width: 1920,
        height: 1080,
        orientation: jc_proto::msg::Orientation::Landscape,
        primary: true,
        scale_percent: 100,
    }])
}

#[test]
fn the_layout_round_trips_through_the_file() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    settings.layout.set_monitors(&fp('d'), one_monitor());
    settings.layout.set_monitors(&fp('a'), one_monitor());

    let text = settings.to_toml().expect("encodes");
    assert!(text.contains("[[layout.pc]]"), "{text}");
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.settings, settings);
    assert_eq!(loaded.settings.layout.pcs().len(), 2);
}

#[test]
fn a_file_without_a_layout_loads_an_empty_one_and_writes_none() {
    let text = format!("schema = {SETTINGS_SCHEMA}\nname = \"Desk\"\n");
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert!(loaded.settings.layout.is_empty());
    assert!(
        !loaded
            .settings
            .to_toml()
            .expect("encodes")
            .contains("layout")
    );
}

#[test]
fn unpairing_drops_the_pc_from_the_layout() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc('a', "Laptop"), &SECRET, &store)
        .expect("pairs");
    settings.layout.set_monitors(&fp('d'), one_monitor());
    settings.layout.set_monitors(&fp('a'), one_monitor());

    settings.unpair(&fp('a'), &store).expect("unpairs");
    assert!(settings.layout.pc(&fp('a')).is_none());
    assert!(settings.layout.pc(&fp('d')).is_some());
}

#[test]
fn a_layout_listing_a_pc_twice_is_refused() {
    let one = format!(
        "[[layout.pc]]\nfingerprint = \"{}\"\nx = 0\ny = 0\n",
        "a".repeat(64)
    );
    let text = format!("schema = {SETTINGS_SCHEMA}\nname = \"Desk\"\n\n{one}{one}");
    assert!(matches!(
        Settings::from_toml(&text),
        Err(InvalidSettings::Toml(_))
    ));
}

#[test]
fn a_schema_2_file_without_a_layout_migrates_forward() {
    let text = format!(
        "schema = 2\nname = \"Desk\"\n\n[[paired]]\nfingerprint = \"{}\"\nname = \"Laptop\"\n",
        "a".repeat(64)
    );
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.migrated_from, Some(2));
    assert!(loaded.settings.layout.is_empty());
    assert_eq!(loaded.settings.paired(), &[pc('a', "Laptop")]);
}

fn paired_agent(digit: char, name: &str) -> PairedAgent {
    PairedAgent {
        fingerprint: fp(digit),
        name: name.to_owned(),
        pc: fp('e'),
        pc_name: "Desk".to_owned(),
        launcher: None,
        machine: None,
    }
}

#[test]
fn agents_are_off_and_left_out_of_the_file_on_install() {
    let settings = Settings::new("Desk");
    assert_eq!(settings.agents, AgentSettings::default());
    let text = settings.to_toml().expect("encodes");
    assert!(!text.contains("agents"), "{text}");
}

#[test]
fn agent_settings_round_trip() {
    let mut settings = Settings::new("Desk");
    settings.agents.switches = AgentSwitches {
        allow: true,
        screenshots: true,
        mouse: false,
        keyboard: true,
        other_pcs: false,
        clipboard: true,
        files: false,
        network: false,
    };
    settings.agents.pair(paired_agent('a', "Claude Desktop"));
    settings.agents.pair(paired_agent('b', "Claude Code"));

    let text = settings.to_toml().expect("encodes");
    assert!(text.contains("[agents]"), "{text}");
    assert!(text.contains("[[agents.paired]]"), "{text}");
    assert!(
        text.contains(&format!("pc = \"{}\"", "e".repeat(64))),
        "{text}"
    );
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.settings, settings);
}

#[test]
fn a_file_from_before_agents_loads_with_everything_off() {
    // Schema 4 had no agent settings; adding them needs no migration step.
    let text = "schema = 4\nname = \"Desk\"\n";
    let loaded = Settings::from_toml(text).expect("decodes");
    assert_eq!(loaded.settings, Settings::new("Desk"));
    assert_eq!(
        loaded.migrated_from,
        (SETTINGS_SCHEMA > 4).then_some(4),
        "migrated only once the schema moved past 4"
    );
}

#[test]
fn a_hand_written_agents_table_fills_missing_switches_with_off() {
    let text = format!(
        "schema = {SETTINGS_SCHEMA}\nname = \"Desk\"\n[agents]\nallow = true\n[[agents.paired]]\nfingerprint = \"{}\"\nname = \"Claude\"\npc = \"{}\"\npc_name = \"Laptop\"\n",
        "A".repeat(64),
        "b".repeat(64)
    );
    let agents = Settings::from_toml(&text).expect("decodes").settings.agents;
    assert_eq!(
        agents.switches,
        AgentSwitches {
            allow: true,
            ..AgentSwitches::default()
        }
    );
    assert_eq!(
        agents.paired(),
        &[PairedAgent {
            fingerprint: fp('a'),
            name: "Claude".to_owned(),
            pc: fp('b'),
            pc_name: "Laptop".to_owned(),
            launcher: None,
            machine: None,
        }]
    );
}

#[test]
fn a_duplicate_agent_is_refused() {
    let entry = format!(
        "[[agents.paired]]\nfingerprint = \"{}\"\nname = \"x\"\npc = \"{}\"\npc_name = \"D\"\n",
        "a".repeat(64),
        "b".repeat(64)
    );
    let text = format!("schema = {SETTINGS_SCHEMA}\nname = \"D\"\n{entry}{entry}");
    assert!(matches!(
        Settings::from_toml(&text),
        Err(InvalidSettings::DuplicateAgent(fingerprint)) if fingerprint == fp('a')
    ));
}

#[test]
fn the_landing_folder_round_trips_through_the_file() {
    let dir = tempfile::tempdir().expect("scratch folder");
    let mut settings = Settings::new("Desk");
    settings.transfers.landing = Some(dir.path().join("Inbox"));

    let text = settings.to_toml().expect("encodes");
    assert!(text.contains("[transfers]"), "{text}");
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.settings, settings);
}

#[test]
fn a_file_without_a_landing_folder_keeps_the_default_and_writes_none() {
    let text = format!("schema = {SETTINGS_SCHEMA}\nname = \"Desk\"\n");
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.settings.transfers.landing, None);
    assert!(
        !loaded
            .settings
            .to_toml()
            .expect("encodes")
            .contains("transfers")
    );
}

#[test]
fn the_store_saves_the_landing_folder() {
    let dir = tempfile::tempdir().expect("scratch folder");
    let path = dir.path().join(SETTINGS_FILE);
    let store = crate::pairing::PairingStore::new(
        Settings::new("Desk"),
        std::sync::Arc::new(MemorySecretStore::new()),
        Some(path.clone()),
    );
    assert_eq!(store.landing_folder(), None);
    let inbox = dir.path().join("Inbox");
    store.set_landing_folder(inbox.clone()).expect("saves");
    assert_eq!(store.landing_folder(), Some(inbox.clone()));
    let loaded = Settings::load(&path).expect("reads").expect("exists");
    assert_eq!(loaded.settings.transfers.landing, Some(inbox));
}

#[test]
fn a_schema_7_agent_loads_without_a_launcher() {
    // Schema 8 added the launcher an agent paired here is bound to (M9-9); an older entry
    // has none, so the agent pairs again once.
    let text = format!(
        "schema = 7\nname = \"Desk\"\n[[agents.paired]]\nfingerprint = \"{}\"\nname = \"Claude\"\npc = \"{}\"\npc_name = \"Desk\"\n",
        "a".repeat(64),
        "e".repeat(64)
    );
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert_eq!(loaded.migrated_from, Some(7));
    assert_eq!(
        loaded.settings.agents.paired(),
        &[paired_agent('a', "Claude")]
    );
}

#[test]
fn the_command_ctrl_switch_is_on_and_left_out_of_the_file_until_turned_off() {
    let store = MemorySecretStore::new();
    let mut settings = Settings::new("Desk");
    settings
        .pair(PairedPc::new(fp('a'), "Laptop"), &SECRET, &store)
        .expect("pairs");
    assert!(settings.paired()[0].swap_command_ctrl);
    let text = settings.to_toml().expect("encodes");
    assert!(!text.contains("swap_command_ctrl"), "{text}");

    settings
        .set_command_ctrl_swap(&fp('a'), false)
        .expect("sets");
    let text = settings.to_toml().expect("encodes");
    assert!(text.contains("swap_command_ctrl = false"), "{text}");
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert!(!loaded.settings.paired()[0].swap_command_ctrl);
    assert!(matches!(
        settings.set_command_ctrl_swap(&fp('b'), false),
        Err(PairingError::NotPaired(_))
    ));
}

#[test]
fn a_file_from_before_the_command_ctrl_switch_loads_with_it_on() {
    let text = format!(
        "schema = 9\nname = \"Desk\"\n[[paired]]\nfingerprint = \"{}\"\nname = \"Laptop\"\n",
        "a".repeat(64)
    );
    let loaded = Settings::from_toml(&text).expect("decodes");
    assert!(loaded.settings.paired()[0].swap_command_ctrl);
}
