//! A minimal WebAuthn relying party for the panel login (`login.rs`): passkeys with attestation `none`, user verification
//! required, three algorithms — ES256 (-7), EdDSA (-8), RS256 (-257) — verified with `ring`.
//!
//! What it does not do, on purpose: no attestation statement is looked at (the installation trusts whatever authenticator
//! its owner enrols), no token binding, no extensions are read (they are skipped). Everything a browser sends is untrusted
//! bytes: every parser here takes arbitrary input without panicking, with explicit length limits, and a signature is only
//! checked once the credential it claims to be is found (`login.rs`).
//!
//! CBOR: a small reader for the subset WebAuthn needs (`Cbor`) rather than a general crate. The attestation object and the
//! COSE key are tiny maps with text or integer keys; what is not needed (the attestation statement, extensions) is skipped
//! with a depth limit. A general deserializer would accept far more than this ever has to — indefinite lengths, tags,
//! floats as keys — and every one of those is a way in; here they are refused or skipped without being interpreted.

use base64::Engine as _;
use serde_json::{json, Value};

/// The relying party's name the browser shows.
pub const RP_NAME: &str = "AgentVerse OS";
/// The one user of an installation.
pub const USER_NAME: &str = "owner";
/// How long a ceremony may take, as the options tell the browser (the challenge lives as long, `login.rs`).
pub const TIMEOUT_MS: u64 = 300_000;
/// The algorithms accepted, in the order of preference given to the browser.
pub const ALGS: [i64; 3] = [ES256, EDDSA, RS256];
pub const ES256: i64 = -7;
pub const EDDSA: i64 = -8;
pub const RS256: i64 = -257;

/// WebAuthn's own limit on a credential id.
pub const CRED_ID_MAX: usize = 1023;
/// `clientDataJSON`: a browser's is a few hundred bytes (Android adds its package name).
pub const CLIENT_DATA_MAX: usize = 8 * 1024;
/// The attestation object: authData plus a statement that may carry a certificate chain (ignored, but it must fit).
pub const ATTESTATION_MAX: usize = 32 * 1024;
/// authData of a registration: 37 bytes, the AAGUID, a credential id up to 1023 bytes, a COSE key (RSA-8192: ~1 KB) and
/// extensions.
pub const AUTH_DATA_MAX: usize = 4 * 1024;
/// An RSA-8192 signature is 1024 bytes; ECDSA and Ed25519 ones far less.
pub const SIGNATURE_MAX: usize = 1024;
/// A challenge in `clientDataJSON`, at most (ours are 57 bytes).
pub const CHALLENGE_MAX: usize = 128;
/// The user handle the authenticator returns: ours is 16 bytes, WebAuthn allows 64.
pub const USER_HANDLE_MAX: usize = 64;
/// Nested CBOR items a skipped value may have.
const DEPTH_MAX: usize = 16;

const FLAG_UP: u8 = 0x01;
const FLAG_UV: u8 = 0x04;
const FLAG_BE: u8 = 0x08;
const FLAG_BS: u8 = 0x10;
const FLAG_AT: u8 = 0x40;
const FLAG_ED: u8 = 0x80;

