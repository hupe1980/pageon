//! Generating, importing and exporting keys.

use std::rc::Rc;

use aws_lc_rs::{agreement, signature};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use p256::elliptic_curve::sec1::ToSec1Point as _;
use p256::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use serde_json::{Value as Json, json};

use super::{
    Algorithm, Key, Material, access, digest_alg, dom, new_key, op_error, random, rsa, unsupported,
};
use crate::cv::{Cx, Error, R, Value};

/// A key outside of a `CryptoKey`.
pub(super) enum Data {
    Bytes(Vec<u8>),
    Jwk(Json),
}

impl Data {
    pub(super) fn jwk(op: &str, text: &[u8]) -> R<Self> {
        match serde_json::from_slice(text) {
            Ok(j @ Json::Object(_)) => Ok(Self::Jwk(j)),
            _ => Err(dom("DataError", op, "the key is not a JSON Web Key.")),
        }
    }
}

/// All usages, in the order `CryptoKey.usages` has them.
const USAGES: [&str; 8] = [
    "encrypt",
    "decrypt",
    "sign",
    "verify",
    "deriveKey",
    "deriveBits",
    "wrapKey",
    "unwrapKey",
];

/// What a key of `kind` may be used for.
fn allowed(name: &str, kind: &str) -> &'static [&'static str] {
    match (name, kind) {
        ("HMAC", _) => &["sign", "verify"],
        ("AES-CBC" | "AES-CTR" | "AES-GCM", _) => &["encrypt", "decrypt", "wrapKey", "unwrapKey"],
        ("HKDF" | "PBKDF2", _) | ("ECDH" | "X25519", "private") => &["deriveKey", "deriveBits"],
        ("ECDH" | "X25519", _) => &[],
        ("RSA-OAEP", "public") => &["encrypt", "wrapKey"],
        ("RSA-OAEP", _) => &["decrypt", "unwrapKey"],
        (_, "public") => &["verify"],
        _ => &["sign"],
    }
}

impl Material {
    fn kind(&self) -> &'static str {
        match self {
            Self::Secret(_) => "secret",
            Self::EcPrivate(..) | Self::OkpPrivate(..) | Self::RsaPrivate(_) => "private",
            Self::EcPublic(_) | Self::OkpPublic(_) | Self::RsaPublic(_) => "public",
        }
    }

    /// The algorithm of a `CryptoKey` with this material.
    fn algorithm(&self, name: &str, hash: Option<&str>) -> Json {
        let mut a = json!({ "name": name });
        match self {
            Self::Secret(_) if matches!(name, "HKDF" | "PBKDF2") => {}
            Self::Secret(b) => a["length"] = json!(b.len() * 8),
            Self::EcPrivate(..) | Self::EcPublic(_) => a["namedCurve"] = json!("P-256"),
            Self::OkpPrivate(..) | Self::OkpPublic(_) => {}
            Self::RsaPrivate(_) | Self::RsaPublic(_) => {
                let (bits, exponent) = match self {
                    Self::RsaPrivate(k) => rsa::size(k.as_public_key()),
                    Self::RsaPublic(k) => rsa::size(k),
                    _ => return a,
                };
                a["modulusLength"] = json!(bits);
                a["publicExponent"] = json!(exponent.to_vec());
            }
        }
        if let Some(h) = hash {
            a["hash"] = json!({ "name": h });
        }
        a
    }
}

/// The hash that belongs to a key of `a`.
fn key_hash(cx: &mut Cx<'_, '_, '_>, a: &Algorithm, op: &str) -> R<Option<&'static str>> {
    if a.name == "HMAC" || a.name.starts_with("RSA") {
        a.hash(cx, op).map(Some)
    } else {
        Ok(None)
    }
}

/// `usages` as `CryptoKey.usages` has them; a usage that `allowed` lacks fails.
fn usages_in(usages: &[String], allowed: &[&str], op: &str) -> R<Vec<&'static str>> {
    for u in usages {
        if !USAGES.contains(&u.as_str()) {
            return Err(Error::Type(format!(
                "Failed to execute '{op}' on 'SubtleCrypto': '{u}' is not a valid KeyUsage."
            )));
        }
        if !allowed.contains(&u.as_str()) {
            return Err(dom(
                "SyntaxError",
                op,
                &format!("Cannot create a key with usage '{u}'."),
            ));
        }
    }
    Ok(USAGES
        .into_iter()
        .filter(|u| usages.iter().any(|x| x == u))
        .collect())
}

