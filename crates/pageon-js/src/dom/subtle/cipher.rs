//! AES in the modes Web Crypto has.

use aws_lc_rs::cipher::{self, DecryptionContext, EncryptionContext, UnboundCipherKey};
use aws_lc_rs::{aead, constant_time, iv::FixedLength};
use ghash::universal_hash::UniversalHash as _;

use super::{Algorithm, op_error};
use crate::cv::{Cx, R};

/// What a mode needs besides the key.
pub(super) enum Params {
    Cbc([u8; 16]),
    /// The first counter block, and how many of its last bits count.
    Ctr([u8; 16], u32),
    /// The nonce, the additional data, and the tag's length in bytes.
    Gcm(Vec<u8>, Vec<u8>, usize),
}

impl Params {
    pub(super) fn new(cx: &mut Cx<'_, '_, '_>, a: &Algorithm, op: &str) -> R<Self> {
        let block = |b: Vec<u8>, what: &str| -> R<[u8; 16]> {
            b.try_into()
                .map_err(|_| op_error(op, &format!("{what} must have 16 bytes.")))
        };
        match a.name {
            "AES-CBC" => Ok(Self::Cbc(block(a.need_bytes(cx, op, "iv")?, "iv")?)),
            "AES-CTR" => {
                let counter = block(a.need_bytes(cx, op, "counter")?, "counter")?;
                match a.need_number(cx, op, "length")? {
                    n @ 1..=128 => Ok(Self::Ctr(counter, n)),
                    _ => Err(op_error(op, "length must be 1 to 128.")),
                }
            }
            _ => {
                let nonce = a.need_bytes(cx, op, "iv")?;
                let aad = a.bytes(cx, "additionalData")?.unwrap_or_default();
                let tag = a.number(cx, "tagLength")?.unwrap_or(128);
                if nonce.is_empty() || !matches!(tag, 32 | 64 | 96 | 104 | 112 | 120 | 128) {
                    return Err(op_error(
                        op,
                        "AES-GCM needs a nonce, and a tag of 32, 64, 96, 104, 112, 120 or 128 bits.",
                    ));
                }
                Ok(Self::Gcm(nonce, aad, tag as usize / 8))
            }
        }
    }

    /// Encrypts or decrypts `data`; `None` when that fails.
    pub(super) fn run(&self, key: &[u8], encrypt: bool, mut data: Vec<u8>) -> Option<Vec<u8>> {
        match self {
            Self::Cbc(iv) if encrypt => {
                let key = cipher::PaddedBlockEncryptingKey::cbc_pkcs7(unbound(key)?).ok()?;
                let iv = EncryptionContext::Iv128(FixedLength::from(iv));
                key.less_safe_encrypt(&mut data, iv).ok()?;
                Some(data)
            }
            Self::Cbc(iv) => {
                let key = cipher::PaddedBlockDecryptingKey::cbc_pkcs7(unbound(key)?).ok()?;
                let iv = DecryptionContext::Iv128(FixedLength::from(iv));
                let len = key.decrypt(&mut data, iv).ok()?.len();
                data.truncate(len);
                Some(data)
            }
            Self::Ctr(counter, bits) => {
                ctr(key, *counter, *bits, &mut data)?;
                Some(data)
            }
            Self::Gcm(nonce, aad, 16) if nonce.len() == 12 => {
                let alg = match key.len() {
                    16 => &aead::AES_128_GCM,
                    24 => &aead::AES_192_GCM,
                    _ => &aead::AES_256_GCM,
                };
                let key = aead::LessSafeKey::new(aead::UnboundKey::new(alg, key).ok()?);
                let nonce = aead::Nonce::try_assume_unique_for_key(nonce).ok()?;
                let aad = aead::Aad::from(aad);
                if encrypt {
                    key.seal_in_place_append_tag(nonce, aad, &mut data).ok()?;
                } else {
                    let len = key.open_in_place(nonce, aad, &mut data).ok()?.len();
                    data.truncate(len);
                }
                Some(data)
            }
            Self::Gcm(nonce, aad, tag) => gcm(key, nonce, aad, *tag, encrypt, data),
        }
    }
}

fn unbound(key: &[u8]) -> Option<UnboundCipherKey> {
    let alg = match key.len() {
        16 => &cipher::AES_128,
        24 => &cipher::AES_192,
        _ => &cipher::AES_256,
    };
    UnboundCipherKey::new(alg, key).ok()
}

/// AES-CTR where the last `bits` bits of the counter block count and the others stay.
fn ctr(key: &[u8], counter: [u8; 16], bits: u32, data: &mut [u8]) -> Option<()> {
    let start = u128::from_be_bytes(counter);
    let mask = u128::MAX >> (128 - bits);
    let blocks = data.len().div_ceil(16) as u128;
    if blocks > 0 && blocks - 1 > mask {
        return None; // A counter block would come twice.
    }
    let key = cipher::EncryptingKey::ctr(unbound(key)?).ok()?;
    let run = |counter: u128, data: &mut [u8]| {
        let iv = FixedLength::from(counter.to_be_bytes());
        key.less_safe_encrypt(data, EncryptionContext::Iv128(iv))
            .ok()
            .map(|_| ())
    };
    // The blocks until the counter wraps to zero, and those after.
    let first = (mask - (start & mask)).saturating_add(1).min(blocks) as usize * 16;
    let (head, tail) = data.split_at_mut(first.min(data.len()));
    run(start, head)?;
    if !tail.is_empty() {
        run(start & !mask, tail)?;
    }
    Some(())
}

/// AES-GCM (NIST SP 800-38D) for the nonces and tags that `aead` does not have: any nonce but 12
/// bytes, and short tags.
fn gcm(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    tag_len: usize,
    encrypt: bool,
    mut data: Vec<u8>,
) -> Option<Vec<u8>> {
    let given = if encrypt {
        Vec::new()
    } else {
        data.split_off(data.len().checked_sub(tag_len)?)
    };
    let mut h = [0; 16];
    ctr(key, [0; 16], 128, &mut h)?;
    let hash = |a: &[u8], b: &[u8]| -> [u8; 16] {
        let mut g = ghash::GHash::new(&h.into());
        g.update_padded(a);
        g.update_padded(b);
        let bits = |b: &[u8]| (b.len() as u64 * 8).to_be_bytes();
        g.update_padded(&[bits(a), bits(b)].concat());
        g.finalize().into()
    };
    let mut first = [0; 16];
    if nonce.len() == 12 {
        first[..12].copy_from_slice(nonce);
        first[15] = 1;
    } else {
        first = hash(&[], nonce);
    }
    let mut next = first;
    let count = u32::from_be_bytes([first[12], first[13], first[14], first[15]]);
    next[12..].copy_from_slice(&count.wrapping_add(1).to_be_bytes());
    if encrypt {
        ctr(key, next, 32, &mut data)?;
    }
    let mut tag = hash(aad, &data);
    ctr(key, first, 128, &mut tag)?;
    if encrypt {
        data.extend_from_slice(&tag[..tag_len]);
    } else {
        constant_time::verify_slices_are_equal(&tag[..tag_len], &given).ok()?;
        ctr(key, next, 32, &mut data)?;
    }
    Some(data)
}