/// Why a ceremony was refused — for the log and the tests; the caller of the API only ever hears a generic word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fail {
    /// A field is missing, is not base64url, or is longer than its limit.
    Field(&'static str),
    /// `clientDataJSON` is not the JSON it should be.
    ClientData,
    /// `type` is not the ceremony's.
    Type,
    /// The origin is not one of the panel's.
    Origin,
    /// `crossOrigin: true` — the ceremony ran in a frame of another origin.
    CrossOrigin,
    /// The challenge is unknown, used or expired.
    Challenge,
    /// The CBOR is not what was expected.
    Cbor(&'static str),
    /// authData is shorter or longer than its parts.
    AuthData(&'static str),
    /// `rpIdHash` is not the hash of our RP id.
    RpId,
    /// The user was not present (UP).
    NoPresence,
    /// The user was not verified (UV).
    NoVerification,
    /// A registration without attested credential data (AT).
    NoCredential,
    /// The COSE key is not one of the three algorithms, or not well-formed for its algorithm.
    Key(&'static str),
    /// The credential is unknown or disabled.
    UnknownCredential,
    /// The credential is registered already.
    Registered,
    /// The signature does not verify.
    Signature,
    /// The sign counter did not grow (both non-zero): a cloned authenticator, maybe.
    Counter,
    /// The user handle is not the installation's.
    UserHandle,
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Field(n) => write!(f, "the field {n} is missing, is not base64url or is longer than the limit"),
            Fail::ClientData => write!(f, "clientDataJSON is not understood"),
            Fail::Type => write!(f, "a wrong type in clientDataJSON"),
            Fail::Origin => write!(f, "foreign origin"),
            Fail::CrossOrigin => write!(f, "crossOrigin: true"),
            Fail::Challenge => write!(f, "the challenge is unknown, used or expired"),
            Fail::Cbor(w) => write!(f, "CBOR: {w}"),
            Fail::AuthData(w) => write!(f, "authData: {w}"),
            Fail::RpId => write!(f, "rpIdHash is not ours"),
            Fail::NoPresence => write!(f, "no user presence flag (UP)"),
            Fail::NoVerification => write!(f, "no user verification flag (UV)"),
            Fail::NoCredential => write!(f, "no credential data (AT)"),
            Fail::Key(w) => write!(f, "COSE key: {w}"),
            Fail::UnknownCredential => write!(f, "the passkey is not registered or is disconnected"),
            Fail::Registered => write!(f, "the passkey is registered already"),
            Fail::Signature => write!(f, "the signature does not match"),
            Fail::Counter => write!(f, "the signature counter did not grow"),
            Fail::UserHandle => write!(f, "foreign userHandle"),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// base64url

pub fn b64url(b: &[u8]) -> String { base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b) }

/// base64url without padding (as WebAuthn's JSON has it); padding is tolerated. None for anything else or when the text is
/// longer than `max` bytes would need.
pub fn b64url_decode(s: &str, max: usize) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    if s.len() > max.saturating_mul(4) / 3 + 4 { return None }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).ok().filter(|b| b.len() <= max)
}

// ---------------------------------------------------------------------------------------------------------------------
// The relying party

/// Who the relying party is: the RP id and the origins a ceremony may come from (exact match on `clientDataJSON.origin`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rp {
    pub id: String,
    pub origins: Vec<String>,
}

impl Rp {
    /// The panel's relying party for the host name `host`: the RP id is the name itself, the origins are the panel's
    /// (`https://<host>`) and the "Agents" app's (`https://<host>:<agents_port>`). None when `host` is an IP address — a
    /// passkey needs a domain name; the code login works without one.
    pub fn for_host(host: &str, agents_port: u16) -> Option<Rp> {
        let id = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if id.is_empty() || id.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok() { return None }
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') { return None }
        let mut origins = vec![format!("https://{id}")];
        if agents_port != 443 { origins.push(format!("https://{id}:{agents_port}")); }
        Some(Rp { id, origins })
    }
    pub fn id_hash(&self) -> [u8; 32] { sha256(self.id.as_bytes()) }
}

pub fn sha256(b: &[u8]) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, b);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

/// `navigator.credentials.create` options (the JSON form of `PublicKeyCredentialCreationOptions`): one user for the
/// installation, a discoverable credential with user verification, no attestation.
pub fn creation_options(rp: &Rp, user_id: &[u8], challenge: &[u8], exclude: &[Vec<u8>]) -> Value {
    json!({
        "challenge": b64url(challenge),
        "rp": { "id": rp.id, "name": RP_NAME },
        "user": { "id": b64url(user_id), "name": USER_NAME, "displayName": USER_NAME },
        "pubKeyCredParams": ALGS.iter().map(|a| json!({ "type": "public-key", "alg": a })).collect::<Vec<_>>(),
        "timeout": TIMEOUT_MS,
        "excludeCredentials": exclude.iter().map(|id| json!({ "type": "public-key", "id": b64url(id) })).collect::<Vec<_>>(),
        "authenticatorSelection": { "residentKey": "required", "requireResidentKey": true, "userVerification": "required" },
        "attestation": "none",
    })
}

/// `navigator.credentials.get` options: a discoverable credential (no allow list), user verification required.
pub fn request_options(rp: &Rp, challenge: &[u8]) -> Value {
    json!({ "challenge": b64url(challenge), "rpId": rp.id, "timeout": TIMEOUT_MS, "userVerification": "required", "allowCredentials": [] })
}

// ---------------------------------------------------------------------------------------------------------------------
// clientDataJSON

#[derive(serde::Deserialize)]
struct ClientDataJson {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    cross_origin: Option<bool>,
}

/// `webauthn.create` or `webauthn.get`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ceremony { Create, Get }

