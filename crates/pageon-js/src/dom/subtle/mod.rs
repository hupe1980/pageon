//! Web Crypto's `crypto.subtle`: digests, signatures, encryption, derived and wrapped keys.
//!
//! Every random value (keys, padding, blinding) comes from the document's crypto stream, which
//! is keyed through the environment: a replay generates the same keys and sends the same bytes.
//! ECDSA signs deterministically (RFC 6979). What an algorithm can cost in one call is bounded
//! ([`MAX_ROUNDS`], [`rsa::MAX_GENERATED`]), because the time limit of a script cannot interrupt
//! it.

mod cipher;
pub(crate) mod keys;
mod rsa;

use std::rc::Rc;

use aws_lc_rs::{agreement, digest, hkdf, hmac, pbkdf2, signature};
use serde_json::{Value as Json, json};

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::Iface;
use crate::realm::Slot;

use keys::Data;

/// Most PBKDF2 rounds of one call, over all blocks of the output (one or two seconds; password
/// managers use up to two million).
const MAX_ROUNDS: u64 = 10_000_000;

/// The algorithms, as `CryptoKey.algorithm.name` spells them.
const ALGORITHMS: [&str; 17] = [
    "SHA-1",
    "SHA-256",
    "SHA-384",
    "SHA-512",
    "HMAC",
    "AES-CBC",
    "AES-CTR",
    "AES-GCM",
    "RSASSA-PKCS1-v1_5",
    "RSA-PSS",
    "RSA-OAEP",
    "ECDSA",
    "ECDH",
    "Ed25519",
    "X25519",
    "HKDF",
    "PBKDF2",
];

/// A Web Crypto key.
#[derive(Debug, Clone)]
pub struct Key {
    /// `public`, `private` or `secret`.
    kind: &'static str,
    /// `algorithm` (as JSON: `{name, hash, length, namedCurve, modulusLength, publicExponent}`).
    algorithm: Json,
    /// `usages`.
    usages: Vec<&'static str>,
    /// `extractable`.
    extractable: bool,
    /// The key itself.
    material: Material,
}

/// Key material.
#[derive(Debug, Clone)]
enum Material {
    /// HMAC and AES keys, and the input of PBKDF2 and HKDF.
    Secret(Vec<u8>),
    /// A P-256 private scalar (32 bytes), with its public key.
    EcPrivate(Vec<u8>, Vec<u8>),
    /// A P-256 public key (SEC1 uncompressed, 65 bytes).
    EcPublic(Vec<u8>),
    /// An Ed25519 seed or X25519 scalar, with its public key.
    OkpPrivate([u8; 32], [u8; 32]),
    /// An Ed25519 or X25519 public key.
    OkpPublic([u8; 32]),
    /// An RSA private key.
    RsaPrivate(Rc<::rsa::PrivateKey>),
    /// An RSA public key.
    RsaPublic(Rc<::rsa::PublicKey>),
}

impl Key {
    fn name(&self) -> &str {
        self.algorithm["name"].as_str().unwrap_or_default()
    }

    fn hash(&self) -> &str {
        self.algorithm["hash"]["name"].as_str().unwrap_or_default()
    }

    /// Fails unless this key is for `usage` with the algorithm `a`.
    fn check(&self, a: &Algorithm, usage: &str, op: &str) -> R<()> {
        if self.name() != a.name {
            return Err(access(
                op,
                &format!(
                    "the key is for {}, the algorithm is {}.",
                    self.name(),
                    a.name
                ),
            ));
        }
        if !self.usages.contains(&usage) {
            return Err(access(
                op,
                &format!("key.usages does not permit this operation ({usage})."),
            ));
        }
        Ok(())
    }
}

/// An algorithm argument: its canonical name, and the object its parameters are read from.
struct Algorithm {
    name: &'static str,
    params: Value,
}

impl Algorithm {
    fn new(cx: &mut Cx<'_, '_, '_>, v: &Value, op: &str) -> R<Self> {
        let name = name_of(cx, v, op)?;
        Ok(Self {
            name: canonical(&name).ok_or_else(|| unsupported(op, &name))?,
            params: v.clone(),
        })
    }

