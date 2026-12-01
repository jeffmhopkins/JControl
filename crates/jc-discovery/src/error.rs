//! The crate's error type (R-RUST-010).

/// What can go wrong while advertising or browsing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The PC's name is empty or longer than [`crate::advert::MAX_NAME_LEN`] bytes.
    #[error("PC name must be 1 to {max} bytes, got {len}", max = crate::advert::MAX_NAME_LEN)]
    NameLength {
        /// The name's length in bytes.
        len: usize,
    },
    /// More pairings than one advertisement carries tags for.
    #[error("{count} pairing tags exceed the limit of {max}", max = crate::advert::MAX_TAGS)]
    TooManyTags {
        /// How many tags were asked for.
        count: usize,
    },
    /// The clock reads earlier than the Unix epoch, so there is no current hour.
    #[error("system clock is before the Unix epoch")]
    ClockBeforeEpoch,
    /// The OS random number generator failed.
    #[error("OS random number generator failed: {0}")]
    Random(getrandom::Error),
    /// The mDNS daemon refused an operation.
    #[error("mDNS {op} failed: {source}")]
    Mdns {
        /// The operation that failed.
        op: &'static str,
        /// The daemon's error.
        source: mdns_sd::Error,
    },
}

/// Shorthand for this crate's results.
pub type Result<T> = std::result::Result<T, Error>;
