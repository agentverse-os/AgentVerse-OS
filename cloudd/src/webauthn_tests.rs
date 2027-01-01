//! Tests of the WebAuthn relying party (`webauthn.rs`): a software authenticator that builds what a browser and an
//! authenticator would (`clientDataJSON`, `authData`, the attestation object, COSE keys) and signs with `ring`; the
//! parsers fed truncated, random and oversized bytes. The ceremonies through the real API are in `login_tests.rs`.

use crate::webauthn::{self, Ceremony, CoseKey, Fail, Rp};
use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, RsaKeyPair};

/// An invented RSA-2048 key, PKCS#1 DER (`RSAPrivateKey`) in base64, made for these tests only (ring cannot generate RSA keys).
const RSA_PKCS1_B64: &str = "MIIEowIBAAKCAQEAyGe9PlbPXJmvFv4amd9k7X2e5pGgX/t5oQIHI2iCOdBmQYKSXH8wRXhwC7+PeXLH/K56rMsW0LSeKdt3phnqDDjlbyrRjBso3IqKKmsAltElJvkqChzwja5og2MipIPV7gKnIJagDuIM5dPjyMkHSfgk4XGLkKDQBeXUGVEwfKyoXgwMevVHagHTLv5uevq7lQRwjh3VsCJA2jz6mzPV7Dg30h5hBWPwmE0y4RhyQ+aRQn0kg5wdBWOSfBUa0c43O5OaC4i6xOnQbTghqh13lunFEmGNQsKJW3k/DRt1xhTd5EofhMxo4GRGIspG+fbpqGUEhlM25+uZ3LoceC8pwwIDAQABAoIBACvGFR0HwzV70DXafR79H8OMO+grCPfOKywTEFIYotFUBvHqPmP72CRkgTzfs8wYWTyFNACIP8yIlz+XU5QxduECkILuvGS5DfzWOgW356IJvu67YAZjedvIq8V/IvMCZPkfFThWDlIR6DVPSiLyXig3Dn872PtXVPjk0aZSCKBCh3IWQ2GuI3JAwCm+Eqk7W3Jhm7qqLTypuPklITZeKPN6WjK2G7RC4xQxxd4TlyyjBE817nQFa28LTLClNiGK2buylUsFj+Cx0oOKHIoBjYjuPchrQQ/q7Fvmgw/KM7opWLN/Kakm9T+GQeQaoAKdUoDbtEGDSoYYJb9UUgIkw6ECgYEA5fq05Ft3Le7/47DXngPHon8OHGm1F088viSscEu0//VYnjz3ocK04IcKB4VZg3PD1Ouyq2Rs6YuvD8cRkfjfv6kxKK51HscawQqaRQ4R2hHJVKweypx0q85DhMnnRDjWo8L+bEtFzhLAzofDGq+E3tVky7xlAFvzxW2q2G0mbfMCgYEA3xRtLj15QDoIq4uPVdD0rEnJgtSrRX1wZit3tjkd4m99uu8UyOkvXqCiwTSgdIXPIc4WG5fBkW0aJXbe95Xei8Uq5bg7Bqk1Rwyxo6q518+h+SQ8HfV5VbsVO/cItb0mtoLw8HgyInCVHgoTBxJABT3L5KTQFDjDRgUwZcfZuPECgYBjtYTEFRvg4GQ1VbDGI6FkRG3bx8Dp8ELHtaLFtS0uZDMduBUtHvvI9QNWK2yZ35EiOWZnhMzrnNIzpv1pKlvn/vT/TFQfGffxhiVIl0cKIvgFK/LVqWu0KWOAqQEJxRLaQWqJjUEgjWTmplnisgKLkj13T6ECvNs918RgvUISHQKBgFy2G44dJFhKBjJtRPvQZO95lxMVmby+nkkIBa+o2z+xQFrBZCz/pJ06O4n6ejkTJ3uQL+X10w/CfRxW4+GX2q7SGbrxLy7cgfTuVKGFockMVO+7XHTDAVNc9j0+tNL7MqyljMcT3RotGfwrCa9lqU/EWAnFaWkOEjH2lB+oyFaxAoGBAI1+UkGUvKu+cWx+1f85Ys8G1u//IvCSsWr/akC3fKJPaooaKD9CLdx0xq6lVQaNQsfaF0MZkEzLnXQLTCx9NvORHv9bhsx6nqPD7sn8GXRk8BAmjK9kglAFYvobP9He8VtMBC5YI2QxudAj/qmn3CmH/+XjZfZmF5l6sm0qcdQR";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Alg { Es256, Ed25519, Rs256 }

