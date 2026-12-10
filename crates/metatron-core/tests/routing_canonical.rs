//! Canonical JSON v1 and domain-separated digest contract (`routing-mir.md`
//! §3.8 and §3.4). These tests freeze the byte-level output the compiler will
//! hash: compact separators, RFC 8259 minimal escaping, bytewise key order,
//! integer range, the versioned domain prefix and checked arithmetic.

use std::collections::BTreeMap;

use metatron_core::routing::canonical::{
    ArtifactDomain, CanonicalError, CanonicalValue, DOMAIN_PREFIX, checked_add_u64,
    checked_mul_u64, checked_ttl_deadline, digest_bytes,
};

fn object(entries: &[(&str, CanonicalValue)]) -> CanonicalValue {
    CanonicalValue::Object(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    )
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("canonical bytes are UTF-8")
}

fn sorted_object(entries: &[(&str, CanonicalValue)]) -> BTreeMap<String, CanonicalValue> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

#[test]
fn repeated_writes_produce_identical_bytes() {
    let value = object(&[
        ("z", CanonicalValue::Int(3)),
        ("a", CanonicalValue::Array(vec![CanonicalValue::Null])),
    ]);
    let first = value.to_canonical_bytes();
    let second = value.to_canonical_bytes();
    assert_eq!(first, second);
    assert_eq!(value.to_canonical_json().as_bytes(), first.as_slice());
    assert_eq!(
        value.digest(ArtifactDomain::Plan),
        value.digest(ArtifactDomain::Plan)
    );
}