    fn hash(&self, cx: &mut Cx<'_, '_, '_>, op: &str) -> R<&'static str> {
        let h = member(cx, &self.params, "hash")?.ok_or_else(|| self.missing(op, "hash"))?;
        let h = name_of(cx, &h, op)?;
        canonical(&h)
            .filter(|c| c.starts_with("SHA-"))
            .ok_or_else(|| unsupported(op, &h))
    }

    fn bytes(&self, cx: &mut Cx<'_, '_, '_>, name: &str) -> R<Option<Vec<u8>>> {
        match member(cx, &self.params, name)? {
            Some(v) => bytes(cx, &v).map(Some),
            None => Ok(None),
        }
    }

    fn need_bytes(&self, cx: &mut Cx<'_, '_, '_>, op: &str, name: &str) -> R<Vec<u8>> {
        self.bytes(cx, name)?.ok_or_else(|| self.missing(op, name))
    }

    fn number(&self, cx: &mut Cx<'_, '_, '_>, name: &str) -> R<Option<u32>> {
        match member(cx, &self.params, name)? {
            Some(v) => {
                let l = cx.local(&v);
                crate::cv::int_enforced::<u32>(cx, l).map(Some)
            }
            None => Ok(None),
        }
    }

    fn need_number(&self, cx: &mut Cx<'_, '_, '_>, op: &str, name: &str) -> R<u32> {
        self.number(cx, name)?.ok_or_else(|| self.missing(op, name))
    }

    /// Fails unless the curve is the one that is supported.
    fn curve(&self, cx: &mut Cx<'_, '_, '_>, op: &str) -> R<()> {
        let c = member(cx, &self.params, "namedCurve")?
            .ok_or_else(|| self.missing(op, "namedCurve"))?;
        let l = cx.local(&c);
        match crate::cv::string(cx, l)?.as_str() {
            "P-256" => Ok(()),
            c => Err(unsupported(op, &format!("{} {c}", self.name))),
        }
    }

    fn missing(&self, op: &str, name: &str) -> Error {
        Error::Type(format!(
            "Failed to execute '{op}' on 'SubtleCrypto': {}: {name} is missing.",
            self.name
        ))
    }
}

fn dom(name: &'static str, op: &str, why: &str) -> Error {
    Error::dom(
        name,
        format!("Failed to execute '{op}' on 'SubtleCrypto': {why}"),
    )
}

fn unsupported(op: &str, name: &str) -> Error {
    dom(
        "NotSupportedError",
        op,
        &format!(
            "Algorithm: {name} is not supported by pageon (SHA-1/256/384/512, HMAC, AES-CBC/CTR/GCM, RSA-OAEP, RSA-PSS, RSASSA-PKCS1-v1_5, ECDSA and ECDH with P-256, Ed25519, X25519, HKDF, PBKDF2)."
        ),
    )
}

fn op_error(op: &str, why: &str) -> Error {
    dom("OperationError", op, why)
}

fn access(op: &str, why: &str) -> Error {
    dom("InvalidAccessError", op, why)
}

fn from_json(cx: &mut Cx<'_, '_, '_>, j: &Json) -> R<Value> {
    let s = cx.str(&j.to_string());
    let v = v8::json::parse(cx.scope, s).ok_or(Error::Terminated)?;
    Ok(cx.keep(v))
}

/// A member of an object, unless it is undefined.
fn member(cx: &mut Cx<'_, '_, '_>, v: &Value, name: &str) -> R<Option<Value>> {
    let l = cx.local(v);
    let Ok(o) = v8::Local::<v8::Object>::try_from(l) else {
        return Ok(None);
    };
    let key = cx.str(name);
    let m = o.get(cx.scope, key.into()).ok_or(Error::Terminated)?;
    Ok((!m.is_undefined()).then(|| cx.keep(m)))
}

/// Bytes of a `BufferSource`.
pub(super) fn bytes(cx: &mut Cx<'_, '_, '_>, v: &Value) -> R<Vec<u8>> {
    let l = cx.local(v);
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(l) {
        let mut buf = vec![0; view.byte_length()];
        view.copy_contents(&mut buf);
        return Ok(buf);
    }
    if let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(l) {
        let len = ab.byte_length();
        let store = ab.get_backing_store();
        return Ok(store.iter().take(len).map(std::cell::Cell::get).collect());
    }
    Err(Error::Type(
        "The provided value is not of type '(ArrayBuffer or ArrayBufferView)'.".into(),
    ))
}

/// The name of an `AlgorithmIdentifier`: a string, or an object with a `name`.
fn name_of(cx: &mut Cx<'_, '_, '_>, v: &Value, op: &str) -> R<String> {
    let l = cx.local(v);
    let l = if l.is_object() {
        let n = member(cx, v, "name")?.ok_or_else(|| {
            Error::Type(format!(
                "Failed to execute '{op}' on 'SubtleCrypto': Algorithm: name is missing."
            ))
        })?;
        cx.local(&n)
    } else {
        l
    };
    crate::cv::string(cx, l)
}

/// The canonical algorithm name, or `None` if pageon does not support it.
fn canonical(name: &str) -> Option<&'static str> {
    ALGORITHMS
        .into_iter()
        .find(|a| a.eq_ignore_ascii_case(name))
}