fn no_usages(op: &str) -> Error {
    dom(
        "SyntaxError",
        op,
        "Usages cannot be empty when creating a key.",
    )
}

/// The length in bits of a secret key of `a`; `None` when any will do.
pub(super) fn length(cx: &mut Cx<'_, '_, '_>, op: &str, a: &Algorithm) -> R<Option<u32>> {
    match a.name {
        "AES-CBC" | "AES-CTR" | "AES-GCM" => match a.need_number(cx, op, "length")? {
            n @ (128 | 192 | 256) => Ok(Some(n)),
            _ => Err(op_error(op, "AES key length must be 128, 192 or 256 bits.")),
        },
        "HMAC" => {
            let block = digest_alg(a.hash(cx, op)?).block_len() as u32 * 8;
            match a.number(cx, "length")?.unwrap_or(block) {
                // Far more than a hash uses.
                n @ 8..=0x10_0000 if n % 8 == 0 => Ok(Some(n)),
                _ => Err(op_error(
                    op,
                    "HMAC key length must be a positive multiple of 8, up to 1048576.",
                )),
            }
        }
        "HKDF" | "PBKDF2" => Ok(None),
        n => Err(unsupported(op, n)),
    }
}

/// `generateKey`: a `CryptoKey`, or an object with a `publicKey` and a `privateKey`.
pub(super) fn generate(
    cx: &mut Cx<'_, '_, '_>,
    a: &Algorithm,
    extractable: bool,
    usages: &[String],
) -> R<Value> {
    const OP: &str = "generateKey";
    let union = [allowed(a.name, "public"), allowed(a.name, "private")].concat();
    let usages = usages_in(usages, &union, OP)?;
    let hash = key_hash(cx, a, OP)?;
    let failed = || op_error(OP, "the key could not be generated.");
    let (private, public) = match a.name {
        "HMAC" | "AES-CBC" | "AES-CTR" | "AES-GCM" => {
            let bits = length(cx, OP, a)?.unwrap_or(256);
            if usages.is_empty() {
                return Err(no_usages(OP));
            }
            let material = Material::Secret(random(cx, bits as usize / 8));
            let k = Key {
                kind: "secret",
                algorithm: material.algorithm(a.name, hash),
                usages,
                extractable,
                material,
            };
            return Ok(new_key(cx, k));
        }
        "ECDSA" | "ECDH" => {
            a.curve(cx, OP)?;
            // Almost every 32 bytes are a scalar.
            loop {
                let scalar = random(cx, 32);
                if let Some(public) = ec_public(&scalar) {
                    break (
                        Material::EcPrivate(scalar, public.clone()),
                        Material::EcPublic(public),
                    );
                }
            }
        }
        "Ed25519" | "X25519" => {
            let mut seed = [0u8; 32];
            seed.copy_from_slice(&random(cx, 32));
            let public = okp_public(a.name, &seed).ok_or_else(failed)?;
            (
                Material::OkpPrivate(seed, public),
                Material::OkpPublic(public),
            )
        }
        "RSASSA-PKCS1-v1_5" | "RSA-PSS" | "RSA-OAEP" => {
            let bits = a.need_number(cx, OP, "modulusLength")?;
            let exponent = a.need_bytes(cx, OP, "publicExponent")?;
            let exponent = exponent
                .iter()
                .fold(0u64, |n, b| (n << 8 | u64::from(*b)).min(1 << 32));
            if !(2048..=rsa::MAX_GENERATED).contains(&bits)
                || bits % 8 != 0
                || !matches!(exponent, 3 | 65537)
            {
                return Err(op_error(
                    OP,
                    "pageon generates RSA keys of 2048 to 4096 bits, with the exponent 3 or 65537.",
                ));
            }
            // Before the work.
            if !usages
                .iter()
                .any(|u| allowed(a.name, "private").contains(u))
            {
                return Err(no_usages(OP));
            }
            let k = rsa::generate(cx.st().crypto.rng(), bits, exponent).ok_or_else(failed)?;
            let public = Rc::new(k.to_public_key());
            (
                Material::RsaPrivate(Rc::new(k)),
                Material::RsaPublic(public),
            )
        }
        n => return Err(unsupported(OP, n)),
    };
    let mut key = |material: Material| {
        let kind = material.kind();
        let usages: Vec<_> = usages
            .iter()
            .copied()
            .filter(|u| allowed(a.name, kind).contains(u))
            .collect();
        if kind == "private" && usages.is_empty() {
            return Err(no_usages(OP));
        }
        let k = Key {
            kind,
            algorithm: material.algorithm(a.name, hash),
            usages,
            extractable: extractable || kind == "public",
            material,
        };
        Ok(new_key(cx, k))
    };
    let (private, public) = (key(private)?, key(public)?);
    let o = v8::Object::new(cx.scope);
    for (name, k) in [("publicKey", public), ("privateKey", private)] {
        let (name, k) = (cx.str(name), cx.local(&k));
        o.set(cx.scope, name.into(), k);
    }
    Ok(cx.keep(o.into()))
}