// ---- a tiny CBOR writer ----

pub(crate) fn cbor_head(major: u8, n: u64) -> Vec<u8> {
    let m = major << 5;
    match n {
        0..=23 => vec![m | n as u8],
        24..=0xff => vec![m | 24, n as u8],
        0x100..=0xffff => { let mut v = vec![m | 25]; v.extend_from_slice(&(n as u16).to_be_bytes()); v }
        0x1_0000..=0xffff_ffff => { let mut v = vec![m | 26]; v.extend_from_slice(&(n as u32).to_be_bytes()); v }
        _ => { let mut v = vec![m | 27]; v.extend_from_slice(&n.to_be_bytes()); v }
    }
}
pub(crate) fn cbor_int(i: i64) -> Vec<u8> { if i >= 0 { cbor_head(0, i as u64) } else { cbor_head(1, (-1 - i) as u64) } }
pub(crate) fn cbor_bytes(b: &[u8]) -> Vec<u8> { let mut v = cbor_head(2, b.len() as u64); v.extend_from_slice(b); v }
pub(crate) fn cbor_text(s: &str) -> Vec<u8> { let mut v = cbor_head(3, s.len() as u64); v.extend_from_slice(s.as_bytes()); v }
pub(crate) fn cbor_map(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> { let mut v = cbor_head(5, entries.len() as u64); for (k, x) in entries { v.extend_from_slice(k); v.extend_from_slice(x); } v }

/// A software authenticator holding one credential.
pub(crate) struct SoftKey {
    pub alg: Alg,
    es: Option<EcdsaKeyPair>,
    ed: Option<Ed25519KeyPair>,
    rsa: Option<RsaKeyPair>,
    pub id: Vec<u8>,
    pub count: u32,
    /// The COSE algorithm the key claims (tests put a wrong one here).
    pub claim_alg: i64,
}

impl SoftKey {
    pub fn new(alg: Alg) -> Self {
        let rng = ring::rand::SystemRandom::new();
        let (es, ed, rsa) = match alg {
            Alg::Es256 => { let p = EcdsaKeyPair::generate_pkcs8(&ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap(); (Some(EcdsaKeyPair::from_pkcs8(&ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING, p.as_ref(), &rng).unwrap()), None, None) }
            Alg::Ed25519 => { let p = Ed25519KeyPair::generate_pkcs8(&rng).unwrap(); (None, Some(Ed25519KeyPair::from_pkcs8(p.as_ref()).unwrap()), None) }
            Alg::Rs256 => { use base64::Engine as _; let der = base64::engine::general_purpose::STANDARD.decode(RSA_PKCS1_B64).unwrap(); (None, None, Some(RsaKeyPair::from_der(&der).unwrap())) }
        };
        let mut id = vec![0u8; 32];
        use ring::rand::SecureRandom;
        rng.fill(&mut id).unwrap();
        let claim_alg = match alg { Alg::Es256 => -7, Alg::Ed25519 => -8, Alg::Rs256 => -257 };
        SoftKey { alg, es, ed, rsa, id, count: 0, claim_alg }
    }
    /// The public key as COSE.
    pub fn cose(&self) -> Vec<u8> {
        match self.alg {
            Alg::Es256 => {
                let p = self.es.as_ref().unwrap().public_key().as_ref().to_vec();
                cbor_map(&[(cbor_int(1), cbor_int(2)), (cbor_int(3), cbor_int(self.claim_alg)), (cbor_int(-1), cbor_int(1)), (cbor_int(-2), cbor_bytes(&p[1..33])), (cbor_int(-3), cbor_bytes(&p[33..65]))])
            }
            Alg::Ed25519 => cbor_map(&[(cbor_int(1), cbor_int(1)), (cbor_int(3), cbor_int(self.claim_alg)), (cbor_int(-1), cbor_int(6)), (cbor_int(-2), cbor_bytes(self.ed.as_ref().unwrap().public_key().as_ref()))]),
            Alg::Rs256 => {
                let c: ring::signature::RsaPublicKeyComponents<Vec<u8>> = self.rsa.as_ref().unwrap().public().into();
                cbor_map(&[(cbor_int(1), cbor_int(3)), (cbor_int(3), cbor_int(self.claim_alg)), (cbor_int(-1), cbor_bytes(&c.n)), (cbor_int(-2), cbor_bytes(&c.e))])
            }
        }
    }
    pub fn sign(&self, msg: &[u8]) -> Vec<u8> {
        let rng = ring::rand::SystemRandom::new();
        match self.alg {
            Alg::Es256 => self.es.as_ref().unwrap().sign(&rng, msg).unwrap().as_ref().to_vec(),
            Alg::Ed25519 => self.ed.as_ref().unwrap().sign(msg).as_ref().to_vec(),
            Alg::Rs256 => { let k = self.rsa.as_ref().unwrap(); let mut s = vec![0u8; k.public().modulus_len()]; k.sign(&ring::signature::RSA_PKCS1_SHA256, &rng, msg, &mut s).unwrap(); s }
        }
    }
}

pub(crate) const UP: u8 = 0x01;
pub(crate) const UV: u8 = 0x04;
pub(crate) const AT: u8 = 0x40;
pub(crate) const ED: u8 = 0x80;

/// authData: the hash of `rp_id`, the flags, the counter, and for a registration the credential data of `key`.
pub(crate) fn auth_data(rp_id: &str, flags: u8, count: u32, key: Option<&SoftKey>) -> Vec<u8> {
    let mut v = webauthn::sha256(rp_id.as_bytes()).to_vec();
    v.push(flags);
    v.extend_from_slice(&count.to_be_bytes());
    if let Some(k) = key {
        v.extend_from_slice(&[0u8; 16]);
        v.extend_from_slice(&(k.id.len() as u16).to_be_bytes());
        v.extend_from_slice(&k.id);
        v.extend_from_slice(&k.cose());
    }
    v
}

pub(crate) fn client_data(kind: &str, challenge: &[u8], origin: &str, cross_origin: Option<bool>) -> Vec<u8> {
    let mut v = serde_json::json!({ "type": kind, "challenge": webauthn::b64url(challenge), "origin": origin });
    if let Some(c) = cross_origin { v["crossOrigin"] = serde_json::json!(c); }
    serde_json::to_vec(&v).unwrap()
}

pub(crate) fn attestation(auth: &[u8]) -> Vec<u8> {
    cbor_map(&[(cbor_text("fmt"), cbor_text("none")), (cbor_text("attStmt"), cbor_map(&[])), (cbor_text("authData"), cbor_bytes(auth))])
}

fn rp() -> Rp { Rp::for_host("box.example", 8445).unwrap() }

#[test]
fn the_relying_party_is_the_host_name_and_never_an_ip_address() {
    let r = rp();
    assert_eq!((r.id.as_str(), r.origins.clone()), ("box.example", vec!["https://box.example".to_string(), "https://box.example:8445".to_string()]));
    assert_eq!(Rp::for_host("Box.Example.", 443).unwrap().origins, vec!["https://box.example".to_string()]);
    for ip in ["100.64.0.9", "10.0.0.1", "::1", "[::1]", "fd7a:115c:a1e0::1", "", "bad host", "evil/x"] { assert_eq!(Rp::for_host(ip, 8445), None, "{ip}"); }
    let o = webauthn::creation_options(&r, &[7; 16], &[1; 32], &[vec![9; 20]]);
    assert_eq!(o["rp"], serde_json::json!({ "id": "box.example", "name": "AgentVerse OS" }));
    assert_eq!(o["pubKeyCredParams"].as_array().unwrap().iter().map(|p| p["alg"].as_i64().unwrap()).collect::<Vec<_>>(), vec![-7, -8, -257]);
    assert_eq!(o["authenticatorSelection"], serde_json::json!({ "residentKey": "required", "requireResidentKey": true, "userVerification": "required" }));
    assert_eq!((o["attestation"].as_str(), o["user"]["name"].as_str(), o["excludeCredentials"][0]["id"].as_str()), (Some("none"), Some("owner"), Some(webauthn::b64url(&[9; 20]).as_str())));
    let g = webauthn::request_options(&r, &[1; 32]);
    assert_eq!((g["rpId"].as_str(), g["userVerification"].as_str(), g["allowCredentials"].as_array().map(|a| a.len())), (Some("box.example"), Some("required"), Some(0)));
}

/// What a browser and an authenticator produce passes for each algorithm: the registration gives the key, the assertion
/// verifies with the stored COSE bytes; one changed byte anywhere breaks it.
#[test]
fn a_software_authenticator_passes_registration_and_assertion_with_each_algorithm() {
    let r = rp();
    for alg in [Alg::Es256, Alg::Ed25519, Alg::Rs256] {
        let k = SoftKey::new(alg);
        let ad = auth_data("box.example", UP | UV | AT | 0x08, 0, Some(&k));
        let cred = webauthn::registration(&r, &attestation(&ad), Some(&k.id)).unwrap();
        assert_eq!((cred.id.clone(), cred.alg, cred.backup_eligible, cred.backup_state), (k.id.clone(), k.claim_alg, true, false), "{alg:?}");
        assert_eq!(CoseKey::stored(&cred.public_key).unwrap().alg(), k.claim_alg);
        let cdj = client_data("webauthn.get", &[3; 32], "https://box.example:8445", Some(false));
        assert_eq!(webauthn::client_data(&cdj, Ceremony::Get, &r).unwrap(), vec![3; 32]);
        let a = auth_data("box.example", UP | UV, 7, None);
        assert_eq!(webauthn::assertion(&r, &a).unwrap().sign_count, 7);
        let mut msg = a.clone();
        msg.extend_from_slice(&webauthn::sha256(&cdj));
        let sig = k.sign(&msg);
        assert!(webauthn::signature_ok(&cred.public_key, &a, &cdj, &sig), "{alg:?}");
        let mut bad = sig.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(!webauthn::signature_ok(&cred.public_key, &a, &cdj, &bad), "{alg:?}: tampered signature");
        let mut a2 = a.clone();
        a2[36] ^= 1;
        assert!(!webauthn::signature_ok(&cred.public_key, &a2, &cdj, &sig), "{alg:?}: tampered authData");
        let mut c2 = cdj.clone();
        c2[5] ^= 1;
        assert!(!webauthn::signature_ok(&cred.public_key, &a, &c2, &sig), "{alg:?}: tampered clientDataJSON");
        // another key's signature
        let other = SoftKey::new(alg);
        if alg != Alg::Rs256 { assert!(!webauthn::signature_ok(&cred.public_key, &a, &cdj, &other.sign(&msg)), "{alg:?}"); }
    }
}

#[test]
fn client_data_is_refused_for_a_wrong_type_origin_cross_origin_or_challenge() {
    let r = rp();
    let ok = |kind: &str, origin: &str, co: Option<bool>| webauthn::client_data(&client_data(kind, &[1; 32], origin, co), Ceremony::Create, &r);
    assert!(ok("webauthn.create", "https://box.example", None).is_ok());
    assert!(ok("webauthn.create", "https://box.example:8445", Some(false)).is_ok());
    assert_eq!(ok("webauthn.get", "https://box.example", None), Err(Fail::Type));
    assert_eq!(ok("payment.get", "https://box.example", None), Err(Fail::Type));
    // another port of the same host is another origin: an app, a preview, Coder
    for o in ["https://box.example:8452", "https://box.example:8444", "https://box.example:443", "http://box.example", "https://box.example.", "https://BOX.example", "https://evil.example", "https://box.example.evil.example", "null", ""] {
        assert_eq!(ok("webauthn.create", o, None), Err(Fail::Origin), "{o}");
    }
    assert_eq!(ok("webauthn.create", "https://box.example", Some(true)), Err(Fail::CrossOrigin));
    let raw = |s: &str| webauthn::client_data(s.as_bytes(), Ceremony::Create, &r);
    assert_eq!(raw(r#"{"type":"webauthn.create","challenge":"AAAA","origin":"https://box.example"}"#), Err(Fail::Challenge));
    assert_eq!(raw(r#"{"type":"webauthn.create","challenge":"!!","origin":"https://box.example"}"#), Err(Fail::Challenge));
    assert_eq!(raw(r#"{"type":"webauthn.create","challenge":"x","origin":"https://box.example","crossOrigin":"true"}"#), Err(Fail::ClientData));
    assert_eq!(raw(r#"{"type":"webauthn.create","type":"webauthn.get","challenge":"x","origin":"https://box.example"}"#), Err(Fail::ClientData), "a repeated key");
    assert_eq!(raw("not json"), Err(Fail::ClientData));
    assert_eq!(raw(""), Err(Fail::Field("clientDataJSON")));
    assert_eq!(webauthn::client_data(&vec![b' '; webauthn::CLIENT_DATA_MAX + 1], Ceremony::Create, &r), Err(Fail::Field("clientDataJSON")));
}

#[test]
fn the_authenticator_data_must_be_ours_present_verified_and_whole() {
    let r = rp();
    let k = SoftKey::new(Alg::Es256);
    let reg = |ad: &[u8]| webauthn::registration(&r, &attestation(ad), None);
    assert!(reg(&auth_data("box.example", UP | UV | AT, 0, Some(&k))).is_ok());
    assert_eq!(reg(&auth_data("evil.example", UP | UV | AT, 0, Some(&k))), Err(Fail::RpId));
    assert_eq!(reg(&auth_data("box.example", UV | AT, 0, Some(&k))), Err(Fail::NoPresence));
    assert_eq!(reg(&auth_data("box.example", UP | AT, 0, Some(&k))), Err(Fail::NoVerification));
    assert_eq!(reg(&auth_data("box.example", UP | UV, 0, None)), Err(Fail::NoCredential));
    // AT claimed without the data; trailing bytes; extensions that are not a map; extensions that are
    assert!(matches!(reg(&auth_data("box.example", UP | UV | AT, 0, None)), Err(Fail::AuthData(_))));
    let mut tail = auth_data("box.example", UP | UV | AT, 0, Some(&k));
    tail.push(0);
    assert!(matches!(reg(&tail), Err(Fail::AuthData(_))));
    let mut ext = auth_data("box.example", UP | UV | AT | ED, 0, Some(&k));
    ext.extend_from_slice(&cbor_map(&[(cbor_text("credProtect"), cbor_int(2))]));
    assert!(reg(&ext).is_ok());
    let mut ext_bad = auth_data("box.example", UP | UV | AT | ED, 0, Some(&k));
    ext_bad.extend_from_slice(&cbor_int(5));
    assert!(matches!(reg(&ext_bad), Err(Fail::AuthData(_))));
    // the raw id must be the attested one
    assert_eq!(webauthn::registration(&r, &attestation(&auth_data("box.example", UP | UV | AT, 0, Some(&k))), Some(&[1, 2, 3])), Err(Fail::Field("rawId")));
    // a credential id of 1024 bytes
    let mut long = SoftKey::new(Alg::Ed25519);
    long.id = vec![7; 1024];
    assert!(matches!(reg(&auth_data("box.example", UP | UV | AT, 0, Some(&long))), Err(Fail::AuthData(_))));
    long.id = vec![7; 1023];
    assert!(reg(&auth_data("box.example", UP | UV | AT, 0, Some(&long))).is_ok());
    // assertions: no attested data, the same flags
    assert!(webauthn::assertion(&r, &auth_data("box.example", UP | UV, 1, None)).is_ok());
    assert_eq!(webauthn::assertion(&r, &auth_data("box.example", UP, 1, None)), Err(Fail::NoVerification));
    assert_eq!(webauthn::assertion(&r, &auth_data("box.example", UV, 1, None)), Err(Fail::NoPresence));
    assert_eq!(webauthn::assertion(&r, &auth_data("other.example", UP | UV, 1, None)), Err(Fail::RpId));
    assert!(matches!(webauthn::assertion(&r, &auth_data("box.example", UP | UV | AT, 1, Some(&k))), Err(Fail::AuthData(_))));
    assert!(matches!(webauthn::assertion(&r, &auth_data("box.example", UP | UV, 1, None)[..36]), Err(Fail::AuthData(_))));
}

#[test]
fn the_cose_key_must_be_exactly_one_of_the_three_algorithms() {
    for alg in [Alg::Es256, Alg::Ed25519, Alg::Rs256] {
        let k = SoftKey::new(alg);
        let (key, used) = CoseKey::parse(&k.cose()).unwrap();
        assert_eq!((key.alg(), used), (k.claim_alg, k.cose().len()));
        assert_eq!(format!("{key:?}"), format!("CoseKey({})", k.claim_alg), "Debug shows the algorithm only");
    }
    let bad = |m: Vec<(Vec<u8>, Vec<u8>)>| CoseKey::parse(&cbor_map(&m)).map(|_| ());
    let x = cbor_bytes(&[1; 32]);
    // ES384, PS256, unknown, none
    for a in [-35, -37, -36, 1, 0] { assert!(matches!(bad(vec![(cbor_int(1), cbor_int(2)), (cbor_int(3), cbor_int(a)), (cbor_int(-1), cbor_int(1)), (cbor_int(-2), x.clone()), (cbor_int(-3), x.clone())]), Err(Fail::Key(_))), "{a}"); }
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(2)), (cbor_int(-1), cbor_int(1))]), Err(Fail::Key(_))), "no alg");
    // the algorithm with the wrong curve, key type, coordinate length; a repeated parameter
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(2)), (cbor_int(3), cbor_int(-7)), (cbor_int(-1), cbor_int(2)), (cbor_int(-2), x.clone()), (cbor_int(-3), x.clone())]), Err(Fail::Key(_))));
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(1)), (cbor_int(3), cbor_int(-7)), (cbor_int(-1), cbor_int(1)), (cbor_int(-2), x.clone()), (cbor_int(-3), x.clone())]), Err(Fail::Key(_))));
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(2)), (cbor_int(3), cbor_int(-7)), (cbor_int(-1), cbor_int(1)), (cbor_int(-2), cbor_bytes(&[1; 31])), (cbor_int(-3), x.clone())]), Err(Fail::Key(_))));
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(1)), (cbor_int(3), cbor_int(-8)), (cbor_int(-1), cbor_int(6)), (cbor_int(-2), x.clone()), (cbor_int(-2), x.clone())]), Err(Fail::Key(_))));
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(1)), (cbor_int(3), cbor_int(-8)), (cbor_int(-1), cbor_int(4)), (cbor_int(-2), x.clone())]), Err(Fail::Key(_))), "X25519 is not a signing key");
    // RSA below 2048 bits, an empty exponent
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(3)), (cbor_int(3), cbor_int(-257)), (cbor_int(-1), cbor_bytes(&[0xc1; 128])), (cbor_int(-2), cbor_bytes(&[1, 0, 1]))]), Err(Fail::Key(_))));
    assert!(matches!(bad(vec![(cbor_int(1), cbor_int(3)), (cbor_int(3), cbor_int(-257)), (cbor_int(-1), cbor_bytes(&[0xc1; 256])), (cbor_int(-2), cbor_bytes(&[0, 0]))]), Err(Fail::Key(_))));
    // a stored key with bytes after it
    let mut k = SoftKey::new(Alg::Ed25519).cose();
    k.push(0);
    assert!(CoseKey::stored(&k).is_err());
    assert!(!webauthn::signature_ok(&k, &[0; 37], b"{}", &[1; 64]));
}

