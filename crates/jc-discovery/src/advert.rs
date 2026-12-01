//! What a PC advertises, and what a browsing PC makes of it (ADR-0014 › Discovery,
//! R-NET-001).
//!
//! The advertisement takes one of two forms:
//!
//! - **Discoverable:** the PC's name, certificate fingerprint and port, so an unpaired PC can
//!   list it and ask to connect.
//! - **Private:** only the port and one hourly [`PairingTag`] per pairing. No name and no
//!   fingerprint are sent; only a paired PC recognises a tag.
//!
//! In both forms the DNS-SD instance name and host name are random, so neither names the PC.
//!
//! The TXT record holds `v` (the format, [`TXT_VERSION`]), then either `n` (name) and `fp`
//! (fingerprint, hex) for a discoverable PC, or `t0`, `t1`, … (tags, hex) for a private one.
//! A browser ignores a record with another `v`, so a later format can change these keys.

use std::collections::HashSet;
use std::net::IpAddr;

use mdns_sd::{ResolvedService, ServiceInfo, TxtProperties};

use crate::error::{Error, Result};
use crate::tag::{Hour, PairingSecret, PairingTag};

/// The DNS-SD service type JControl advertises and browses.
pub const SERVICE_TYPE: &str = "_jcontrol._udp.local.";

/// The TXT record format this crate writes and reads.
pub const TXT_VERSION: &str = "1";

/// The longest PC name, in UTF-8 bytes, that fits one TXT string with its key.
pub const MAX_NAME_LEN: usize = 200;

/// The most tags one advertisement carries, which keeps it within one mDNS packet.
pub const MAX_TAGS: usize = 64;

/// Length of a certificate fingerprint: SHA-256 of the PC's certificate.
pub const FINGERPRINT_LEN: usize = 32;

const KEY_VERSION: &str = "v";
const KEY_NAME: &str = "n";
const KEY_FINGERPRINT: &str = "fp";
const TAG_KEY_PREFIX: char = 't';

/// A certificate fingerprint as discovery carries it.
pub type Fingerprint = [u8; FINGERPRINT_LEN];

/// What this PC advertises.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Advert {
    /// Discoverable: name, fingerprint and port.
    Discoverable {
        /// The name the user gave this PC.
        name: String,
        /// This PC's certificate fingerprint.
        fingerprint: Fingerprint,
        /// The QUIC port this PC listens on.
        port: u16,
    },
    /// Not discoverable: the port and this hour's tag for each pairing.
    Private {
        /// The QUIC port this PC listens on.
        port: u16,
        /// One tag per pairing, for the current hour.
        tags: Vec<PairingTag>,
    },
}

impl Advert {
    /// The private advertisement for `hour`: one tag per pairing secret.
    #[must_use]
    pub fn private<'a>(
        port: u16,
        secrets: impl IntoIterator<Item = &'a PairingSecret>,
        hour: Hour,
    ) -> Self {
        Self::Private {
            port,
            tags: secrets.into_iter().map(|s| s.tag(hour)).collect(),
        }
    }

    /// The port this advertisement names.
    #[must_use]
    pub const fn port(&self) -> u16 {
        match self {
            Self::Discoverable { port, .. } | Self::Private { port, .. } => *port,
        }
    }

    /// The TXT record for this advertisement, checking its limits.
    ///
    /// # Errors
    /// [`Error::NameLength`] for an empty or too long name, [`Error::TooManyTags`] for more
    /// than [`MAX_TAGS`] tags.
    pub fn txt(&self) -> Result<Vec<(String, String)>> {
        let mut txt = vec![(KEY_VERSION.to_owned(), TXT_VERSION.to_owned())];
        match self {
            Self::Discoverable {
                name, fingerprint, ..
            } => {
                if name.is_empty() || name.len() > MAX_NAME_LEN {
                    return Err(Error::NameLength { len: name.len() });
                }
                txt.push((KEY_NAME.to_owned(), name.clone()));
                txt.push((KEY_FINGERPRINT.to_owned(), crate::hex::encode(fingerprint)));
            }
            Self::Private { tags, .. } => {
                if tags.len() > MAX_TAGS {
                    return Err(Error::TooManyTags { count: tags.len() });
                }
                txt.extend(
                    tags.iter()
                        .enumerate()
                        .map(|(i, tag)| (format!("{TAG_KEY_PREFIX}{i}"), tag.to_hex())),
                );
            }
        }
        Ok(txt)
    }

    /// The DNS-SD service for this advertisement under the given random identity. The
    /// daemon fills in the addresses of this PC's interfaces.
    ///
    /// # Errors
    /// As [`Advert::txt`], or [`Error::Mdns`] if the daemon's library rejects the record.
    pub fn service_info(&self, identity: &Identity) -> Result<ServiceInfo> {
        let txt = self.txt()?;
        let props: Vec<(&str, &str)> = txt.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        ServiceInfo::new(
            SERVICE_TYPE,
            &identity.instance,
            &identity.host,
            "",
            self.port(),
            props.as_slice(),
        )
        .map(ServiceInfo::enable_addr_auto)
        .map_err(|source| Error::Mdns {
            op: "build service",
            source,
        })
    }
}

