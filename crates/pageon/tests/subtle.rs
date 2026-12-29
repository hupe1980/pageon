//! Web Crypto's `crypto.subtle` against published vectors (NIST SP 800-38A, the GCM
//! specification, RFC 5869, 6070, 7748, 7914) and keys, signatures and messages made by OpenSSL.
//! The checks are a script that also passes in Node.

mod common;

use common::*;
use pageon::{LoadOptions, Replay};

const CHECKS: &str = include_str!("fixtures/platform2/subtle.js");

fn load(script: &str) -> pageon::Document {
    let body = format!("<p id=out></p><script>{script}</script>");
    let env = Replay::new(site(vec![html("https://keys.test/", &body)]));
    pageon::load("https://keys.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_vectors_pass() {
    let doc = load(CHECKS);
    let out = text_of(&doc, "out");
    let results: Vec<(String, bool)> = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("{e}: {out:?}\nerrors: {:#?}", doc.errors()));
    let failed: Vec<&String> = results
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| n)
        .collect();
    assert!(failed.is_empty(), "failed: {failed:#?}");
    assert!(results.len() >= 130, "{} checks", results.len());
}

/// Padding, salts and generated keys come from the session, so a recorded sign-in replays.
#[test]
fn a_replay_sends_the_same_bytes() {
    let script = "(async () => {
        const s = crypto.subtle, hex = (b) => new Uint8Array(b).toHex?.() ?? [...new Uint8Array(b)].join();
        const algorithm = (name) => ({ name, hash: 'SHA-256', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]) });
        const oaep = await s.generateKey(algorithm('RSA-OAEP'), false, ['encrypt', 'decrypt']);
        const pss = await s.generateKey(algorithm('RSA-PSS'), false, ['sign', 'verify']);
        const data = new Uint8Array(8);
        const encrypt = () => s.encrypt('RSA-OAEP', oaep.publicKey, data).then(hex);
        const one = await encrypt();
        out.textContent = JSON.stringify([one, await encrypt(),
            hex(await s.sign({ name: 'RSA-PSS', saltLength: 32 }, pss.privateKey, data))]);
    })()";
    let run = || -> Vec<String> {
        let doc = load(script);
        let out = text_of(&doc, "out");
        serde_json::from_str(&out)
            .unwrap_or_else(|e| panic!("{e}: {out:?}\nerrors: {:#?}", doc.errors()))
    };
    let (a, b) = (run(), run());
    assert_eq!(a, b);
    assert_ne!(a[0], a[1], "the padding is random");
}

/// One call must stay short: no script limit can interrupt it.
#[test]
fn work_is_bounded() {
    let doc = load(
        "(async () => {
        const s = crypto.subtle, names = [];
        const fails = (p) => p.then(() => names.push('none'), (e) => names.push(e.name));
        const k = await s.importKey('raw', new Uint8Array(8), 'PBKDF2', false, ['deriveBits']);
        const bits = (iterations, length) => s.deriveBits({ name: 'PBKDF2', hash: 'SHA-256', salt: new Uint8Array(8), iterations }, k, length);
        await fails(bits(10000001, 256));
        await fails(bits(5000001, 512));
        await fails(bits(1, 2 ** 31));
        const rsa = (modulusLength, e) => s.generateKey({ name: 'RSA-PSS', hash: 'SHA-256', modulusLength, publicExponent: new Uint8Array(e) }, false, ['sign']);
        await fails(rsa(8192, [1, 0, 1]));
        await fails(rsa(2048, [1, 0, 0, 0, 0, 1, 1]));
        await fails(s.generateKey({ name: 'HMAC', hash: 'SHA-256', length: 2 ** 31 }, false, ['sign']));
        out.textContent = names.join();
    })()",
    );
    assert_eq!(
        text_of(&doc, "out"),
        ["OperationError"; 6].join(","),
        "{:#?}",
        doc.errors()
    );
}
