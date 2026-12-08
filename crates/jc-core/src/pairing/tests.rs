use std::collections::HashSet;

use jc_discovery::advert::Sighting;
use jc_discovery::tag::PairingTag;

use super::*;
use crate::settings::{MemorySecretStore, tag_secret_account};

const HOUR: Hour = Hour(500_000);

fn fp(byte: u8) -> Fingerprint {
    Fingerprint([byte; 32])
}

fn pc(byte: u8, name: &str) -> PairedPc {
    PairedPc {
        fingerprint: fp(byte),
        name: name.to_owned(),
        last_address: None,
        swap_command_ctrl: true,
    }
}

fn store() -> PairingStore {
    PairingStore::new(
        Settings::new("Desk"),
        Arc::new(MemorySecretStore::new()),
        None,
    )
}

fn found_with(tags: Vec<PairingTag>) -> Found {
    Found {
        fullname: String::from("x._jcontrol._udp.local."),
        addresses: HashSet::new(),
        port: 47_100,
        sighting: Sighting::Private { tags },
    }
}

#[test]
fn a_pc_is_pinned_exactly_while_it_is_paired() {
    let store = store();
    assert!(!store.is_pinned(&fp(1)));
    store
        .pair(pc(1, "Laptop"), &TagSecret::from_bytes([9; 32]))
        .expect("pairs");
    assert!(store.is_pinned(&fp(1)));
    assert!(!store.is_pinned(&fp(2)));
    let removed = store.unpair(&fp(1)).expect("unpairs");
    assert_eq!(removed.name, "Laptop");
    assert!(!store.is_pinned(&fp(1)));
    assert!(matches!(
        store.unpair(&fp(1)),
        Err(StoreError::Pairing(PairingError::NotPaired(_)))
    ));
}

#[test]
fn every_change_is_saved_to_the_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("settings.toml");
    let store = PairingStore::new(
        Settings::new("Desk"),
        Arc::new(MemorySecretStore::new()),
        Some(path.clone()),
    );
    store
        .pair(pc(1, "Laptop"), &TagSecret::from_bytes([9; 32]))
        .expect("pairs");
    let address: SocketAddr = "192.168.1.20:47100".parse().expect("address");
    store.set_last_address(&fp(1), address).expect("records");
    let loaded = Settings::load(&path).expect("loads").expect("exists");
    assert_eq!(
        loaded
            .settings
            .paired_pc(&fp(1))
            .and_then(|p| p.last_address),
        Some(address)
    );
    store.unpair(&fp(1)).expect("unpairs");
    let loaded = Settings::load(&path).expect("loads").expect("exists");
    assert!(loaded.settings.paired().is_empty());
}

#[test]
fn the_advert_names_this_pc_only_while_discoverable() {
    let store = store();
    let secret = TagSecret::from_bytes([3; 32]);
    store.pair(pc(1, "Laptop"), &secret).expect("pairs");
    assert_eq!(
        store.advert(fp(7), 47_100, true, HOUR),
        Advert::Discoverable {
            name: String::from("Desk"),
            fingerprint: fp(7),
            port: 47_100,
        }
    );
    assert_eq!(
        store.advert(fp(7), 47_100, false, HOUR),
        Advert::Private {
            port: 47_100,
            tags: vec![PairingTag::of(&secret, HOUR)],
        }
    );
}

#[test]
fn a_tag_is_recognised_only_by_its_pairing() {
    let store = store();
    let ours = TagSecret::from_bytes([3; 32]);
    store.pair(pc(1, "Laptop"), &ours).expect("pairs");
    store
        .pair(pc(2, "Den"), &TagSecret::from_bytes([4; 32]))
        .expect("pairs");
    let theirs = found_with(vec![PairingTag::of(&ours, HOUR)]);
    assert_eq!(store.recognise(&theirs, HOUR), vec![fp(1)]);
    let stranger = found_with(vec![PairingTag::of(&TagSecret::from_bytes([5; 32]), HOUR)]);
    assert!(store.recognise(&stranger, HOUR).is_empty());
}

/// A store whose every save fails: its file would go under a path that is a file.
fn unsavable(
    settings: Settings,
    secrets: Arc<MemorySecretStore>,
) -> (PairingStore, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let blocker = dir.path().join("not-a-dir");
    std::fs::write(&blocker, b"").expect("blocker");
    let store = PairingStore::new(settings, secrets, Some(blocker.join("settings.toml")));
    (store, dir)
}

/// Issue #42 N1: a pairing that can't be saved is undone, so the PC isn't left pinned in
/// memory after the asker was told no.
#[test]
fn a_pairing_that_cant_be_saved_is_undone() {
    let secrets = Arc::new(MemorySecretStore::new());
    let (store, _dir) = unsavable(Settings::new("Desk"), secrets.clone());
    let failed = store.pair(pc(1, "Laptop"), &TagSecret::from_bytes([9; 32]));
    assert!(matches!(failed, Err(StoreError::Save(_))), "{failed:?}");
    assert!(!store.is_pinned(&fp(1)));
    assert!(store.paired().is_empty());
    assert!(matches!(
        store.tag_secret(&fp(1)),
        Err(PairingError::NotPaired(_))
    ));
    assert_eq!(
        secrets.get(&tag_secret_account(&fp(1))).expect("reads"),
        None,
        "its secret went too"
    );
}

