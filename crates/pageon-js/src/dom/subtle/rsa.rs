//! RSA with the randomness of the session, so that a replay sends the same bytes.

use rsa::rand_core::CryptoRng;
use rsa::traits::{PrivateKeyParts as _, PublicKeyParts as _};
use rsa::{BoxedUint, Oaep, Pkcs1v15Sign, PrivateKey, Pss, PublicKey};
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};

use super::{Algorithm, op_error};
use crate::cv::{Cx, R};

/// The largest modulus a page may have generated, in bits: the time to find its primes grows steeply.
pub(super) const MAX_GENERATED: u32 = 4096;

/// Runs `$e` with `$d` as the hash that `$hash` names.
macro_rules! with_hash {
    ($hash:expr, $d:ident => $e:expr) => {
        match $hash {
            "SHA-1" => {
                type $d = Sha1;
                $e
            }
            "SHA-384" => {
                type $d = Sha384;
                $e
            }
            "SHA-512" => {
                type $d = Sha512;
                $e
            }
            _ => {
                type $d = Sha256;
                $e
            }
        }
    };
}

/// The salt's length for RSA-PSS; `None` for PKCS#1 v1.5.
pub(super) fn salt(cx: &mut Cx<'_, '_, '_>, a: &Algorithm, op: &str) -> R<Option<usize>> {
    if a.name != "RSA-PSS" {
        return Ok(None);
    }
    match a.need_number(cx, op, "saltLength")? as usize {
        // No key is long enough for more.
        n @ ..=1024 => Ok(Some(n)),
        _ => Err(op_error(op, "saltLength is too long for the key.")),
    }
}

pub(super) fn sign(
    key: &PrivateKey,
    hash: &str,
    salt: Option<usize>,
    prehash: &[u8],
    rng: &mut impl CryptoRng,
) -> Option<Vec<u8>> {
    with_hash!(hash, D => match salt {
        Some(n) => key.sign_with_rng(rng, Pss::<D>::new_with_salt(n), prehash),
        None => key.sign_with_rng(rng, Pkcs1v15Sign::new::<D>(), prehash),
    })
    .ok()
}

pub(super) fn verify(
    key: &PublicKey,
    hash: &str,
    salt: Option<usize>,
    prehash: &[u8],
    sig: &[u8],
) -> bool {
    with_hash!(hash, D => match salt {
        Some(n) => key.verify(Pss::<D>::new_with_salt(n), prehash, sig),
        None => key.verify(Pkcs1v15Sign::new::<D>(), prehash, sig),
    })
    .is_ok()
}

pub(super) fn encrypt(
    key: &PublicKey,
    hash: &str,
    label: Vec<u8>,
    data: &[u8],
    rng: &mut impl CryptoRng,
) -> Option<Vec<u8>> {
    with_hash!(hash, D => key.encrypt(rng, Oaep::<D>::new_with_label(label), data)).ok()
}

pub(super) fn decrypt(
    key: &PrivateKey,
    hash: &str,
    label: Vec<u8>,
    data: &[u8],
    rng: &mut impl CryptoRng,
) -> Option<Vec<u8>> {
    with_hash!(hash, D => key.decrypt_blinded(rng, Oaep::<D>::new_with_label(label), data)).ok()
}

pub(super) fn generate(rng: &mut impl CryptoRng, bits: u32, exponent: u64) -> Option<PrivateKey> {
    PrivateKey::new_with_exp(rng, bits as usize, BoxedUint::from(exponent)).ok()
}

/// A public key from the numbers of its JWK.
pub(super) fn public(n: &[u8], e: &[u8]) -> Option<PublicKey> {
    PublicKey::new(number(n)?, number(e)?).ok()
}

/// A private key from the numbers of its JWK.
pub(super) fn private(n: &[u8], e: &[u8], d: &[u8], p: &[u8], q: &[u8]) -> Option<PrivateKey> {
    // The size is checked before the arithmetic.
    public(n, e)?;
    let primes = vec![number(p)?, number(q)?];
    PrivateKey::from_components(number(n)?, number(e)?, number(d)?, primes).ok()
}

/// `d`, `p`, `q`, `dp`, `dq` and `qi`, as a JWK has them.
pub(super) fn parts(key: &PrivateKey) -> Option<Vec<(&'static str, Vec<u8>)>> {
    let bytes = |n: &BoxedUint| n.to_be_bytes_trimmed_vartime().into_vec();
    let [p, q] = key.primes() else {
        return None;
    };
    Some(vec![
        ("d", bytes(key.d())),
        ("p", bytes(p)),
        ("q", bytes(q)),
        ("dp", bytes(key.dp()?)),
        ("dq", bytes(key.dq()?)),
        ("qi", bytes(&key.crt_coefficient()?)),
    ])
}

/// The modulus' length in bits, and the exponent.
pub(super) fn size(key: &PublicKey) -> (u32, Box<[u8]>) {
    (key.n().bit_width(), key.e_bytes())
}

fn number(b: &[u8]) -> Option<BoxedUint> {
    (!b.is_empty() && b.len() <= PublicKey::MAX_SIZE / 8 + 1)
        .then(|| BoxedUint::from_be_slice_vartime(b))
}
