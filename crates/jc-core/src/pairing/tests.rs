use std::collections::HashSet;

use jc_discovery::advert::Sighting;
use jc_discovery::tag::PairingTag;

use super::*;
use crate::settings::MemorySecretStore;

const HOUR: Hour = Hour(500_000);

fn fp(byte: u8) -> Fingerprint {
    Fingerprint([byte; 32])
}

fn pc(byte: u8, name: &str) -> PairedPc {
    PairedPc {
        fingerprint: fp(byte),
        name: name.to_owned(),
        last_address: None,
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
