//! Advertisements round-trip through the DNS-SD record a browser resolves, and carry only
//! what R-NET-001 allows. Hermetic: no daemon, no network, fixed hours (R-TEST-002).

use jc_discovery::advert::{
    Advert, Found, Identity, MAX_NAME_LEN, MAX_TAGS, SERVICE_TYPE, Sighting,
};
use jc_discovery::error::Error;
use jc_discovery::service::Event;
use jc_discovery::tag::Hour;
use jc_proto::{Fingerprint, TagSecret};
use mdns_sd::ServiceEvent;

const FP: Fingerprint = Fingerprint([0xab; 32]);
const NOW: Hour = Hour(500_000);

fn identity() -> Identity {
    Identity::from_bytes([1, 2, 3, 4, 5, 6, 7, 8])
}

fn resolve(advert: &Advert) -> Found {
    let info = advert.service_info(&identity()).expect("service info");
    let event = ServiceEvent::ServiceResolved(Box::new(info.as_resolved_service()));
    match Event::from_mdns(event) {
        Some(Event::Found(found)) => found,
        other => panic!("expected Found, got {other:?}"),
    }
}

fn txt_text(advert: &Advert) -> String {
    advert
        .txt()
        .expect("txt")
        .into_iter()
        .map(|(k, v)| format!("{k}={v};"))
        .collect()
}

#[test]
fn discoverable_round_trips_name_fingerprint_and_port() {
    let advert = Advert::Discoverable {
        name: "Office-PC".to_owned(),
        fingerprint: FP,
        port: 47_001,
    };
    let found = resolve(&advert);
    assert_eq!(found.port, 47_001);
    assert_eq!(found.fullname, format!("0102030405060708.{SERVICE_TYPE}"));
    assert_eq!(
        found.sighting,
        Sighting::Discoverable {
            name: "Office-PC".to_owned(),
            fingerprint: FP,
        }
    );
}

#[test]
fn private_carries_no_name_or_fingerprint() {
    let secrets = [
        TagSecret::from_bytes([1; 32]),
        TagSecret::from_bytes([2; 32]),
    ];
    let advert = Advert::private(47_001, &secrets, NOW);
    let txt = txt_text(&advert);
    assert!(!txt.contains("n="), "{txt}");
    assert!(!txt.contains("fp="), "{txt}");
    assert!(!txt.contains(&"ab".repeat(32)), "{txt}");
    let found = resolve(&advert);
    assert_eq!(found.port, 47_001);
    let Sighting::Private { tags } = &found.sighting else {
        panic!("expected a private sighting");
    };
    assert_eq!(tags.len(), 2);
}

#[test]
fn identity_names_nothing_about_the_pc() {
    let advert = Advert::Discoverable {
        name: "Office-PC".to_owned(),
        fingerprint: FP,
        port: 1,
    };
    let info = advert.service_info(&identity()).expect("service info");
    assert!(!info.get_fullname().contains("Office"));
    assert!(!info.get_hostname().contains("Office"));
    assert_eq!(info.get_hostname(), "jc-0102030405060708.local.");
}

#[test]
fn random_identities_differ() {
    assert_ne!(Identity::random().unwrap(), Identity::random().unwrap());
}

#[test]
fn a_paired_pc_recognises_its_peer_and_no_other() {
    let ours = TagSecret::from_bytes([1; 32]);
    let theirs_with_someone_else = TagSecret::from_bytes([2; 32]);
    let advert = Advert::private(9, [&theirs_with_someone_else, &ours], NOW);
    let found = resolve(&advert);

    let unrelated = TagSecret::from_bytes([3; 32]);
    let known = [("peer-a", &ours), ("peer-b", &unrelated)];
    assert_eq!(found.sighting.recognise(known, NOW), vec!["peer-a"]);
    // An hour of clock skew either way still matches; two hours do not.
    assert_eq!(
        found.sighting.recognise(known, Hour(NOW.0 + 1)),
        vec!["peer-a"]
    );
    assert!(found.sighting.recognise(known, Hour(NOW.0 + 2)).is_empty());
}

#[test]
fn a_discoverable_sighting_recognises_no_one() {
    let secret = TagSecret::from_bytes([1; 32]);
    let found = resolve(&Advert::Discoverable {
        name: "X".to_owned(),
        fingerprint: FP,
        port: 1,
    });
    assert!(found.sighting.recognise([((), &secret)], NOW).is_empty());
}

#[test]
fn limits_are_enforced() {
    let long = Advert::Discoverable {
        name: "x".repeat(MAX_NAME_LEN + 1),
        fingerprint: FP,
        port: 1,
    };
    assert!(matches!(long.txt(), Err(Error::NameLength { .. })));
    let empty = Advert::Discoverable {
        name: String::new(),
        fingerprint: FP,
        port: 1,
    };
    assert!(matches!(empty.txt(), Err(Error::NameLength { len: 0 })));

    let secrets: Vec<_> = (0..=MAX_TAGS)
        .map(|i| TagSecret::from_bytes([u8::try_from(i).unwrap(); 32]))
        .collect();
    let many = Advert::private(1, &secrets, NOW);
    assert!(matches!(many.txt(), Err(Error::TooManyTags { .. })));
    let max = Advert::private(1, &secrets[..MAX_TAGS], NOW);
    let Sighting::Private { tags } = resolve(&max).sighting else {
        panic!("expected a private sighting");
    };
    assert_eq!(tags.len(), MAX_TAGS);
}

#[test]
fn records_of_another_version_or_malformed_are_skipped() {
    let props = |pairs: &[(&str, &str)]| {
        mdns_sd::ServiceInfo::new(SERVICE_TYPE, "abc", "h.local.", "", 1, pairs)
            .unwrap()
            .as_resolved_service()
    };
    for pairs in [
        &[("v", "2"), ("n", "X"), ("fp", &"ab".repeat(32))][..],
        &[("n", "X"), ("fp", &"ab".repeat(32))][..],
        &[("v", "1"), ("n", "X"), ("fp", "abcd")][..],
        &[("v", "1"), ("n", "X")][..],
        &[("v", "1"), ("t0", "not-hex-not-hex!")][..],
    ] {
        assert_eq!(Found::from_resolved(&props(pairs)), None, "{pairs:?}");
    }
}

#[test]
fn removal_of_a_jcontrol_service_is_lost() {
    let event = ServiceEvent::ServiceRemoved(
        SERVICE_TYPE.to_owned(),
        "abc._jcontrol._udp.local.".to_owned(),
    );
    assert_eq!(
        Event::from_mdns(event),
        Some(Event::Lost {
            fullname: "abc._jcontrol._udp.local.".to_owned()
        })
    );
    let other = ServiceEvent::ServiceRemoved("_http._tcp.local.".to_owned(), "x".to_owned());
    assert_eq!(Event::from_mdns(other), None);
}