#[test]
fn the_sign_counter_rule_refuses_only_a_count_that_did_not_grow() {
    // 0 passes only while the stored count is 0 (a synced passkey): a key that counted and now says 0 went back
    for (stored, new, ok) in [(0, 0, true), (0, 5, true), (5, 0, false), (9, 0, false), (5, 6, true), (5, 5, false), (5, 4, false), (u32::MAX, 1, false), (u32::MAX, 0, false)] {
        assert_eq!(webauthn::counter_ok(stored, new), ok, "{stored} → {new}");
    }
}

/// A deterministic generator: the same "random" bytes every run.
struct Xs(u64);
impl Xs { fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 } fn bytes(&mut self, n: usize) -> Vec<u8> { (0..n).map(|_| self.next() as u8).collect() } }

/// Every parser over arbitrary bytes: random ones, every truncation and every one-bit change of valid objects, nesting
/// far past the limit, lengths that claim more than there is — never a panic, never a hang.
#[test]
fn every_parser_takes_truncated_random_and_hostile_bytes_without_panicking() {
    let r = rp();
    let feed = |b: &[u8]| {
        let _ = webauthn::auth_data(b);
        let _ = webauthn::attestation_auth_data(b);
        let _ = CoseKey::parse(b);
        let _ = CoseKey::stored(b);
        let _ = webauthn::client_data(b, Ceremony::Get, &r);
        let _ = webauthn::registration(&r, b, None);
        let _ = webauthn::assertion(&r, b);
        let _ = webauthn::signature_ok(b, b, b, b);
        let _ = webauthn::Cbor::new(b).skip(0);
    };
    let mut rng = Xs(0x9e37_79b9_7f4a_7c15);
    for i in 0..4000 { let n = (rng.next() % 600) as usize + (i % 3); feed(&rng.bytes(n)); }
    let k = SoftKey::new(Alg::Rs256);
    let valid = [attestation(&auth_data("box.example", UP | UV | AT | ED, 3, Some(&k))), auth_data("box.example", UP | UV | AT, 0, Some(&SoftKey::new(Alg::Es256))), k.cose(), client_data("webauthn.get", &[1; 32], "https://box.example", Some(false))];
    let mut with_ext = valid[1].clone();
    with_ext[32] |= ED;
    with_ext.extend_from_slice(&cbor_map(&[(cbor_text("x"), cbor_map(&[(cbor_int(1), cbor_head(4, 2)), (cbor_int(2), cbor_int(3))]))]));
    for v in valid.iter().chain(std::iter::once(&with_ext)) {
        for cut in 0..v.len() { feed(&v[..cut]); }
        for bit in 0..(v.len() * 8).min(4000) { let mut b = v.clone(); b[bit / 8] ^= 1 << (bit % 8); feed(&b); }
    }
    // nesting a hundred thousand arrays deep: refused at the depth limit, no stack overflow
    let deep = vec![0x81u8; 100_000];
    assert!(webauthn::Cbor::new(&deep).skip(0).is_err());
    let mut att = cbor_map(&[(cbor_text("attStmt"), deep.clone())]);
    att.truncate(webauthn::ATTESTATION_MAX);
    assert!(webauthn::attestation_auth_data(&att).is_err());
    // lengths that claim more than there is: a byte string of 2^64-1, a map of 2^63 entries, an array of 2^32
    for b in [vec![0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], vec![0xbb, 0x80, 0, 0, 0, 0, 0, 0, 0, 0x01], vec![0x9a, 0xff, 0xff, 0xff, 0xff, 0x00], vec![0x5f, 0x41, 0x00, 0xff], vec![0xbf, 0xff], vec![0x1c], vec![0xff]] {
        feed(&b);
        assert!(webauthn::Cbor::new(&b).skip(0).is_err(), "{b:x?}");
    }
    // an integer key at the edge of i64
    assert!(CoseKey::parse(&[0xa1, 0x3b, 0x80, 0, 0, 0, 0, 0, 0, 0, 0x01]).is_err());
}