#[test]
fn object_key_order_is_bytewise_and_independent_of_insertion_order() {
    let entries = [
        ("z", CanonicalValue::Int(3)),
        ("a", CanonicalValue::Int(1)),
        ("m", CanonicalValue::Int(2)),
    ];
    let forward = CanonicalValue::Object(sorted_object(&entries));
    let reversed = CanonicalValue::Object(sorted_object(&[
        ("m", CanonicalValue::Int(2)),
        ("z", CanonicalValue::Int(3)),
        ("a", CanonicalValue::Int(1)),
    ]));
    assert_eq!(
        text(&forward.to_canonical_bytes()),
        r#"{"a":1,"m":2,"z":3}"#
    );
    assert_eq!(forward.to_canonical_bytes(), reversed.to_canonical_bytes());

    // ASCII bytewise order, not case-insensitive or locale order.
    let mixed = object(&[
        ("z", CanonicalValue::Int(1)),
        ("a", CanonicalValue::Int(2)),
        ("Z", CanonicalValue::Int(3)),
    ]);
    assert_eq!(text(&mixed.to_canonical_bytes()), r#"{"Z":3,"a":2,"z":1}"#);
}

#[test]
fn non_ascii_strings_are_raw_utf8() {
    let value = CanonicalValue::Str("héllo → 😀 / ok".to_owned());
    let bytes = value.to_canonical_bytes();
    let rendered = text(&bytes);
    assert_eq!(rendered, "\"héllo → 😀 / ok\"");
    assert!(
        !rendered.contains("\\u"),
        "non-ASCII must not be escaped: {rendered}"
    );
    assert!(rendered.contains('/'), "solidus must stay literal");
}

#[test]
fn control_characters_use_minimal_lowercase_escapes() {
    let value = CanonicalValue::Str("\u{08}\u{09}\u{0a}\u{0c}\u{0d}\"\\".to_owned());
    assert_eq!(text(&value.to_canonical_bytes()), r#""\b\t\n\f\r\"\\""#);

    // 0x1f is the last escaped control; 0x20 is literal.
    let boundary = CanonicalValue::Str("\u{1f}\u{20}".to_owned());
    assert_eq!(text(&boundary.to_canonical_bytes()), r#""\u001f ""#);
}

#[test]
fn separators_and_brackets_inside_strings_stay_literal() {
    let value = CanonicalValue::Str("a,b:c{d}[e]".to_owned());
    assert_eq!(text(&value.to_canonical_bytes()), "\"a,b:c{d}[e]\"");
}

#[test]
fn empty_containers_are_compact() {
    assert_eq!(
        text(&CanonicalValue::Object(BTreeMap::new()).to_canonical_bytes()),
        "{}"
    );
    assert_eq!(
        text(&CanonicalValue::Array(Vec::new()).to_canonical_bytes()),
        "[]"
    );
}

#[test]
fn integers_render_as_signed_decimal() {
    assert_eq!(
        text(&CanonicalValue::Int(i64::MIN).to_canonical_bytes()),
        "-9223372036854775808"
    );
    assert_eq!(
        text(&CanonicalValue::Int(i64::MAX).to_canonical_bytes()),
        "9223372036854775807"
    );
    assert_eq!(text(&CanonicalValue::Int(0).to_canonical_bytes()), "0");
}

#[test]
fn array_order_is_preserved() {
    let value = CanonicalValue::Array(vec![
        CanonicalValue::Int(3),
        CanonicalValue::Int(1),
        CanonicalValue::Bool(false),
        CanonicalValue::Null,
    ]);
    assert_eq!(text(&value.to_canonical_bytes()), "[3,1,false,null]");
}

#[test]
fn u64_conversion_refuses_values_above_i64_max() {
    assert_eq!(
        CanonicalValue::from_u64(i64::MAX as u64),
        Ok(CanonicalValue::Int(i64::MAX))
    );
    assert_eq!(
        CanonicalValue::from_u64(i64::MAX as u64 + 1),
        Err(CanonicalError::IntegerOutOfRange)
    );
    assert_eq!(
        CanonicalValue::from_u64(u64::MAX),
        Err(CanonicalError::IntegerOutOfRange)
    );
}

#[test]
fn a_domain_change_changes_the_digest() {
    let value = object(&[("a", CanonicalValue::Int(1))]);
    assert_ne!(
        value.digest(ArtifactDomain::Preset),
        value.digest(ArtifactDomain::Plan)
    );
}

#[test]
fn identical_bytes_under_two_domains_differ() {
    let bytes = b"same canonical bytes";
    assert_ne!(
        digest_bytes(ArtifactDomain::Policy, bytes),
        digest_bytes(ArtifactDomain::Preset, bytes)
    );
}

#[test]
fn digest_is_sixty_four_lowercase_hex_characters() {
    let digest = CanonicalValue::Null.digest(ArtifactDomain::Snapshot);
    assert_eq!(digest.len(), 64);
    assert!(
        digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "digest must be lowercase hex: {digest}"
    );
}

#[test]
fn value_digest_matches_digest_bytes() {
    let value = object(&[
        ("n", CanonicalValue::Int(-1)),
        ("s", CanonicalValue::Str("x".to_owned())),
    ]);
    for domain in [
        ArtifactDomain::Preset,
        ArtifactDomain::Plan,
        ArtifactDomain::Snapshot,
        ArtifactDomain::Registry,
        ArtifactDomain::Pool,
        ArtifactDomain::PriceBook,
        ArtifactDomain::Override,
        ArtifactDomain::Policy,
        ArtifactDomain::ApprovedModels,
    ] {
        assert_eq!(
            value.digest(domain),
            digest_bytes(domain, &value.to_canonical_bytes())
        );
    }
}

#[test]
fn domains_use_the_versioned_prefix() {
    assert_eq!(DOMAIN_PREFIX, b"metatron/routing/v1/");
    assert_eq!(ArtifactDomain::Preset.as_str(), "preset");
    assert_eq!(ArtifactDomain::Plan.as_str(), "plan");
    assert_eq!(ArtifactDomain::Snapshot.as_str(), "snapshot");
    assert_eq!(ArtifactDomain::Registry.as_str(), "registry");
    assert_eq!(ArtifactDomain::Pool.as_str(), "pool");
    assert_eq!(ArtifactDomain::PriceBook.as_str(), "price_book");
    assert_eq!(ArtifactDomain::Override.as_str(), "override");
    assert_eq!(ArtifactDomain::Policy.as_str(), "policy");
    assert_eq!(ArtifactDomain::ApprovedModels.as_str(), "approved_models");
    // The numbers behind a profile are Pro data, but the domain that hashes them
    // is shared so both editions produce the same digest for the same bundle.
    assert_eq!(ArtifactDomain::Profile.as_str(), "profile");
}

#[test]
fn overflow_is_refused_not_clamped() {
    assert_eq!(checked_add_u64(u64::MAX, 1), Err(CanonicalError::Overflow));
    assert_eq!(checked_add_u64(u64::MAX - 1, 1), Ok(u64::MAX));
    assert_eq!(checked_mul_u64(u64::MAX, 2), Err(CanonicalError::Overflow));
    assert_eq!(checked_mul_u64(0, u64::MAX), Ok(0));
    assert_eq!(
        checked_ttl_deadline(u64::MAX, 1),
        Err(CanonicalError::Overflow)
    );
    assert_eq!(
        checked_ttl_deadline(1_700_000_000, 86_400),
        Ok(1_700_086_400)
    );
}

#[test]
fn digest_matches_a_frozen_sha256_constant() {
    // Derived once as
    // printf 'metatron/routing/v1/preset\000{"a":1,"b":[true,null,"x/y"]}' | sha256sum
    // and cross-checked with Python's hashlib; the constant is frozen here.
    const KNOWN_DIGEST: &str = "b7d6cc835ef2387ddac1856af99f5b43f3ed465a5a8ca48c4cc33febdd443cc9";

    let value = object(&[
        ("a", CanonicalValue::Int(1)),
        (
            "b",
            CanonicalValue::Array(vec![
                CanonicalValue::Bool(true),
                CanonicalValue::Null,
                CanonicalValue::Str("x/y".to_owned()),
            ]),
        ),
    ]);
    assert_eq!(
        text(&value.to_canonical_bytes()),
        r#"{"a":1,"b":[true,null,"x/y"]}"#
    );
    assert_eq!(value.digest(ArtifactDomain::Preset), KNOWN_DIGEST);
    assert_eq!(
        digest_bytes(ArtifactDomain::Preset, &value.to_canonical_bytes()),
        KNOWN_DIGEST
    );
}