fn digest_alg(h: &str) -> &'static digest::Algorithm {
    match h {
        "SHA-1" => &digest::SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-384" => &digest::SHA384,
        "SHA-512" => &digest::SHA512,
        _ => &digest::SHA256,
    }
}

fn hmac_alg(h: &str) -> hmac::Algorithm {
    match h {
        "SHA-1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-384" => hmac::HMAC_SHA384,
        "SHA-512" => hmac::HMAC_SHA512,
        _ => hmac::HMAC_SHA256,
    }
}

fn random(cx: &Cx<'_, '_, '_>, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    cx.st().crypto.fill(&mut b);
    b
}

fn key_of(cx: &Cx<'_, '_, '_>, key: Obj) -> R<Key> {
    match cx.st().slot(key.slab()?) {
        Some(Slot::CryptoKey(k)) => Ok((**k).clone()),
        _ => Err(Error::Type(
            "The provided value is not of type 'CryptoKey'.".into(),
        )),
    }
}

fn new_key(cx: &mut Cx<'_, '_, '_>, k: Key) -> Value {
    let o = cx.alloc(Iface::CryptoKey, Slot::CryptoKey(Box::new(k)));
    let w: v8::Local<v8::Value> = cx.wrap(o).into();
    cx.keep(w)
}

/// Settles a promise with `r`.
fn settle(cx: &mut Cx<'_, '_, '_>, r: R<Value>) -> R<Value> {
    match r {
        Ok(v) => {
            let l = cx.local(&v);
            crate::dom::net::settled(cx, Ok(l))
        }
        Err(Error::Terminated) => Err(Error::Terminated),
        Err(e) => crate::dom::net::settled(cx, Err(e)),
    }
}

/// Settles a promise with an `ArrayBuffer` of `r`'s bytes, or its error.
fn settle_bytes(cx: &mut Cx<'_, '_, '_>, r: R<Vec<u8>>) -> R<Value> {
    let r = r.map(|b| crate::dom::blobs::array_buffer(cx, &b));
    settle(cx, r)
}

// ----- operations -----