#[test]
fn oversized_fields_are_refused_before_they_are_parsed() {
    let r = rp();
    assert_eq!(webauthn::b64url_decode(&"A".repeat(1400), 1023), None);
    assert_eq!(webauthn::b64url_decode(&webauthn::b64url(&[7; 1023]), 1023).map(|v| v.len()), Some(1023));
    assert_eq!(webauthn::b64url_decode(&webauthn::b64url(&[7; 1024]), 1023), None);
    assert_eq!(webauthn::b64url_decode("not base64!", 64), None);
    assert_eq!(webauthn::b64url_decode("AQID", 64), Some(vec![1, 2, 3]));
    assert_eq!(webauthn::b64url_decode("AQID==", 64), Some(vec![1, 2, 3]), "padding is tolerated");
    assert!(matches!(webauthn::auth_data(&vec![0; webauthn::AUTH_DATA_MAX + 1]), Err(Fail::AuthData(_))));
    assert_eq!(webauthn::attestation_auth_data(&vec![0xa0; webauthn::ATTESTATION_MAX + 1]), Err(Fail::Field("attestationObject")));
    assert!(!webauthn::signature_ok(&SoftKey::new(Alg::Es256).cose(), &[0; 37], b"{}", &vec![1; webauthn::SIGNATURE_MAX + 1]));
    // an attestation object with a repeated authData, or none
    let ad = auth_data("box.example", UP | UV | AT, 0, Some(&SoftKey::new(Alg::Es256)));
    let twice = cbor_map(&[(cbor_text("authData"), cbor_bytes(&ad)), (cbor_text("authData"), cbor_bytes(&ad))]);
    assert!(matches!(webauthn::registration(&r, &twice, None), Err(Fail::Cbor(_))));
    assert!(matches!(webauthn::registration(&r, &cbor_map(&[(cbor_text("fmt"), cbor_text("none"))]), None), Err(Fail::Cbor(_))));
    // an attestation statement of any shape is skipped, not read
    let packed = cbor_map(&[(cbor_text("fmt"), cbor_text("packed")), (cbor_text("attStmt"), cbor_map(&[(cbor_text("alg"), cbor_int(-7)), (cbor_text("sig"), cbor_bytes(&[1; 70])), (cbor_text("x5c"), { let mut a = cbor_head(4, 1); a.extend(cbor_bytes(&[2; 500])); a })])), (cbor_text("authData"), cbor_bytes(&ad))]);
    assert!(webauthn::registration(&r, &packed, None).is_ok());
}