#[test]
fn re_pairing_that_cant_be_saved_keeps_the_old_pairing() {
    let secrets = Arc::new(MemorySecretStore::new());
    let old_secret = TagSecret::from_bytes([3; 32]);
    let mut settings = Settings::new("Desk");
    settings
        .pair(pc(1, "Laptop"), &old_secret, secrets.as_ref())
        .expect("pairs");
    let (store, _dir) = unsavable(settings, secrets);
    let failed = store.pair(pc(1, "Renamed"), &TagSecret::from_bytes([9; 32]));
    assert!(matches!(failed, Err(StoreError::Save(_))), "{failed:?}");
    assert_eq!(
        store.paired_pc(&fp(1)).map(|p| p.name),
        Some(String::from("Laptop"))
    );
    assert_eq!(
        store.tag_secret(&fp(1)).expect("secret").as_bytes(),
        old_secret.as_bytes()
    );
}

#[test]
fn renaming_saves_and_refuses_a_bad_name() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("settings.toml");
    let store = PairingStore::new(
        Settings::new("Desk"),
        Arc::new(MemorySecretStore::new()),
        Some(path.clone()),
    );
    store.set_name("  Office-PC ").expect("renames");
    assert_eq!(store.name(), "Office-PC");
    let loaded = Settings::load(&path).expect("loads").expect("exists");
    assert_eq!(loaded.settings.name, "Office-PC");

    assert!(matches!(store.set_name("   "), Err(StoreError::Name)));
    let long = "x".repeat(MAX_NAME_LEN + 1);
    assert!(matches!(store.set_name(&long), Err(StoreError::Name)));
    assert_eq!(store.name(), "Office-PC");
}

#[test]
fn a_rename_that_cant_be_saved_keeps_the_old_name() {
    let (store, _dir) = unsavable(Settings::new("Desk"), Arc::new(MemorySecretStore::new()));
    assert!(matches!(store.set_name("Laptop"), Err(StoreError::Save(_))));
    assert_eq!(store.name(), "Desk");
}

/// Only machines of network agents approved on this PC pass the handshake, and only while
/// this PC allows agents and network agents (ADR-0024).
#[test]
fn agent_machines_are_pins_only_for_agents_here_while_the_network_switch_is_on() {
    use crate::settings::{AgentMachine, AgentSwitches, PairedAgent};
    use jc_net::transport::Pins as _;

    let store = store();
    let (me, other_pc, mine, theirs) = (fp(1), fp(2), fp(0x33), fp(0x55));
    for (agent, pc, machine) in [(fp(0x44), me, mine), (fp(0x66), other_pc, theirs)] {
        store
            .pair_agent(PairedAgent {
                fingerprint: agent,
                name: String::from("JBrain"),
                pc,
                pc_name: String::from("Desk"),
                launcher: None,
                machine: Some(AgentMachine {
                    fingerprint: machine,
                    name: String::from("jbrain"),
                    address: String::from("192.168.1.40"),
                }),
            })
            .expect("paired");
    }
    assert!(!store.is_agent_machine(&mine, &me), "switches off");
    let on = AgentSwitches {
        allow: true,
        network: true,
        ..AgentSwitches::default()
    };
    store.set_agent_switches(on).expect("saved");
    assert!(store.is_agent_machine(&mine, &me));
    assert!(
        !store.is_agent_machine(&theirs, &me),
        "an agent approved on another PC connects only to that PC"
    );
    assert!(!store.is_pinned(&mine), "a machine is not a PC");
    store
        .set_agent_switches(AgentSwitches {
            network: false,
            ..on
        })
        .expect("saved");
    assert!(!store.is_agent_machine(&mine, &me), "network switch off");
}

#[test]
fn the_command_ctrl_switch_is_saved_and_kept_when_the_save_fails() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("settings.toml");
    let store = PairingStore::new(
        Settings::new("Desk"),
        Arc::new(MemorySecretStore::new()),
        Some(path.clone()),
    );
    store
        .pair(pc(1, "Laptop"), &TagSecret::from_bytes([9; 32]))
        .expect("pairs");
    store.set_command_ctrl_swap(&fp(1), false).expect("saves");
    let loaded = Settings::load(&path).expect("loads").expect("exists");
    assert_eq!(
        loaded
            .settings
            .paired_pc(&fp(1))
            .map(|p| p.swap_command_ctrl),
        Some(false)
    );
    assert!(matches!(
        store.set_command_ctrl_swap(&fp(2), false),
        Err(StoreError::Pairing(PairingError::NotPaired(_)))
    ));

    let secrets = Arc::new(MemorySecretStore::new());
    let mut settings = Settings::new("Desk");
    settings
        .pair(
            pc(1, "Laptop"),
            &TagSecret::from_bytes([3; 32]),
            secrets.as_ref(),
        )
        .expect("pairs");
    let (store, _dir) = unsavable(settings, secrets);
    assert!(matches!(
        store.set_command_ctrl_swap(&fp(1), false),
        Err(StoreError::Save(_))
    ));
    assert_eq!(
        store.paired_pc(&fp(1)).map(|p| p.swap_command_ctrl),
        Some(true)
    );
}