fn sign(cx: &mut Cx<'_, '_, '_>, algorithm: &Value, key: Obj, data: &Value) -> R<Vec<u8>> {
    const OP: &str = "sign";
    let a = Algorithm::new(cx, algorithm, OP)?;
    let k = key_of(cx, key)?;
    k.check(&a, "sign", OP)?;
    let d = bytes(cx, data)?;
    let failed = || op_error(OP, "signing failed.");
    match &k.material {
        Material::Secret(s) => Ok(hmac::sign(&hmac::Key::new(hmac_alg(k.hash()), s), &d)
            .as_ref()
            .to_vec()),
        Material::EcPrivate(s, _) => {
            use p256::ecdsa::signature::hazmat::PrehashSigner as _;
            let prehash = digest::digest(digest_alg(a.hash(cx, OP)?), &d);
            let sk = p256::ecdsa::SigningKey::from_slice(s).map_err(|_| failed())?;
            // RFC 6979: deterministic, so a replay sends the same signature.
            let sig: p256::ecdsa::Signature =
                sk.sign_prehash(prehash.as_ref()).map_err(|_| failed())?;
            Ok(sig.to_bytes().to_vec())
        }
        Material::OkpPrivate(s, _) => {
            let kp = signature::Ed25519KeyPair::from_seed_unchecked(s).map_err(|_| failed())?;
            Ok(kp.sign(&d).as_ref().to_vec())
        }
        Material::RsaPrivate(sk) => {
            let salt = rsa::salt(cx, &a, OP)?;
            let prehash = digest::digest(digest_alg(k.hash()), &d);
            rsa::sign(sk, k.hash(), salt, prehash.as_ref(), cx.st().crypto.rng()).ok_or_else(failed)
        }
        _ => Err(failed()),
    }
}

fn verify(
    cx: &mut Cx<'_, '_, '_>,
    algorithm: &Value,
    key: Obj,
    sig: &Value,
    data: &Value,
) -> R<bool> {
    const OP: &str = "verify";
    let a = Algorithm::new(cx, algorithm, OP)?;
    let k = key_of(cx, key)?;
    k.check(&a, "verify", OP)?;
    let s = bytes(cx, sig)?;
    let d = bytes(cx, data)?;
    Ok(match &k.material {
        Material::Secret(key) => {
            hmac::verify(&hmac::Key::new(hmac_alg(k.hash()), key), &d, &s).is_ok()
        }
        Material::EcPublic(p) => {
            use p256::ecdsa::signature::hazmat::PrehashVerifier as _;
            let prehash = digest::digest(digest_alg(a.hash(cx, OP)?), &d);
            match (
                p256::ecdsa::VerifyingKey::from_sec1_bytes(p),
                p256::ecdsa::Signature::from_slice(&s),
            ) {
                (Ok(vk), Ok(sig)) => vk.verify_prehash(prehash.as_ref(), &sig).is_ok(),
                _ => false,
            }
        }
        Material::OkpPublic(p) => signature::UnparsedPublicKey::new(&signature::ED25519, p)
            .verify(&d, &s)
            .is_ok(),
        Material::RsaPublic(pk) => {
            let salt = rsa::salt(cx, &a, OP)?;
            let prehash = digest::digest(digest_alg(k.hash()), &d);
            rsa::verify(pk, k.hash(), salt, prehash.as_ref(), &s)
        }
        _ => false,
    })
}

/// Encrypts or decrypts `data` (`encrypt` says which) with a key that allows `usage`.
fn crypt(
    cx: &mut Cx<'_, '_, '_>,
    op: &str,
    algorithm: &Value,
    key: Obj,
    usage: &str,
    encrypt: bool,
    data: Vec<u8>,
) -> R<Vec<u8>> {
    let a = Algorithm::new(cx, algorithm, op)?;
    let k = key_of(cx, key)?;
    k.check(&a, usage, op)?;
    // One message for every failed decryption: which check failed is not the page's to know.
    let failed = || op_error(op, "The operation failed for an operation-specific reason.");
    match &k.material {
        Material::Secret(s) => {
            let p = cipher::Params::new(cx, &a, op)?;
            p.run(s, encrypt, data).ok_or_else(failed)
        }
        Material::RsaPublic(pk) => {
            let label = a.bytes(cx, "label")?.unwrap_or_default();
            rsa::encrypt(pk, k.hash(), label, &data, cx.st().crypto.rng())
                .ok_or_else(|| op_error(op, "the data is too long for the RSA key."))
        }
        Material::RsaPrivate(sk) => {
            let label = a.bytes(cx, "label")?.unwrap_or_default();
            rsa::decrypt(sk, k.hash(), label, &data, cx.st().crypto.rng()).ok_or_else(failed)
        }
        _ => Err(failed()),
    }
}