/// The key that `data` holds in `format`.
pub(super) fn import(
    cx: &mut Cx<'_, '_, '_>,
    op: &str,
    format: &str,
    data: &Data,
    a: &Algorithm,
    extractable: bool,
    usages: &[String],
) -> R<Key> {
    if matches!(a.name, "ECDSA" | "ECDH") {
        a.curve(cx, op)?;
    }
    let hash = key_hash(cx, a, op)?;
    let bad = || {
        dom(
            "DataError",
            op,
            &format!("this is not a {} key in the format {format}.", a.name),
        )
    };
    let material = match (a.name, format, data) {
        (n, _, _) if n.starts_with("SHA-") => return Err(unsupported(op, n)),
        ("HKDF" | "PBKDF2", "raw", Data::Bytes(b)) => {
            if extractable {
                return Err(dom(
                    "SyntaxError",
                    op,
                    &format!("a {} key cannot be extractable.", a.name),
                ));
            }
            Material::Secret(b.clone())
        }
        ("HKDF" | "PBKDF2", _, _) => {
            return Err(unsupported(op, &format!("{} {format}", a.name)));
        }
        (_, "raw" | "spki" | "pkcs8", Data::Bytes(b)) => {
            encoded(a.name, format, b).ok_or_else(bad)?
        }
        (_, "jwk", Data::Jwk(j)) => jwk(a.name, j).ok_or_else(bad)?,
        _ => return Err(unsupported(op, &format!("{} {format}", a.name))),
    };
    if a.name == "HMAC"
        && let Some(bits) = a.number(cx, "length")?
        && let Material::Secret(b) = &material
        && bits as usize != b.len() * 8
    {
        return Err(bad());
    }
    let algorithm = material.algorithm(a.name, hash);
    let kind = material.kind();
    let usages = usages_in(usages, allowed(a.name, kind), op)?;
    if usages.is_empty() && kind != "public" {
        return Err(no_usages(op));
    }
    if let Data::Jwk(j) = data {
        // What the key says about itself must fit what the page wants of it.
        let fits = |u: &&str| {
            j["key_ops"]
                .as_array()
                .is_none_or(|ops| ops.iter().any(|o| o == *u))
        };
        let alg = jwk_alg(&algorithm);
        if (extractable && j["ext"] == false)
            || !usages.iter().all(fits)
            || (alg.is_some() && j["alg"].is_string() && j["alg"].as_str() != alg.as_deref())
        {
            return Err(dom(
                "DataError",
                op,
                "the JSON Web Key is for another algorithm or use.",
            ));
        }
    }
    Ok(Key {
        kind,
        algorithm,
        usages,
        extractable: extractable || kind == "public",
        material,
    })
}

