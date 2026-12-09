//! Finding PCs over mDNS, for `jcontrol mcp --remote` (ADR-0024 › The headless build).
//!
//! A PC advertises `_jcontrol._udp` with its name and fingerprint only while it is
//! discoverable, or while its Agent pairing is on and it allows network agents. So `--list`
//! and a first pairing see only those PCs. A PC the agent already paired with is found by
//! its hourly tags, which only the holder of that pairing's tag secret recognises.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use jc_discovery::advert::{Found, Sighting};
use jc_discovery::service::{Discovery, Event};
use jc_discovery::tag::Hour;
use jc_net::identity::FingerprintExt as _;
use jc_proto::{Fingerprint, TagSecret};

/// How long `--list` and a first pairing listen for adverts: mDNS answers within a second
/// or so, and a PC re-announces when its advert changes.
pub(crate) const LISTEN: Duration = Duration::from_secs(3);

/// A discoverable PC: one that names itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Named {
    /// The name its user gave it.
    pub(crate) name: String,
    /// Its certificate fingerprint, which the agent pins at pairing.
    pub(crate) fingerprint: Fingerprint,
    /// Where it was heard, port included.
    pub(crate) addresses: BTreeSet<SocketAddr>,
}

/// What a listen heard: every JControl advert, by its DNS-SD full name, the latest for each.
#[derive(Debug, Default)]
pub(crate) struct Heard {
    services: BTreeMap<String, Found>,
}

impl Heard {
    /// Takes in one browser event.
    pub(crate) fn add(&mut self, event: Event) {
        match event {
            Event::Found(found) => {
                self.services.insert(found.fullname.clone(), found);
            }
            Event::Lost { fullname } => {
                self.services.remove(&fullname);
            }
        }
    }

    /// The discoverable PCs, by name, one entry per fingerprint.
    pub(crate) fn named(&self) -> Vec<Named> {
        let mut by_fingerprint: BTreeMap<[u8; 32], Named> = BTreeMap::new();
        for found in self.services.values() {
            let Sighting::Discoverable { name, fingerprint } = &found.sighting else {
                continue;
            };
            let entry = by_fingerprint
                .entry(fingerprint.0)
                .or_insert_with(|| Named {
                    name: name.clone(),
                    fingerprint: *fingerprint,
                    addresses: BTreeSet::new(),
                });
            entry.addresses.extend(addresses(found));
        }
        let mut named: Vec<Named> = by_fingerprint.into_values().collect();
        named.sort_by_key(|pc| pc.name.to_lowercase());
        named
    }

    /// The discoverable PCs whose name is `name`, ignoring case.
    pub(crate) fn by_name(&self, name: &str) -> Vec<Named> {
        let wanted = name.trim().to_lowercase();
        self.named()
            .into_iter()
            .filter(|pc| pc.name.to_lowercase() == wanted)
            .collect()
    }

    /// Where the PC whose pairing tag secret is `secret` was heard: every private advert
    /// carrying its tag for `hour` or an hour beside it.
    pub(crate) fn by_tag(&self, secret: &TagSecret, hour: Hour) -> BTreeSet<SocketAddr> {
        self.services
            .values()
            .filter(|found| !found.sighting.recognise([((), secret)], hour).is_empty())
            .flat_map(addresses)
            .collect()
    }
}

/// A service's addresses with its port.
fn addresses(found: &Found) -> impl Iterator<Item = SocketAddr> + '_ {
    found
        .addresses
        .iter()
        .map(move |ip: &IpAddr| SocketAddr::new(*ip, found.port))
}

/// Listens for `_jcontrol._udp` adverts for `for_`, and returns what it heard.
///
/// # Errors
///
/// A message when the mDNS daemon can't start or browse, such as no network interface.
pub(crate) fn listen(for_: Duration) -> Result<Heard, String> {
    let discovery = Discovery::new().map_err(|e| format!("mDNS couldn't start: {e}"))?;
    let browser = discovery
        .browse()
        .map_err(|e| format!("mDNS couldn't browse: {e}"))?;
    let deadline = Instant::now() + for_;
    let mut heard = Heard::default();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match browser.next_timeout(left) {
            Some(event) => heard.add(event),
            None => break,
        }
    }
    Ok(heard)
}