/// The bits `a` derives from the key `k`; all there are when `bits` is `None`.
fn derive(
    cx: &mut Cx<'_, '_, '_>,
    op: &str,
    a: &Algorithm,
    k: &Key,
    bits: Option<u32>,
) -> R<Vec<u8>> {
    let failed = || op_error(op, "the key could not be derived.");
    if let Material::EcPrivate(..) | Material::OkpPrivate(..) = k.material {
        let mut secret = agree(cx, op, a, k)?;
        if let Some(bits) = bits {
            let len = (bits as usize).div_ceil(8);
            if len > secret.len() {
                return Err(op_error(op, "the shared secret has only 256 bits."));
            }
            secret.truncate(len);
            if let (Some(last), 1..) = (secret.last_mut(), bits % 8) {
                *last &= 0xff << (8 - bits % 8);
            }
        }
        return Ok(secret);
    }
    let Material::Secret(secret) = &k.material else {
        return Err(failed());
    };
    let len = match bits {
        Some(b) if b % 8 == 0 => b as usize / 8,
        _ => {
            return Err(op_error(
                op,
                "the length must be given, as a multiple of 8 bits.",
            ));
        }
    };
    let hash = a.hash(cx, op)?;
    let salt = a.need_bytes(cx, op, "salt")?;
    let size = digest_alg(hash).output_len();
    if a.name == "HKDF" {
        let info = a.need_bytes(cx, op, "info")?;
        let alg = match hash {
            "SHA-1" => hkdf::HKDF_SHA1_FOR_LEGACY_USE_ONLY,
            "SHA-384" => hkdf::HKDF_SHA384,
            "SHA-512" => hkdf::HKDF_SHA512,
            _ => hkdf::HKDF_SHA256,
        };
        if len > 255 * size {
            return Err(op_error(op, "HKDF gives at most 255 hashes of output."));
        }
        let mut out = vec![0; len];
        hkdf::Salt::new(alg, &salt)
            .extract(secret)
            .expand(&[&info], Length(len))
            .and_then(|okm| okm.fill(&mut out))
            .map_err(|_| failed())?;
        return Ok(out);
    }
    let rounds = std::num::NonZeroU32::new(a.need_number(cx, op, "iterations")?)
        .ok_or_else(|| op_error(op, "PBKDF2 needs at least one iteration."))?;
    if u64::from(rounds.get()) * len.div_ceil(size) as u64 > MAX_ROUNDS || len > 1 << 20 {
        return Err(op_error(
            op,
            &format!("pageon runs at most {MAX_ROUNDS} rounds of PBKDF2 in one call."),
        ));
    }
    let alg = match hash {
        "SHA-1" => pbkdf2::PBKDF2_HMAC_SHA1,
        "SHA-384" => pbkdf2::PBKDF2_HMAC_SHA384,
        "SHA-512" => pbkdf2::PBKDF2_HMAC_SHA512,
        _ => pbkdf2::PBKDF2_HMAC_SHA256,
    };
    let mut out = vec![0; len];
    if len > 0 {
        pbkdf2::derive(alg, rounds, &salt, secret, &mut out);
    }
    Ok(out)
}

/// The length of an HKDF output.
struct Length(usize);

impl hkdf::KeyType for Length {
    fn len(&self) -> usize {
        self.0
    }
}