/// A key in `raw`, `spki` or `pkcs8`.
fn encoded(name: &str, format: &str, b: &[u8]) -> Option<Material> {
    Some(match (name, format) {
        ("ECDSA" | "ECDH", "raw") => ec_material(p256::PublicKey::from_sec1_bytes(b).ok()?),
        ("ECDSA" | "ECDH", "spki") => ec_material(p256::PublicKey::from_public_key_der(b).ok()?),
        ("ECDSA" | "ECDH", _) => {
            let scalar = p256::SecretKey::from_pkcs8_der(b).ok()?.to_bytes().to_vec();
            let public = ec_public(&scalar)?;
            Material::EcPrivate(scalar, public)
        }
        ("Ed25519" | "X25519", "raw") => Material::OkpPublic(b.try_into().ok()?),
        ("Ed25519" | "X25519", "spki") => {
            Material::OkpPublic(b.strip_prefix(&okp_spki(name))?.try_into().ok()?)
        }
        ("Ed25519" | "X25519", _) => {
            let seed: [u8; 32] = b.strip_prefix(&okp_pkcs8(name))?.try_into().ok()?;
            Material::OkpPrivate(seed, okp_public(name, &seed)?)
        }
        ("RSASSA-PKCS1-v1_5" | "RSA-PSS" | "RSA-OAEP", "spki") => {
            Material::RsaPublic(Rc::new(::rsa::PublicKey::from_public_key_der(b).ok()?))
        }
        ("RSASSA-PKCS1-v1_5" | "RSA-PSS" | "RSA-OAEP", "pkcs8") => {
            Material::RsaPrivate(Rc::new(::rsa::PrivateKey::from_pkcs8_der(b).ok()?))
        }
        (_, "raw") => secret(name, b.to_vec())?,
        _ => return None,
    })
}

/// A key for a structured clone: what it is, and its material. It stays inside the engine: a
/// page gets a `CryptoKey` back, with its `extractable`.
pub(crate) fn to_clone(k: &Key) -> Option<(String, Vec<u8>)> {
    let about = json!([k.kind, k.algorithm, k.usages, k.extractable]).to_string();
    if let Material::Secret(b) = &k.material {
        return Some((about, b.clone()));
    }
    let format = if k.kind == "public" { "spki" } else { "pkcs8" };
    let open = Key {
        extractable: true,
        ..k.clone()
    };
    match export("clone", &open, format).ok()? {
        Data::Bytes(b) => Some((about, b)),
        Data::Jwk(_) => None,
    }
}

/// The key that [`to_clone`] gave.
pub(crate) fn from_clone(about: &str, b: &[u8]) -> Option<Key> {
    let (kind, algorithm, usages, extractable): (String, Json, Vec<String>, bool) =
        serde_json::from_str(about).ok()?;
    let name = algorithm["name"].as_str()?;
    let material = match &*kind {
        "secret" => Material::Secret(b.to_vec()),
        "public" => encoded(name, "spki", b)?,
        _ => encoded(name, "pkcs8", b)?,
    };
    Some(Key {
        kind: material.kind(),
        usages: USAGES
            .into_iter()
            .filter(|u| usages.iter().any(|x| x == u))
            .collect(),
        algorithm,
        extractable,
        material,
    })
}

