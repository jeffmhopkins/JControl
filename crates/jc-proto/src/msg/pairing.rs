//! The pairing messages: an unpaired PC asks to pair, the other PC's user approves or
//! declines, and either PC can end a pairing with [`Pairing::Unpair`].
//!
//! These carry no trust by themselves. A PC is added to the pairing store only by its
//! user's Approve, and the transport pins the certificate whose fingerprint was shown
//! (R-NET-003, ADR-0012).

use core::fmt;

use serde::{Deserialize, Serialize};

/// Bytes in a [`Fingerprint`]: a SHA-256 digest.
pub const FINGERPRINT_LEN: usize = 32;

/// A PC's id on the wire: the SHA-256 digest of its certificate. `jc-net` computes it and
/// owns its display form.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fingerprint(pub [u8; FINGERPRINT_LEN]);

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Fingerprint(")?;
        for byte in &self.0 {
            write!(f, "{byte:02x}")?;
        }
        f.write_str(")")
    }
}

/// An unpaired PC asks this one to pair, for its user to approve or decline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRequest {
    /// The asking PC's name, as its user set it.
    pub name: String,
    /// The asking PC's certificate fingerprint, as it claims it.
    ///
    /// Not trusted on its own: the receiver checks it against the fingerprint of the
    /// certificate the connection authenticated, and refuses the request on a mismatch. The
    /// prompt shows and the store pins that certificate's fingerprint (R-NET-003).
    pub fingerprint: Fingerprint,
}

/// The pairing messages.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pairing {
    /// Asks to pair. Sent by the PC that found a discoverable one.
    Request(PairRequest),
    /// The user approved the request: each PC now pins the other's certificate.
    Approve,
    /// The user declined the request, or the prompt was dismissed.
    Decline,
    /// The sender deleted the pairing; the receiver deletes it too and refuses the sender
    /// from then on.
    Unpair,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode, encode};

    fn round_trip(message: &Pairing) {
        let bytes = encode(message).expect("encodes");
        assert_eq!(&decode::<Pairing>(&bytes).expect("decodes"), message);
    }

    #[test]
    fn every_pairing_message_round_trips() {
        let mut digest = [0_u8; FINGERPRINT_LEN];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::try_from(i).expect("small");
        }
        round_trip(&Pairing::Request(PairRequest {
            name: String::from("Büro-PC 2"),
            fingerprint: Fingerprint(digest),
        }));
        round_trip(&Pairing::Approve);
        round_trip(&Pairing::Decline);
        round_trip(&Pairing::Unpair);
    }

    #[test]
    fn a_truncated_fingerprint_is_refused() {
        let request = Pairing::Request(PairRequest {
            name: String::from("desk"),
            fingerprint: Fingerprint([7; FINGERPRINT_LEN]),
        });
        let bytes = encode(&request).expect("encodes");
        assert!(decode::<Pairing>(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn a_fingerprint_debugs_as_hex() {
        let text = format!("{:?}", Fingerprint([0xab; FINGERPRINT_LEN]));
        assert_eq!(
            text,
            format!("Fingerprint({})", "ab".repeat(FINGERPRINT_LEN))
        );
    }
}