/// The secret an ECDH or X25519 key shares with `algorithm.public`.
fn agree(cx: &mut Cx<'_, '_, '_>, op: &str, a: &Algorithm, k: &Key) -> R<Vec<u8>> {
    let peer = member(cx, &a.params, "public")?.ok_or_else(|| a.missing(op, "public"))?;
    let l = cx.local(&peer);
    let peer = crate::cv::obj(cx, l, Iface::CryptoKey)?;
    let peer = key_of(cx, peer)?;
    if peer.name() != a.name {
        return Err(access(op, "the public key is for another algorithm."));
    }
    let (alg, private, public) = match (&k.material, &peer.material) {
        (Material::EcPrivate(s, _), Material::EcPublic(p)) => {
            (&agreement::ECDH_P256, &s[..], &p[..])
        }
        (Material::OkpPrivate(s, _), Material::OkpPublic(p)) => {
            (&agreement::X25519, &s[..], &p[..])
        }
        _ => return Err(access(op, "algorithm.public is not a public key.")),
    };
    let failed = || op_error(op, "the keys do not share a secret.");
    let private = agreement::PrivateKey::from_private_key(alg, private).map_err(|_| failed())?;
    agreement::agree(
        &private,
        agreement::UnparsedPublicKey::new(alg, public),
        failed(),
        |s| Ok(s.to_vec()),
    )
}

pub mod subtle_crypto {
    use super::*;

    pub fn digest(cx: &mut Cx<'_, '_, '_>, _this: Obj, algorithm: Value, data: Value) -> R<Value> {
        let r = (|| {
            let a = Algorithm::new(cx, &algorithm, "digest")?;
            if !a.name.starts_with("SHA-") {
                return Err(unsupported("digest", a.name));
            }
            let d = bytes(cx, &data)?;
            Ok(digest::digest(digest_alg(a.name), &d).as_ref().to_vec())
        })();
        settle_bytes(cx, r)
    }

    pub fn generate_key(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        algorithm: Value,
        extractable: bool,
        usages: Vec<String>,
    ) -> R<Value> {
        let r = (|| {
            let a = Algorithm::new(cx, &algorithm, "generateKey")?;
            keys::generate(cx, &a, extractable, &usages)
        })();
        settle(cx, r)
    }

    pub fn import_key(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        format: String,
        data: Value,
        algorithm: Value,
        extractable: bool,
        usages: Vec<String>,
    ) -> R<Value> {
        let r = (|| {
            let a = Algorithm::new(cx, &algorithm, "importKey")?;
            let data = if format == "jwk" {
                let l = cx.local(&data);
                let s = v8::json::stringify(cx.scope, l).ok_or(Error::Terminated)?;
                Data::jwk("importKey", s.to_rust_string_lossy(cx.scope).as_bytes())?
            } else {
                Data::Bytes(bytes(cx, &data)?)
            };
            let k = keys::import(cx, "importKey", &format, &data, &a, extractable, &usages)?;
            Ok(new_key(cx, k))
        })();
        settle(cx, r)
    }

    pub fn export_key(cx: &mut Cx<'_, '_, '_>, _this: Obj, format: String, key: Obj) -> R<Value> {
        let r = (|| {
            let k = key_of(cx, key)?;
            match keys::export("exportKey", &k, &format)? {
                Data::Bytes(b) => Ok(crate::dom::blobs::array_buffer(cx, &b)),
                Data::Jwk(j) => from_json(cx, &j),
            }
        })();
        settle(cx, r)
    }

    pub fn sign(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        algorithm: Value,
        key: Obj,
        data: Value,
    ) -> R<Value> {
        let r = super::sign(cx, &algorithm, key, &data);
        settle_bytes(cx, r)
    }

    pub fn verify(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        algorithm: Value,
        key: Obj,
        sig: Value,
        data: Value,
    ) -> R<Value> {
        let r = super::verify(cx, &algorithm, key, &sig, &data).map(|b| {
            let v: v8::Local<v8::Value> = v8::Boolean::new(cx.scope, b).into();
            cx.keep(v)
        });
        settle(cx, r)
    }

    pub fn encrypt(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        algorithm: Value,
        key: Obj,
        data: Value,
    ) -> R<Value> {
        let r = bytes(cx, &data)
            .and_then(|d| crypt(cx, "encrypt", &algorithm, key, "encrypt", true, d));
        settle_bytes(cx, r)
    }

    pub fn decrypt(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        algorithm: Value,
        key: Obj,
        data: Value,
    ) -> R<Value> {
        let r = bytes(cx, &data)
            .and_then(|d| crypt(cx, "decrypt", &algorithm, key, "decrypt", false, d));
        settle_bytes(cx, r)
    }