/// `--list`'s output: one line per discoverable PC, with the short fingerprint and colour
/// squares its This PC page shows, and where it was heard.
pub(crate) fn describe(named: &[Named]) -> String {
    if named.is_empty() {
        return "No PC is offering to pair. On the PC, turn on \"Agents from other machines \
                on my network\" and Agent pairing on JControl's MCP page, then try again."
            .to_owned();
    }
    named
        .iter()
        .map(|pc| {
            let short = pc.fingerprint.short();
            let squares: Vec<&str> = short.swatches().iter().map(|s| s.name()).collect();
            let at: Vec<String> = pc.addresses.iter().map(ToString::to_string).collect();
            format!(
                "{}\tfingerprint {short}, squares {}\t{}",
                pc.name,
                squares.join(", "),
                at.join(" ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::time::SystemTime;

    use jc_discovery::tag::PairingTag;

    use super::*;

    fn found(fullname: &str, ip: [u8; 4], port: u16, sighting: Sighting) -> Event {
        Event::Found(Found {
            fullname: fullname.into(),
            addresses: HashSet::from([IpAddr::from(ip)]),
            port,
            sighting,
        })
    }

    fn desk() -> Sighting {
        Sighting::Discoverable {
            name: "Desk PC".into(),
            fingerprint: Fingerprint([7; 32]),
        }
    }

    #[test]
    fn a_discoverable_pc_is_found_by_its_name_in_any_case() {
        let mut heard = Heard::default();
        heard.add(found(
            "a._jcontrol._udp.local.",
            [192, 168, 1, 20],
            47000,
            desk(),
        ));
        heard.add(found(
            "b._jcontrol._udp.local.",
            [192, 168, 1, 30],
            47000,
            Sighting::Discoverable {
                name: "Laptop".into(),
                fingerprint: Fingerprint([9; 32]),
            },
        ));
        let pcs = heard.by_name("desk pc");
        assert_eq!(pcs.len(), 1);
        assert_eq!(pcs[0].fingerprint, Fingerprint([7; 32]));
        assert_eq!(
            pcs[0].addresses,
            BTreeSet::from([SocketAddr::from(([192, 168, 1, 20], 47000))])
        );
        assert!(heard.by_name("Kitchen").is_empty());
        let names: Vec<String> = heard.named().into_iter().map(|pc| pc.name).collect();
        assert_eq!(names, ["Desk PC", "Laptop"]);
    }

    #[test]
    fn one_pc_heard_on_two_interfaces_is_listed_once() {
        let mut heard = Heard::default();
        heard.add(found(
            "a._jcontrol._udp.local.",
            [192, 168, 1, 20],
            47000,
            desk(),
        ));
        heard.add(found(
            "c._jcontrol._udp.local.",
            [10, 0, 0, 20],
            47000,
            desk(),
        ));
        let named = heard.named();
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].addresses.len(), 2);
    }

    #[test]
    fn a_lost_advert_is_forgotten() {
        let mut heard = Heard::default();
        heard.add(found(
            "a._jcontrol._udp.local.",
            [192, 168, 1, 20],
            47000,
            desk(),
        ));
        heard.add(Event::Lost {
            fullname: "a._jcontrol._udp.local.".into(),
        });
        assert!(heard.named().is_empty());
    }

    #[test]
    fn a_paired_pc_is_found_by_its_tag_and_never_by_another() {
        let secret = TagSecret::from_bytes([3; 32]);
        let other = TagSecret::from_bytes([4; 32]);
        let hour =
            Hour::at(SystemTime::UNIX_EPOCH + Duration::from_secs(3600 * 500_000)).expect("hour");
        let mut heard = Heard::default();
        heard.add(found(
            "p._jcontrol._udp.local.",
            [192, 168, 1, 20],
            47000,
            Sighting::Private {
                tags: vec![PairingTag::of(&other, hour), PairingTag::of(&secret, hour)],
            },
        ));
        heard.add(found(
            "q._jcontrol._udp.local.",
            [192, 168, 1, 40],
            47000,
            Sighting::Private {
                tags: vec![PairingTag::of(&other, hour)],
            },
        ));
        assert_eq!(
            heard.by_tag(&secret, hour),
            BTreeSet::from([SocketAddr::from(([192, 168, 1, 20], 47000))])
        );
        assert!(
            heard.named().is_empty(),
            "a private PC is never listed by name"
        );
    }

    #[test]
    fn the_list_shows_the_short_fingerprint_and_squares() {
        let mut heard = Heard::default();
        heard.add(found(
            "a._jcontrol._udp.local.",
            [192, 168, 1, 20],
            47000,
            desk(),
        ));
        let text = describe(&heard.named());
        assert!(text.starts_with("Desk PC\tfingerprint "), "{text}");
        assert!(text.contains("squares "), "{text}");
        assert!(text.ends_with("192.168.1.20:47000"), "{text}");
        assert!(describe(&[]).contains("Agent pairing"));
    }
}