/// Checks `clientDataJSON` for a ceremony of `kind`: the type, the origin (exact, one of `rp.origins`), `crossOrigin` not
/// true. Returns the challenge it carries — the caller looks it up and spends it.
pub fn client_data(bytes: &[u8], kind: Ceremony, rp: &Rp) -> Result<Vec<u8>, Fail> {
    if bytes.is_empty() || bytes.len() > CLIENT_DATA_MAX { return Err(Fail::Field("clientDataJSON")) }
    let cd: ClientDataJson = serde_json::from_slice(bytes).map_err(|_| Fail::ClientData)?;
    let want = match kind { Ceremony::Create => "webauthn.create", Ceremony::Get => "webauthn.get" };
    if cd.kind != want { return Err(Fail::Type) }
    if !rp.origins.iter().any(|o| *o == cd.origin) { return Err(Fail::Origin) }
    if cd.cross_origin == Some(true) { return Err(Fail::CrossOrigin) }
    // the core's challenges carry their own tag (`login::Login::challenge`): their length is fixed there; here only bounds
    let challenge = b64url_decode(&cd.challenge, CHALLENGE_MAX).ok_or(Fail::Challenge)?;
    if challenge.len() < 16 { return Err(Fail::Challenge) }
    Ok(challenge)
}

// ---------------------------------------------------------------------------------------------------------------------
// CBOR: the subset WebAuthn needs

/// A reader over CBOR bytes. Definite lengths only (CTAP2's canonical form has no other); every length is checked against
/// what is left; nesting is limited.
pub struct Cbor<'a> {
    b: &'a [u8],
    at: usize,
}

type CborResult<T> = Result<T, Fail>;

impl<'a> Cbor<'a> {
    pub fn new(b: &'a [u8]) -> Self { Self { b, at: 0 } }
    /// Bytes read so far.
    pub fn pos(&self) -> usize { self.at }
    fn byte(&mut self) -> CborResult<u8> {
        let v = *self.b.get(self.at).ok_or(Fail::Cbor("cut short"))?;
        self.at += 1;
        Ok(v)
    }
    fn take(&mut self, n: u64) -> CborResult<&'a [u8]> {
        let left = (self.b.len() - self.at) as u64;
        if n > left { return Err(Fail::Cbor("the length is more than the data")) }
        let n = n as usize;
        let s = &self.b[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn uint(&mut self, n: usize) -> CborResult<u64> {
        let s = self.take(n as u64)?;
        Ok(s.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64))
    }
    /// The major type and its argument. Indefinite lengths and the reserved values are refused.
    fn head(&mut self) -> CborResult<(u8, u64)> {
        let ib = self.byte()?;
        let (major, info) = (ib >> 5, ib & 0x1f);
        let arg = match info {
            0..=23 => info as u64,
            24 => self.uint(1)?,
            25 => self.uint(2)?,
            26 => self.uint(4)?,
            27 => self.uint(8)?,
            31 => return Err(Fail::Cbor("indefinite length")),
            _ => return Err(Fail::Cbor("reserved value")),
        };
        Ok((major, arg))
    }
    pub fn peek_major(&self) -> Option<u8> { self.b.get(self.at).map(|b| b >> 5) }
    /// An integer (major 0 or 1) that fits an i64.
    pub fn int(&mut self) -> CborResult<i64> {
        match self.head()? {
            (0, n) if n <= i64::MAX as u64 => Ok(n as i64),
            (1, n) if n <= i64::MAX as u64 => Ok(-1 - n as i64),
            (0 | 1, _) => Err(Fail::Cbor("integer out of range")),
            _ => Err(Fail::Cbor("an integer was expected")),
        }
    }
    pub fn bytes(&mut self) -> CborResult<&'a [u8]> {
        match self.head()? { (2, n) => self.take(n), _ => Err(Fail::Cbor("a byte string was expected")) }
    }
    pub fn text(&mut self) -> CborResult<&'a str> {
        match self.head()? { (3, n) => std::str::from_utf8(self.take(n)?).map_err(|_| Fail::Cbor("the text is not UTF-8")), _ => Err(Fail::Cbor("a text was expected")) }
    }
    /// A map's number of entries. Each entry takes at least two bytes, so a count the data cannot hold is refused at once.
    pub fn map(&mut self) -> CborResult<u64> {
        match self.head()? {
            (5, n) if n.saturating_mul(2) <= (self.b.len() - self.at) as u64 => Ok(n),
            (5, _) => Err(Fail::Cbor("the map has more entries than there is data")),
            _ => Err(Fail::Cbor("a map was expected")),
        }
    }
    /// Skip one item of any kind, nested at most `DEPTH_MAX` deep. Every item takes at least one byte, so the work is bounded
    /// by the input's length.
    pub fn skip(&mut self, depth: usize) -> CborResult<()> {
        if depth > DEPTH_MAX { return Err(Fail::Cbor("too deep")) }
        let (major, arg) = self.head()?;
        match major {
            0 | 1 | 7 => Ok(()),
            2 | 3 => self.take(arg).map(|_| ()),
            4 => { for _ in 0..arg { self.skip(depth + 1)?; } Ok(()) }
            5 => { for _ in 0..arg { self.skip(depth + 1)?; self.skip(depth + 1)?; } Ok(()) }
            6 => self.skip(depth + 1),
            _ => Err(Fail::Cbor("unknown type")),
        }
    }
}