    pub fn derive_bits(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        algorithm: Value,
        key: Obj,
        length: Option<u32>,
    ) -> R<Value> {
        const OP: &str = "deriveBits";
        let r = (|| {
            let a = Algorithm::new(cx, &algorithm, OP)?;
            let k = key_of(cx, key)?;
            k.check(&a, OP, OP)?;
            derive(cx, OP, &a, &k, length)
        })();
        settle_bytes(cx, r)
    }

    pub fn derive_key(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        algorithm: Value,
        key: Obj,
        derived: Value,
        extractable: bool,
        usages: Vec<String>,
    ) -> R<Value> {
        const OP: &str = "deriveKey";
        let r = (|| {
            let a = Algorithm::new(cx, &algorithm, OP)?;
            let derived = Algorithm::new(cx, &derived, OP)?;
            let k = key_of(cx, key)?;
            k.check(&a, OP, OP)?;
            let bits = keys::length(cx, OP, &derived)?;
            let data = Data::Bytes(derive(cx, OP, &a, &k, bits)?);
            let k = keys::import(cx, OP, "raw", &data, &derived, extractable, &usages)?;
            Ok(new_key(cx, k))
        })();
        settle(cx, r)
    }

    pub fn wrap_key(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        format: String,
        key: Obj,
        wrapping: Obj,
        algorithm: Value,
    ) -> R<Value> {
        const OP: &str = "wrapKey";
        let r = (|| {
            let k = key_of(cx, key)?;
            let data = match keys::export(OP, &k, &format)? {
                Data::Bytes(b) => b,
                Data::Jwk(j) => j.to_string().into_bytes(),
            };
            crypt(cx, OP, &algorithm, wrapping, OP, true, data)
        })();
        settle_bytes(cx, r)
    }

    #[allow(clippy::too_many_arguments, reason = "Web Crypto's signature")]
    pub fn unwrap_key(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        format: String,
        wrapped: Value,
        unwrapping: Obj,
        algorithm: Value,
        unwrapped: Value,
        extractable: bool,
        usages: Vec<String>,
    ) -> R<Value> {
        const OP: &str = "unwrapKey";
        let r = (|| {
            let a = Algorithm::new(cx, &unwrapped, OP)?;
            let data = bytes(cx, &wrapped)?;
            let data = crypt(cx, OP, &algorithm, unwrapping, OP, false, data)?;
            let data = if format == "jwk" {
                Data::jwk(OP, &data)?
            } else {
                Data::Bytes(data)
            };
            let k = keys::import(cx, OP, &format, &data, &a, extractable, &usages)?;
            Ok(new_key(cx, k))
        })();
        settle(cx, r)
    }
}

pub mod crypto_key {
    use super::*;

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(key_of(cx, this)?.kind.to_string())
    }

    pub fn get_extractable(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(key_of(cx, this)?.extractable)
    }

    pub fn get_algorithm(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let a = key_of(cx, this)?.algorithm;
        let v = from_json(cx, &a)?;
        if let Some(e) = a["publicExponent"].as_array() {
            // `Uint8Array`, which JSON does not know.
            let e: Vec<u8> = e
                .iter()
                .filter_map(|b| b.as_u64())
                .map(|b| b as u8)
                .collect();
            let store = v8::ArrayBuffer::new_backing_store_from_vec(e).make_shared();
            let ab = v8::ArrayBuffer::with_backing_store(cx.scope, &store);
            let l = cx.local(&v);
            if let (Some(a), Ok(o)) = (
                v8::Uint8Array::new(cx.scope, ab, 0, ab.byte_length()),
                v8::Local::<v8::Object>::try_from(l),
            ) {
                let name = cx.str("publicExponent");
                o.set(cx.scope, name.into(), a.into());
            }
        }
        Ok(v)
    }

    pub fn get_usages(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let u = json!(key_of(cx, this)?.usages);
        from_json(cx, &u)
    }
}