/// The random DNS-SD instance and host names an advertisement goes out under, so neither
/// names the PC (R-NET-001). A new identity is drawn whenever the advertisement changes, so
/// one can't link a private PC across hours either.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    instance: String,
    host: String,
}

impl Identity {
    /// Draws a fresh random identity from the OS random number generator.
    ///
    /// # Errors
    /// [`Error::Random`] if the OS generator fails.
    pub fn random() -> Result<Self> {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(Error::Random)?;
        Ok(Self::from_bytes(bytes))
    }

    /// The identity these random bytes give; [`Identity::random`] draws them.
    #[must_use]
    pub fn from_bytes(bytes: [u8; 8]) -> Self {
        let hex = crate::hex::encode(&bytes);
        Self {
            host: format!("jc-{hex}.local."),
            instance: hex,
        }
    }

    /// The DNS-SD instance name.
    #[must_use]
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// The service's full DNS-SD name, as the daemon registers it.
    #[must_use]
    pub fn fullname(&self) -> String {
        format!("{}.{SERVICE_TYPE}", self.instance)
    }
}

/// What a browsing PC learned from one advertisement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sighting {
    /// A discoverable PC: list it by name.
    Discoverable {
        /// The name its user gave it.
        name: String,
        /// Its certificate fingerprint, to show short in the approve prompt and pin.
        fingerprint: Fingerprint,
    },
    /// A private PC, with its tags for its current hour.
    Private {
        /// One tag per pairing it holds.
        tags: Vec<PairingTag>,
    },
}

impl Sighting {
    /// Reads a TXT record. `None` for a record of another format version, or one that is
    /// malformed; a browser skips those.
    #[must_use]
    pub fn from_txt(txt: &TxtProperties) -> Option<Self> {
        if txt.get_property_val_str(KEY_VERSION)? != TXT_VERSION {
            return None;
        }
        if let Some(name) = txt.get_property_val_str(KEY_NAME) {
            if name.is_empty() || name.len() > MAX_NAME_LEN {
                return None;
            }
            let fingerprint = crate::hex::decode_array(txt.get_property_val_str(KEY_FINGERPRINT)?)?;
            return Some(Self::Discoverable {
                name: name.to_owned(),
                fingerprint,
            });
        }
        let tags = (0..MAX_TAGS)
            .map_while(|i| txt.get_property_val_str(&format!("{TAG_KEY_PREFIX}{i}")))
            .map(PairingTag::from_hex)
            .collect::<Option<Vec<_>>>()?;
        Some(Self::Private { tags })
    }

    /// The known peers whose tag this sighting carries for `hour` or an adjacent hour.
    /// Always empty for a discoverable sighting, which carries no tags.
    pub fn recognise<'a, P>(
        &self,
        known: impl IntoIterator<Item = (P, &'a PairingSecret)>,
        hour: Hour,
    ) -> Vec<P> {
        let Self::Private { tags } = self else {
            return Vec::new();
        };
        known
            .into_iter()
            .filter(|(_, secret)| tags.iter().any(|tag| secret.recognises(tag, hour)))
            .map(|(peer, _)| peer)
            .collect()
    }
}

/// One resolved JControl service on the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The service's full DNS-SD name; [`crate::service::Event::Lost`] names it again.
    pub fullname: String,
    /// The addresses it was heard on. `jc-net` checks R-NET-001 before connecting to one.
    pub addresses: HashSet<IpAddr>,
    /// Its QUIC port.
    pub port: u16,
    /// What its advertisement says.
    pub sighting: Sighting,
}

impl Found {
    /// Reads a resolved service. `None` for another service type, or a TXT record this
    /// crate doesn't read.
    #[must_use]
    pub fn from_resolved(service: &ResolvedService) -> Option<Self> {
        if !service.ty_domain.eq_ignore_ascii_case(SERVICE_TYPE) {
            return None;
        }
        Some(Self {
            fullname: service.fullname.clone(),
            addresses: service
                .addresses
                .iter()
                .map(mdns_sd::ScopedIp::to_ip_addr)
                .collect(),
            port: service.port,
            sighting: Sighting::from_txt(&service.txt_properties)?,
        })
    }
}
