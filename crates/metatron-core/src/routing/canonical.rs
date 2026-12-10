//! Canonical JSON v1 and domain-separated artifact digests.
//!
//! This module implements `docs/design/routing-mir.md` §3.8 (determinism and
//! canonicalization) and supplies the digest primitive §3.4 uses for the policy
//! artifact, preset, plan, snapshot, registry, pool, price book, override and
//! approved-model inputs.
//!
//! # The writer is the only source of canonical bytes
//!
//! [`CanonicalValue::to_canonical_bytes`] is the single canonical writer. No
//! `serde_json` serialization may feed a digest input: `serde_json` offers no
//! stable guarantee over map order, escaping choices or number formatting, and
//! any of those differences changes a stored digest. Callers build a
//! [`CanonicalValue`] and hash exactly the bytes this module emits, or hash
//! already-canonical bytes with [`digest_bytes`].
//!
//! The format is UTF-8 with compact separators (`,` and `:`), no whitespace,
//! object keys in bytewise `BTreeMap` order, and integers only. There are no
//! floats, no arbitrary-precision numbers and no implicit timestamps; time
//! enters only through explicit caller-supplied fields.
//!
//! # Object order
//!
//! [`CanonicalValue::Object`] wraps a [`BTreeMap`], so its keys are emitted in
//! bytewise order whatever order the caller inserted them in. This value model
//! cannot represent Rust struct declaration order; a caller that needs §3.4's
//! field order must rely on a struct-shaped serializer outside this module (and
//! may not use that serializer for anything this module defines as canonical).
//! Do not assume that building the map in declaration order preserves it.
//!
//! # String escaping
//!
//! Escaping is RFC 8259 minimal: `"` and `\`, the five named control escapes
//! `\b \t \n \f \r`, and `\u00XX` (lowercase hex) for the remaining code points
//! below `0x20`. Every other code point is emitted as raw UTF-8, including `/`
//! and all non-ASCII text. No Unicode normalization is applied; IDs compare
//! bytewise.
//!
//! # Domain separation
//!
//! A digest is SHA-256 over
//!
//! ```text
//! b"metatron/routing/v1/" || domain.as_str().as_bytes() || b"\x00" || canonical_bytes
//! ```
//!
//! rendered as 64 lowercase hex characters. [`DOMAIN_PREFIX`] is part of the
//! on-disk contract, not a tuning knob: changing it changes every digest ever
//! stored, so it is versioned and would require a migration. The domain set is
//! closed and matches §3.8 and §3.4.
//!
//! # Checked arithmetic
//!
//! §3.8 requires checked integer arithmetic: overflow or underflow is a typed
//! refusal, never a saturating value. [`checked_add_u64`], [`checked_mul_u64`]
//! and [`checked_ttl_deadline`] are the only arithmetic paths this module
//! exposes, so later slices cannot accidentally use `+` or `*` on token counts,
//! cost micros or TTLs.

use std::collections::BTreeMap;
use std::fmt;

use sha2::{Digest, Sha256};

/// Versioned domain-separation prefix for every routing digest.
///
/// The exact bytes are part of the on-disk artifact contract. Bumping the
/// version changes every digest produced by every artifact, so it requires a
/// migration rather than a quiet edit.
pub const DOMAIN_PREFIX: &[u8] = b"metatron/routing/v1/";

/// NUL that separates a domain name from its canonical payload.
const DOMAIN_TERMINATOR: u8 = 0x00;

const HEX: &[u8; 16] = b"0123456789abcdef";

/// A value that can be written as canonical JSON v1.
///
/// Integers are signed 64-bit on purpose: the wire format has no floating
/// point, and unsigned token/cost counts must pass through
/// [`CanonicalValue::from_u64`], which refuses values above [`i64::MAX`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanonicalValue {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Array(Vec<CanonicalValue>),
    Object(BTreeMap<String, CanonicalValue>),
}

impl CanonicalValue {
    /// Converts an unsigned token, cost or count to a canonical integer.
    ///
    /// The conversion is checked: a value above [`i64::MAX`] returns
    /// [`CanonicalError::IntegerOutOfRange`] instead of wrapping or losing
    /// precision.
    pub fn from_u64(value: u64) -> Result<Self, CanonicalError> {
        i64::try_from(value)
            .map(Self::Int)
            .map_err(|_| CanonicalError::IntegerOutOfRange)
    }

    /// Writes the canonical JSON v1 bytes for this value.
    ///
    /// This is the single source of canonical bytes for digest inputs. Do not
    /// substitute a `serde_json` serialization: a different key order, escape
    /// choice or number rendering would change the digest.
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    /// Writes the canonical bytes as a `String`.
    ///
    /// The writer only emits valid UTF-8 (raw non-ASCII is copied from a Rust
    /// `String` and escapes are ASCII), so this conversion cannot fail.
    pub fn to_canonical_json(&self) -> String {
        String::from_utf8(self.to_canonical_bytes())
            .expect("canonical JSON v1 writer emits valid UTF-8")
    }

