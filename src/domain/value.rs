use std::fmt;

pub(crate) const SHA1_OID_HEX_LEN: usize = 40;
pub(crate) const SHA256_OID_HEX_LEN: usize = 64;

/// A violation of an identity or graph value's local invariants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueError {
    /// Not a SHA-256 hash.
    InvalidHash,
    /// Not a valid root-relative path.
    InvalidPath,
    /// Not a valid anchor.
    InvalidAnchor,
    /// Not a valid byte or line range.
    InvalidRange,
    /// Not a valid tree or blob OID.
    InvalidOid,
    /// Not a valid edge type.
    InvalidType,
    /// Not a valid edge target.
    InvalidTarget,
    /// An edge from an element to itself.
    SelfLoop,
}

impl fmt::Display for ValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidHash => "invalid SHA-256 hash",
            Self::InvalidPath => "invalid root-relative path",
            Self::InvalidAnchor => "invalid anchor",
            Self::InvalidRange => "invalid range",
            Self::InvalidOid => "invalid tree OID",
            Self::InvalidType => "invalid edge type",
            Self::InvalidTarget => "invalid edge target",
            Self::SelfLoop => "self-loop",
        })
    }
}

impl std::error::Error for ValueError {}

/// A half-open byte range. Its caller verifies bounds against the input file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteSpan {
    start: usize,
    end: usize,
}

impl ByteSpan {
    /// Creates a byte range, rejecting reversed ranges; empty ranges are allowed.
    ///
    /// # Arguments
    ///
    /// * `start` — the first included byte offset.
    /// * `end` — the first excluded byte offset.
    ///
    /// # Returns
    /// The validated byte range.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidRange`] when `start > end`.
    pub fn new(start: usize, end: usize) -> Result<Self, ValueError> {
        if start > end {
            return Err(ValueError::InvalidRange);
        }
        Ok(Self { start, end })
    }

    /// Returns the first included byte offset.
    pub fn get_start(&self) -> usize {
        self.start
    }

    /// Returns the first excluded byte offset.
    pub fn get_end(&self) -> usize {
        self.end
    }
}

/// An inclusive, one-based source line range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineRange {
    start: u64,
    end: u64,
}

impl LineRange {
    /// Creates a line range, rejecting line zero and reversed ranges.
    ///
    /// # Arguments
    ///
    /// * `start` — the first included one-based line number.
    /// * `end` — the last included one-based line number.
    ///
    /// # Returns
    /// The validated line range.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidRange`] when `start` is zero or greater
    /// than `end`.
    pub fn new(start: u64, end: u64) -> Result<Self, ValueError> {
        if start == 0 || start > end {
            return Err(ValueError::InvalidRange);
        }
        Ok(Self { start, end })
    }

    /// Returns the first included line.
    pub fn get_start(&self) -> u64 {
        self.start
    }

    /// Returns the last included line.
    pub fn get_end(&self) -> u64 {
        self.end
    }
}

/// A full SHA-1 or SHA-256 Git commit OID; existence/type require a Git adapter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommitOid(String);

impl CommitOid {
    /// Parses exactly 40 or 64 lowercase hexadecimal characters.
    ///
    /// # Arguments
    ///
    /// * `raw` — the candidate full commit OID text.
    ///
    /// # Returns
    /// The parsed commit identity.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidOid`] for any other length or for a
    /// non-lowercase-hexadecimal character. Repository existence is not checked.
    pub fn parse(raw: &str) -> Result<Self, ValueError> {
        validate_oid(raw)?;
        Ok(Self(raw.into()))
    }

    /// Returns the unmodified full OID.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A full SHA-1 or SHA-256 Git tree OID; existence/type require a Git adapter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TreeOid(String);

impl TreeOid {
    /// Parses exactly 40 or 64 lowercase hexadecimal characters.
    ///
    /// # Arguments
    ///
    /// * `raw` — the candidate full tree OID text.
    ///
    /// # Returns
    /// The parsed tree identity.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidOid`] for any other length or for a
    /// non-lowercase-hexadecimal character. Repository existence is not checked.
    pub fn parse(raw: &str) -> Result<Self, ValueError> {
        validate_oid(raw)?;
        Ok(Self(raw.into()))
    }

    /// Returns the unmodified full OID.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A full SHA-1 or SHA-256 Git blob OID; adapters verify existence and type.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlobOid(String);

impl BlobOid {
    /// Parses exactly 40 or 64 lowercase hexadecimal characters.
    ///
    /// # Arguments
    ///
    /// * `raw` — the candidate full blob OID text.
    ///
    /// # Returns
    /// The parsed blob identity.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidOid`] for noncanonical input. Existence is not checked.
    pub fn parse(raw: &str) -> Result<Self, ValueError> {
        validate_oid(raw)?;
        Ok(Self(raw.into()))
    }

    /// Returns the unmodified full object identity.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn validate_oid(raw: &str) -> Result<(), ValueError> {
    if ![SHA1_OID_HEX_LEN, SHA256_OID_HEX_LEN].contains(&raw.len())
        || !raw
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(ValueError::InvalidOid);
    }
    Ok(())
}