/// A key from the members of its JWK.
fn jwk(name: &str, j: &Json) -> Option<Material> {
    let number = |f: &str| B64.decode(j[f].as_str()?).ok();
    let is = |f: &str, v: &str| (j[f].as_str() == Some(v)).then_some(());
    let private = !j["d"].is_null();
    match name {
        "ECDSA" | "ECDH" => {
            is("kty", "EC")?;
            is("crv", "P-256")?;
            let sec1 = [vec![4], number("x")?, number("y")?].concat();
            if !private {
                return encoded(name, "raw", &sec1);
            }
            let scalar = number("d")?;
            let public = ec_public(&scalar)?;
            (public == sec1).then_some(Material::EcPrivate(scalar, public))
        }
        "Ed25519" | "X25519" => {
            is("kty", "OKP")?;
            is("crv", name)?;
            let x: [u8; 32] = number("x")?.try_into().ok()?;
            if !private {
                return Some(Material::OkpPublic(x));
            }
            let seed: [u8; 32] = number("d")?.try_into().ok()?;
            (okp_public(name, &seed)? == x).then_some(Material::OkpPrivate(seed, x))
        }
        "RSASSA-PKCS1-v1_5" | "RSA-PSS" | "RSA-OAEP" => {
            is("kty", "RSA")?;
            let (n, e) = (number("n")?, number("e")?);
            if !private {
                return Some(Material::RsaPublic(Rc::new(rsa::public(&n, &e)?)));
            }
            let k = rsa::private(&n, &e, &number("d")?, &number("p")?, &number("q")?)?;
            Some(Material::RsaPrivate(Rc::new(k)))
        }
        _ => {
            is("kty", "oct")?;
            secret(name, number("k")?)
        }
    }
}

fn secret(name: &str, b: Vec<u8>) -> Option<Material> {
    let fits = if name == "HMAC" {
        !b.is_empty()
    } else {
        matches!(b.len(), 16 | 24 | 32)
    };
    fits.then_some(Material::Secret(b))
}

/// `k` in `format`; only extractable keys leave.
pub(super) fn export(op: &str, k: &Key, format: &str) -> R<Data> {
    if !k.extractable {
        return Err(access(op, "key is not extractable."));
    }
    let failed = || op_error(op, "invalid key.");
    let mut j = match (&k.material, format) {
        (Material::Secret(b), "raw") => return Ok(Data::Bytes(b.clone())),
        (Material::Secret(b), "jwk") => json!({"kty": "oct", "k": B64.encode(b)}),
        (Material::EcPublic(p), "raw") => return Ok(Data::Bytes(p.clone())),
        (Material::EcPublic(p), "spki") => {
            let k = p256::PublicKey::from_sec1_bytes(p).map_err(|_| failed())?;
            return spki(&k).ok_or_else(failed);
        }
        (Material::EcPrivate(s, _), "pkcs8") => {
            let k = p256::SecretKey::from_slice(s).map_err(|_| failed())?;
            return pkcs8(&k).ok_or_else(failed);
        }
        (Material::EcPublic(p) | Material::EcPrivate(_, p), "jwk") => {
            json!({"kty": "EC", "crv": "P-256", "x": B64.encode(&p[1..33]), "y": B64.encode(&p[33..])})
        }
        (Material::OkpPublic(p), "raw") => return Ok(Data::Bytes(p.to_vec())),
        (Material::OkpPublic(p), "spki") => {
            return Ok(Data::Bytes([&okp_spki(k.name())[..], p].concat()));
        }
        (Material::OkpPrivate(s, _), "pkcs8") => {
            return Ok(Data::Bytes([&okp_pkcs8(k.name())[..], s].concat()));
        }
        (Material::OkpPublic(p) | Material::OkpPrivate(_, p), "jwk") => {
            json!({"kty": "OKP", "crv": k.name(), "x": B64.encode(p)})
        }
        (Material::RsaPublic(k), "spki") => return spki(&**k).ok_or_else(failed),
        (Material::RsaPrivate(k), "pkcs8") => return pkcs8(&**k).ok_or_else(failed),
        (Material::RsaPublic(k), "jwk") => rsa_jwk(k),
        (Material::RsaPrivate(k), "jwk") => {
            let mut j = rsa_jwk(k.as_public_key());
            for (name, n) in rsa::parts(k).ok_or_else(failed)? {
                j[name] = json!(B64.encode(n));
            }
            j
        }
        (_, "raw" | "spki" | "pkcs8") => {
            return Err(access(
                op,
                &format!(
                    "a {} {} key cannot be exported as {format}.",
                    k.kind,
                    k.name()
                ),
            ));
        }
        _ => return Err(unsupported(op, &format!("{} {format}", k.name()))),
    };
    if let Material::EcPrivate(s, _) = &k.material {
        j["d"] = json!(B64.encode(s));
    }
    if let Material::OkpPrivate(s, _) = &k.material {
        j["d"] = json!(B64.encode(s));
    }
    if let Some(alg) = jwk_alg(&k.algorithm) {
        j["alg"] = json!(alg);
    }
    j["key_ops"] = json!(k.usages);
    j["ext"] = json!(true);
    Ok(Data::Jwk(j))
}