    /// Hashes this value's canonical bytes under `domain`.
    pub fn digest(&self, domain: ArtifactDomain) -> String {
        digest_bytes(domain, &self.to_canonical_bytes())
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Null => out.extend_from_slice(b"null"),
            Self::Bool(true) => out.extend_from_slice(b"true"),
            Self::Bool(false) => out.extend_from_slice(b"false"),
            // i64::MIN renders as `-9223372036854775808`; `to_string` is exact.
            Self::Int(value) => out.extend_from_slice(value.to_string().as_bytes()),
            Self::Str(value) => write_string(value, out),
            Self::Array(values) => {
                out.push(b'[');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        out.push(b',');
                    }
                    value.write(out);
                }
                out.push(b']');
            }
            Self::Object(entries) => {
                out.push(b'{');
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(b',');
                    }
                    write_string(key, out);
                    out.push(b':');
                    value.write(out);
                }
                out.push(b'}');
            }
        }
    }
}

/// Writes one RFC 8259 minimal escaped JSON string.
///
/// Iterating bytes is safe: every byte the writer special-cases is ASCII, and
/// UTF-8 continuation bytes are `>= 0x80`, so they are copied verbatim and no
/// multi-byte sequence is split.
fn write_string(value: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for &byte in value.as_bytes() {
        match byte {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x09 => out.extend_from_slice(b"\\t"),
            0x0a => out.extend_from_slice(b"\\n"),
            0x0c => out.extend_from_slice(b"\\f"),
            0x0d => out.extend_from_slice(b"\\r"),
            byte if byte < 0x20 => {
                out.extend_from_slice(b"\\u00");
                out.push(HEX[usize::from(byte >> 4)]);
                out.push(HEX[usize::from(byte & 0x0f)]);
            }
            byte => out.push(byte),
        }
    }
    out.push(b'"');
}

/// Closed artifact domain vocabulary from §3.8 and §3.4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtifactDomain {
    Preset,
    Plan,
    Snapshot,
    Registry,
    Pool,
    PriceBook,
    Override,
    Policy,
    ApprovedModels,
    /// A named Hermes bundle. The numbers are Pro data; the domain is here so
    /// both editions hash a bundle with the one canonical implementation.
    Profile,
}

impl ArtifactDomain {
    /// Stable wire value used in the digest prefix.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Preset => "preset",
            Self::Plan => "plan",
            Self::Snapshot => "snapshot",
            Self::Registry => "registry",
            Self::Pool => "pool",
            Self::PriceBook => "price_book",
            Self::Override => "override",
            Self::Policy => "policy",
            Self::ApprovedModels => "approved_models",
            Self::Profile => "profile",
        }
    }
}

/// Hashes already-canonical bytes under an explicit artifact domain.
///
/// Use this when the caller has canonical bytes in hand; use
/// [`CanonicalValue::digest`] when it has a value. The domain prefix is
/// versioned on-disk contract, not a tuning knob.
pub fn digest_bytes(domain: ArtifactDomain, canonical_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN_PREFIX);
    hasher.update(domain.as_str().as_bytes());
    hasher.update([DOMAIN_TERMINATOR]);
    hasher.update(canonical_bytes);

    let mut hex = String::with_capacity(64);
    for byte in hasher.finalize() {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    hex
}

/// Checked unsigned addition for token counts, cost micros and TTLs.
///
/// Overflow is a typed refusal (§3.8), never a saturating value.
pub fn checked_add_u64(left: u64, right: u64) -> Result<u64, CanonicalError> {
    left.checked_add(right).ok_or(CanonicalError::Overflow)
}

/// Checked unsigned multiplication for token counts and cost micros.
///
/// Overflow is a typed refusal (§3.8), never a saturating value.
pub fn checked_mul_u64(left: u64, right: u64) -> Result<u64, CanonicalError> {
    left.checked_mul(right).ok_or(CanonicalError::Overflow)
}

/// Computes `observed_at + ttl_s` with checked addition.
///
/// `valid_until` is derived only from observation times and TTLs; compile never
/// reads a clock. Overflow is [`CanonicalError::Overflow`], never a saturated
/// timestamp.
pub fn checked_ttl_deadline(observed_at: u64, ttl_s: u64) -> Result<u64, CanonicalError> {
    checked_add_u64(observed_at, ttl_s)
}

/// Typed refusal from canonicalization or checked arithmetic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanonicalError {
    /// Unsigned arithmetic exceeded [`u64::MAX`].
    Overflow,
    /// A `u64` value does not fit the signed 64-bit canonical integer range.
    IntegerOutOfRange,
}

impl fmt::Display for CanonicalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overflow => f.write_str("integer overflow in canonical artifact arithmetic"),
            Self::IntegerOutOfRange => {
                f.write_str("integer exceeds the signed 64-bit canonical range")
            }
        }
    }
}

impl std::error::Error for CanonicalError {}