/// `authData` of an attestation object (`{fmt, attStmt, authData}`); the statement is skipped, never read. Each key at most
/// once, nothing after the map.
pub fn attestation_auth_data(att: &[u8]) -> Result<&[u8], Fail> {
    if att.is_empty() || att.len() > ATTESTATION_MAX { return Err(Fail::Field("attestationObject")) }
    let mut c = Cbor::new(att);
    let n = c.map()?;
    if n > 8 { return Err(Fail::Cbor("extra entries")) }
    let (mut auth, mut fmt, mut stmt) = (None, false, false);
    for _ in 0..n {
        match c.text()? {
            "authData" => { if auth.is_some() { return Err(Fail::Cbor("authData twice")) } auth = Some(c.bytes()?); }
            "fmt" => { if fmt { return Err(Fail::Cbor("fmt twice")) } fmt = true; c.text()?; }
            "attStmt" => { if stmt { return Err(Fail::Cbor("attStmt twice")) } stmt = true; c.skip(1)?; }
            _ => c.skip(1)?,
        }
    }
    if c.pos() != att.len() { return Err(Fail::Cbor("data after the object")) }
    auth.ok_or(Fail::Cbor("no authData"))
}

// ---------------------------------------------------------------------------------------------------------------------
// COSE keys

/// A public key of one of the three algorithms, as checked.
#[derive(Clone, PartialEq, Eq)]
pub enum CoseKey {
    /// P-256, uncompressed point (0x04 ‖ x ‖ y).
    Es256 { point: [u8; 65] },
    Ed25519 { x: [u8; 32] },
    /// Modulus and exponent, big-endian without leading zeros.
    Rs256 { n: Vec<u8>, e: Vec<u8> },
}

impl std::fmt::Debug for CoseKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "CoseKey({})", self.alg()) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CoseVal<'a> { Int(i64), Bytes(&'a [u8]), Other }

impl CoseKey {
    pub fn alg(&self) -> i64 { match self { CoseKey::Es256 { .. } => ES256, CoseKey::Ed25519 { .. } => EDDSA, CoseKey::Rs256 { .. } => RS256 } }