fn rsa_jwk(k: &::rsa::PublicKey) -> Json {
    use ::rsa::traits::PublicKeyParts as _;
    json!({"kty": "RSA", "n": B64.encode(k.n_bytes()), "e": B64.encode(k.e_bytes())})
}

fn spki(k: &impl EncodePublicKey) -> Option<Data> {
    let der = k.to_public_key_der().ok()?;
    Some(Data::Bytes(der.as_bytes().to_vec()))
}

fn pkcs8(k: &impl EncodePrivateKey) -> Option<Data> {
    let der = k.to_pkcs8_der().ok()?;
    Some(Data::Bytes(der.as_bytes().to_vec()))
}

/// `alg` of a key's JWK, for the algorithms that have one.
fn jwk_alg(algorithm: &Json) -> Option<String> {
    let hash = algorithm["hash"]["name"].as_str().unwrap_or_default();
    let hash = hash.trim_start_matches("SHA-");
    let length = &algorithm["length"];
    Some(match algorithm["name"].as_str()? {
        "HMAC" => format!("HS{hash}"),
        "AES-CBC" => format!("A{length}CBC"),
        "AES-CTR" => format!("A{length}CTR"),
        "AES-GCM" => format!("A{length}GCM"),
        "RSASSA-PKCS1-v1_5" => format!("RS{hash}"),
        "RSA-PSS" => format!("PS{hash}"),
        "RSA-OAEP" if hash == "1" => "RSA-OAEP".into(),
        "RSA-OAEP" => format!("RSA-OAEP-{hash}"),
        _ => return None,
    })
}

// ----- elliptic curves -----

fn ec_public(scalar: &[u8]) -> Option<Vec<u8>> {
    let sk = p256::SecretKey::from_slice(scalar).ok()?;
    Some(sk.public_key().to_sec1_point(false).as_bytes().to_vec())
}

fn ec_material(k: p256::PublicKey) -> Material {
    Material::EcPublic(k.to_sec1_point(false).as_bytes().to_vec())
}

fn okp_public(name: &str, seed: &[u8; 32]) -> Option<[u8; 32]> {
    if name == "X25519" {
        let sk = agreement::PrivateKey::from_private_key(&agreement::X25519, seed).ok()?;
        return sk.compute_public_key().ok()?.as_ref().try_into().ok();
    }
    let kp = signature::Ed25519KeyPair::from_seed_unchecked(seed).ok()?;
    signature::KeyPair::public_key(&kp).as_ref().try_into().ok()
}

/// The last byte of the curve's object identifier (RFC 8410).
fn okp_oid(name: &str) -> u8 {
    if name == "X25519" { 0x6e } else { 0x70 }
}

/// What precedes the seed in PKCS#8 (RFC 8410).
fn okp_pkcs8(name: &str) -> [u8; 16] {
    let oid = okp_oid(name);
    [
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, oid, 0x04, 0x22, 0x04,
        0x20,
    ]
}

/// What precedes the key in a SubjectPublicKeyInfo (RFC 8410).
fn okp_spki(name: &str) -> [u8; 12] {
    let oid = okp_oid(name);
    [
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, oid, 0x03, 0x21, 0x00,
    ]
}