    /// A COSE_Key at the start of `b`: the key and the bytes it took. Integer keys only, each at most once; the parameters
    /// must be exactly those of its algorithm.
    pub fn parse(b: &[u8]) -> Result<(CoseKey, usize), Fail> {
        let mut c = Cbor::new(b);
        let n = c.map()?;
        if n == 0 || n > 16 { return Err(Fail::Key("the number of parameters")) }
        let mut f: Vec<(i64, CoseVal)> = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let k = c.int()?;
            let v = match c.peek_major() { Some(0 | 1) => CoseVal::Int(c.int()?), Some(2) => CoseVal::Bytes(c.bytes()?), _ => { c.skip(1)?; CoseVal::Other } };
            if f.iter().any(|(x, _)| *x == k) { return Err(Fail::Key("a parameter twice")) }
            f.push((k, v));
        }
        let get = |k: i64| f.iter().find(|(x, _)| *x == k).map(|(_, v)| *v);
        let int = |k: i64| match get(k) { Some(CoseVal::Int(v)) => Some(v), _ => None };
        let bytes = |k: i64| match get(k) { Some(CoseVal::Bytes(v)) => Some(v), _ => None };
        let key = match int(3) {
            Some(ES256) => {
                if int(1) != Some(2) || int(-1) != Some(1) { return Err(Fail::Key("ES256: not EC2 P-256")) }
                let (x, y) = (bytes(-2).ok_or(Fail::Key("ES256: no x"))?, bytes(-3).ok_or(Fail::Key("ES256: no y"))?);
                if x.len() != 32 || y.len() != 32 { return Err(Fail::Key("ES256: the length of the coordinates")) }
                let mut point = [0u8; 65];
                point[0] = 4;
                point[1..33].copy_from_slice(x);
                point[33..].copy_from_slice(y);
                CoseKey::Es256 { point }
            }
            Some(EDDSA) => {
                if int(1) != Some(1) || int(-1) != Some(6) { return Err(Fail::Key("EdDSA: not OKP Ed25519")) }
                let x = bytes(-2).ok_or(Fail::Key("EdDSA: no x"))?;
                let x: [u8; 32] = x.try_into().map_err(|_| Fail::Key("EdDSA: the length of x"))?;
                CoseKey::Ed25519 { x }
            }
            Some(RS256) => {
                if int(1) != Some(3) { return Err(Fail::Key("RS256: not RSA")) }
                let strip = |v: &[u8]| { let i = v.iter().position(|b| *b != 0).unwrap_or(v.len()); v[i..].to_vec() };
                let n = strip(bytes(-1).ok_or(Fail::Key("RS256: no n"))?);
                let e = strip(bytes(-2).ok_or(Fail::Key("RS256: no e"))?);
                if n.len() < 256 || n.len() > 1024 { return Err(Fail::Key("RS256: the modulus is not 2048–8192 bits")) }
                if e.is_empty() || e.len() > 5 { return Err(Fail::Key("RS256: the exponent")) }
                CoseKey::Rs256 { n, e }
            }
            Some(_) => return Err(Fail::Key("the algorithm is not one of the three")),
            None => return Err(Fail::Key("no algorithm")),
        };
        Ok((key, c.pos()))
    }

    /// A stored key (the COSE bytes the registration kept): the whole of `b` must be the key.
    pub fn stored(b: &[u8]) -> Result<CoseKey, Fail> {
        let (k, used) = CoseKey::parse(b)?;
        if used != b.len() { return Err(Fail::Key("data after the key")) }
        Ok(k)
    }

    pub fn verify(&self, msg: &[u8], sig: &[u8]) -> bool {
        use ring::signature;
        if sig.is_empty() || sig.len() > SIGNATURE_MAX { return false }
        match self {
            CoseKey::Es256 { point } => signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, &point[..]).verify(msg, sig).is_ok(),
            CoseKey::Ed25519 { x } => signature::UnparsedPublicKey::new(&signature::ED25519, &x[..]).verify(msg, sig).is_ok(),
            CoseKey::Rs256 { n, e } => signature::RsaPublicKeyComponents { n: &n[..], e: &e[..] }.verify(&signature::RSA_PKCS1_2048_8192_SHA256, msg, sig).is_ok(),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// authData

/// What authData says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthData<'a> {
    pub rp_id_hash: [u8; 32],
    pub flags: u8,
    pub sign_count: u32,
    pub credential: Option<Attested<'a>>,
}

/// The attested credential data of a registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attested<'a> {
    pub id: &'a [u8],
    /// The COSE key's own bytes, as kept for later logins.
    pub key_bytes: &'a [u8],
    pub key: CoseKey,
}

impl AuthData<'_> {
    pub fn up(&self) -> bool { self.flags & FLAG_UP != 0 }
    pub fn uv(&self) -> bool { self.flags & FLAG_UV != 0 }
    pub fn backup_eligible(&self) -> bool { self.flags & FLAG_BE != 0 }
    pub fn backup_state(&self) -> bool { self.flags & FLAG_BS != 0 }
}

/// authData: rpIdHash (32) ‖ flags (1) ‖ signCount (4) ‖ [attested credential data] ‖ [extensions]. Every part is checked
/// against what is left; nothing may follow.
pub fn auth_data(b: &[u8]) -> Result<AuthData<'_>, Fail> {
    if b.len() < 37 { return Err(Fail::AuthData("shorter than 37 bytes")) }
    if b.len() > AUTH_DATA_MAX { return Err(Fail::AuthData("longer than the limit")) }
    let mut rp_id_hash = [0u8; 32];
    rp_id_hash.copy_from_slice(&b[..32]);
    let flags = b[32];
    let sign_count = u32::from_be_bytes([b[33], b[34], b[35], b[36]]);
    let mut at = 37;
    let credential = if flags & FLAG_AT != 0 {
        if b.len() < at + 18 { return Err(Fail::AuthData("the key data is cut short")) }
        at += 16; // AAGUID: not looked at (attestation none)
        let len = u16::from_be_bytes([b[at], b[at + 1]]) as usize;
        at += 2;
        if len == 0 || len > CRED_ID_MAX { return Err(Fail::AuthData("the length of the key id")) }
        if b.len() < at + len { return Err(Fail::AuthData("the key id is cut short")) }
        let id = &b[at..at + len];
        at += len;
        let (key, used) = CoseKey::parse(&b[at..])?;
        let key_bytes = &b[at..at + used];
        at += used;
        Some(Attested { id, key_bytes, key })
    } else { None };
    if flags & FLAG_ED != 0 {
        let mut c = Cbor::new(&b[at..]);
        if c.peek_major() != Some(5) { return Err(Fail::AuthData("the extensions are not a map")) }
        c.skip(0)?;
        at += c.pos();
    }
    if at != b.len() { return Err(Fail::AuthData("data after the parts")) }
    Ok(AuthData { rp_id_hash, flags, sign_count, credential })
}

/// A credential a registration produced, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCredential {
    pub id: Vec<u8>,
    pub public_key: Vec<u8>,
    pub alg: i64,
    pub sign_count: u32,
    pub backup_eligible: bool,
    pub backup_state: bool,
}

/// The authenticator part of a registration (the client data was checked and its challenge spent by the caller): the
/// attestation object's authData for our RP id, UP and UV and AT, a credential id within the limit, a key of one of the
/// three algorithms. `raw_id`, when the client sent it, must be the same id.
pub fn registration(rp: &Rp, attestation_object: &[u8], raw_id: Option<&[u8]>) -> Result<NewCredential, Fail> {
    let ad = auth_data(attestation_auth_data(attestation_object)?)?;
    check_flags(rp, &ad)?;
    let cred = ad.credential.as_ref().ok_or(Fail::NoCredential)?;
    if raw_id.is_some_and(|r| r != cred.id) { return Err(Fail::Field("rawId")) }
    Ok(NewCredential { id: cred.id.to_vec(), public_key: cred.key_bytes.to_vec(), alg: cred.key.alg(), sign_count: ad.sign_count, backup_eligible: ad.backup_eligible(), backup_state: ad.backup_state() })
}

/// The authenticator part of a login, before the signature: authData of our RP id with UP and UV, without attested data.
pub fn assertion<'a>(rp: &Rp, authenticator_data: &'a [u8]) -> Result<AuthData<'a>, Fail> {
    let ad = auth_data(authenticator_data)?;
    check_flags(rp, &ad)?;
    if ad.credential.is_some() { return Err(Fail::AuthData("key data in a sign-in")) }
    Ok(ad)
}

fn check_flags(rp: &Rp, ad: &AuthData) -> Result<(), Fail> {
    if !same_bytes(&ad.rp_id_hash, &rp.id_hash()) { return Err(Fail::RpId) }
    if !ad.up() { return Err(Fail::NoPresence) }
    if !ad.uv() { return Err(Fail::NoVerification) }
    Ok(())
}

/// The signature of a login: over `authData ‖ SHA-256(clientDataJSON)`, with the stored key.
pub fn signature_ok(stored_key: &[u8], authenticator_data: &[u8], client_data_json: &[u8], signature: &[u8]) -> bool {
    let Ok(key) = CoseKey::stored(stored_key) else { return false };
    let mut msg = Vec::with_capacity(authenticator_data.len() + 32);
    msg.extend_from_slice(authenticator_data);
    msg.extend_from_slice(&sha256(client_data_json));
    key.verify(&msg, signature)
}

/// The sign counter rule: once the stored count is non-zero, the new one must be greater — 0 included (a key that counted
/// and now says 0 is as suspect as one that went back). While the stored count is 0 anything goes: synced passkeys report 0
/// for ever.
pub fn counter_ok(stored: u32, new: u32) -> bool { stored == 0 || new > stored }

/// Comparison that takes the same time whatever the place of the first difference.
pub fn same_bytes(a: &[u8], b: &[u8]) -> bool { a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0 }

/// The transports a registration reported, as kept: known words only, at most eight.
pub fn transports(v: &[String]) -> Vec<String> {
    const KNOWN: [&str; 6] = ["usb", "nfc", "ble", "internal", "hybrid", "smart-card"];
    let mut out: Vec<String> = v.iter().filter(|t| KNOWN.contains(&t.as_str())).take(8).cloned().collect();
    out.sort();
    out.dedup();
    out
}
