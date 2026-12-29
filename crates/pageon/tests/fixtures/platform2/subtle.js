// Web Crypto against published vectors and OpenSSL. Runs in Node too: node -e "$(cat subtle.js)"
const openssl = {
  pkcs8: 'MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDCFt0zKnLYR8IJM9r36UTyZVGNbWZ3aWrmuY/pB9sIrJKewHXT5ogCJQN+ATj3PHrwTdYx4m9cKLXdteA79xe3dwU4c6NrUOrUpOhEG9G2+ZzcdBdN/5yaae3giAMnJHmjIrD1G4U8TWtt+e2hx1IFcdbBBSxETY2mrIkSKNrf3fgvHS9td/2/hf5fudUIpR6ZjWEs+uyDSl6lvrHIV44HqSKQfWu57PYi7LKm8R8sS0ZorfnFLvR8ts7/sFrhMHr1Al+LqOnHgM9+DKvLcdF6uZ2iiDOzKSTlLhiqkKi6KGz0WvedfJPHlA+y83xFVAmreW779Bx41XcuoBpOCor5AgMBAAECggEAAYV47miZoUmFkP4LEMnYdIKH8tWRRTHID5gToUdroK9+L988n35PrzAMOvXEEIwQPzVmIP8d9hAd6owh2dZ7JRxxJ7+OBGDDJC+SKV+nmAlLt8M8oBmbsTfiNORcCxw3zHFHdT/TsK3j0kKU+/zMjzim7t2K8ZKw6Pz7hhPGMSeZWE29U6uh5Z971jKgx3hCqVSyooqGAHBur8Zod69ZfWzq0b+rCYVFMvpfYrDk8nC8JmVivKeVCFno3rmLFBtNAHNoQzdDrXUeh7Q8R6LjtFVQ3jdduGf+vIkXm/Q8ZO6uZCd8X5MamoXi+tYBakyX3XvhlQh9jQ5qsDMkG+5zEQKBgQDnpyylYGWP71/jbQD0RsjqvVwS0ChBQMI2N38YfziZ3WxqPyP57VfvSosfXJhSoPSHeRtscnApkA2L1X8K9D7jeNnRAOcAwV+MHMeud30r6n8nPs1fpbiXGcyR/3A2nSrMcT7FwNe36Ahv+RY6z1XDrm6/mngfzaSM9pwLL8IJDwKBgQDWfQFhxEPECh8c9TIgWkI5VPc7YM1F1RwZhQ2lDo0j50ICKoV5v+ZAhycpHTcXxJeE/i8s6V38ynKMmgpBb1FJ3ntZ+lWu25aXQka0xyDUFPzszGe1slDNmer+UO9LFp3/6vd7g31Up8XSDamWvMCKb1tz+sq3jilaiNSihGBbdwKBgQC3AjRcRmaWKrdnVZM+aLmL8aNO3ZIf0whbisZm1QMjU3G2EkHaze39hreYRC+2f6APctb+ev4vZ7W79iPSxJj2XmA+JOdaimpwp7/9DjseObjQiWX4nVTSUrhx0wqUqt/H+eNsmWgSy0X3KCKuvWP1HtYxmtgxz+Wi06T9lXJGcwKBgQC2D8O1hg/zfpfsT6Dt309pNNrq1v9G8F76tnrfiRt6x1i7V/aWYrKCQXaXKopSLXhj1hKbL7es1Pcoq7Ra2K+KYUQZGynR0+jemc5EsuYFv471PYgmraZy7tyOZIrKFPemfH73o6Ql0IdVBm3WWn+gwmdBajbaWdx2UcET9gOIfwKBgHScBP9FAyvH/3xifYdOTkPCEsIV0QjafoTGAZIUiK/IEQBkcRHJNikRTNUe9/o5RA+9OWZrQAhY1ZerQEKa45pGjZUH3Rl/I+JThx+/U5JhWXqi5eSW2srppREnpCNl84IEC+zSe/RYrqo5XpJFNtSZEbhpyeJoo0RMBUOlj5AR',
  spki: 'MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAwhbdMypy2EfCCTPa9+lE8mVRjW1md2lq5rmP6QfbCKySnsB10+aIAiUDfgE49zx68E3WMeJvXCi13bXgO/cXt3cFOHOja1Dq1KToRBvRtvmc3HQXTf+cmmnt4IgDJyR5oyKw9RuFPE1rbfntocdSBXHWwQUsRE2NpqyJEija3934Lx0vbXf9v4X+X7nVCKUemY1hLPrsg0pepb6xyFeOB6kikH1ruez2IuyypvEfLEtGaK35xS70fLbO/7Ba4TB69QJfi6jpx4DPfgyry3HRermdoogzsykk5S4YqpCouihs9Fr3nXyTx5QPsvN8RVQJq3lu+/QceNV3LqAaTgqK+QIDAQAB',
  v15: 'NX7MP8gqpAQB8NH9uJmWxrL9A2+/b2lfBeTf1eZ37cFcNA3AsIHvm0hu4GyauRXIO0xftxLAxwDw4yqHvwHvbhC6dYTVoLsIvV1yl15sfnW2p2zVFjX2WU5dhxbOk2TWMzDPaR25qerbKwFtSdCL1faDHs5n8KGHWf4/T2HIQ1eY8YPTgwsFWNDmETQ8Ln8KoySydNjc8gXIQXHZtsKkH8E5DF4Sh6Z4SZ88AN1WnImgYO7Qnv0hNpKkkB+X0aZ03EK4dK4Zvx91fth0oLNFzqAwBl6g9xMFVuGUWAaX5eREL9ZX0zuXmyM1izRiLRRlpMkxkOQXciBNyRNfizwdVw==',
  pss: 'dfa/+FO47LZWzTKeKwCUGbL4nF4NVUgiN8/a/a60jSe+bVZnqSUcOVvnIpGZryYBay6KdsmUijjOQC9EcEqRm3P8lPEuWU9sy3ycVddwvjGzXjXJmO3W3fXYFHbKX7qouxZtAjkrSbpVpzHznI+JMvpaiivn44Vki5tueqWe3dvH8OQzeJAWEOOn7Ht1BojokQWd3WZF4nbu9u3fcnXGqwVrLmWGGrTmHeSBdPwDsIbeqYigeNU6hwzeEanRuE9ZKb7COBtlWObJQPbRfsCjYPpt5ruenhNY7xyIGmmRfPvq8h+oLPX/CoLzHvqXVkK+kabKe11XWKV3GK/hTu4JCw==',
  oaep: 'AGoWpwxsBWKp4I7qdz2Cmi2cot0LvX1Hh6S+tvbkD3bGvi1dxtSjveCmSv4H1HVbzaa8pbXKhXdMnOQSXLnnUmvU2n7H+D0gpyCB7noRufcQXwqyGeu7UdV/nHgOemQ0OOtGWhTeU9BukAe962D3CAA6mRRcRDxGxi0O2lTNLtGh0Fdhq64jiD5YYZr3b3+wcfZmXJrJEoQL/LckEeuUxTStRBIOkuWaEdBej7Slud3CYFyXt0AOR/XVCWBPmkMDo77bWQzrR6cQ05tOinCr8m5ooHlkPvKtThF0NSNDFd3to97+1tHRjS9773LrGkRfOA8UKY60kl+Df7TMlQ3HMQ==',
  oaep1: 'qonCTI2nzH3Hw9eEnD6Ut0je2I7aENgJWZhQMxI76Yc07zO+Ft7SxBkA4//Sb7VHlr4uLtpKs8+w7DPvkFD3381lHbMvQNGreIZ3jyOE+T7x2gDn1aOexu/ipcmm6SwV9My7p3a87p6PG9qvtXsM195LC/mMBBoTYy8bN5nShNwvKxbtsHwBeN6HT7xR4JL91l2BnLXygjEp2ET5IIH0+pYkgUenspPOck4l2NhsY4L8DaTgdP5kMYhzXfoBnMTU/KtVYPJoiNTdIFKvjKbpPEf/RuYkhbt9bxpomqaNIMKpOBt8wv5ffZTOl9jkoOkpiHdWodtHfPOooz81OxHUlQ==',
};
const results = [];
const check = (name, ok) => results.push([name, !!ok]);
const fails = async (name, error, f) => {
  try { await f(); check(name, false); } catch (e) { check(`${name} (${e.name})`, e.name === error); }
};
const s = crypto.subtle;
const text = (t) => new TextEncoder().encode(t);
const hex = (b) => [...new Uint8Array(b)].map((x) => x.toString(16).padStart(2, '0')).join('');
const unhex = (h) => new Uint8Array((h.match(/../g) ?? []).map((x) => parseInt(x, 16)));
const b64 = (t) => Uint8Array.from(atob(t), (c) => c.charCodeAt(0));
const both = ['encrypt', 'decrypt'];
const raw = (bytes, algorithm, usages, extractable = false) => s.importKey('raw', bytes, algorithm, extractable, usages);

async function aes() {
  // NIST SP 800-38A, F.2 and F.5: four blocks, three key lengths.
  const plain = unhex('6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710');
  const iv = unhex('000102030405060708090a0b0c0d0e0f');
  const counter = unhex('f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff');
  for (const [key, cbc, ctr] of [
    ['2b7e151628aed2a6abf7158809cf4f3c',
      '7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b273bed6b8e3c1743b7116e69e222295163ff1caa1681fac09120eca307586e1a7',
      '874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff5ae4df3edbd5d35e5b4f09020db03eab1e031dda2fbe03d1792170a0f3009cee'],
    ['8e73b0f7da0e6452c810f32b809079e562f8ead2522c6b7b',
      '4f021db243bc633d7178183a9fa071e8b4d9ada9ad7dedf4e5e738763f69145a571b242012fb7ae07fa9baac3df102e008b0e27988598881d920a9e64f5615cd',
      '1abc932417521ca24f2b0459fe7e6e0b090339ec0aa6faefd5ccc2c6f4ce8e941e36b26bd1ebc670d1bd1d665620abf74f78a7f6d29809585a97daec58c6b050'],
    ['603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4',
      'f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d39f23369a9d9bacfa530e26304231461b2eb05e2c39be9fcda6c19078c6a9d1b',
      '601ec313775789a5b7a7f504bbf3d228f443e3ca4d62b59aca84e990cacaf5c52b0930daa23de94ce87017ba2d84988ddfc9c58db67aada613c2dd08457941a6'],
  ]) {
    const bits = key.length * 4;
    const c = await raw(unhex(key), 'AES-CBC', both);
    const e = await s.encrypt({ name: 'AES-CBC', iv }, c, plain);
    check(`AES-${bits}-CBC (SP 800-38A)`, hex(e).startsWith(cbc) && e.byteLength === 80);
    check(`AES-${bits}-CBC decrypts`, hex(await s.decrypt({ name: 'AES-CBC', iv }, c, e)) === hex(plain));
    const t = await raw(unhex(key), 'AES-CTR', both);
    for (const length of [64, 128]) {
      const e = await s.encrypt({ name: 'AES-CTR', counter, length }, t, plain);
      check(`AES-${bits}-CTR ${length} (SP 800-38A)`, hex(e) === ctr);
    }
  }
  const c = await raw(new Uint8Array(16), 'AES-CBC', both);
  await fails('CBC: broken padding', 'OperationError', () => s.decrypt({ name: 'AES-CBC', iv }, c, new Uint8Array(16)));
  await fails('CBC: a short iv', 'OperationError', () => s.encrypt({ name: 'AES-CBC', iv: new Uint8Array(12) }, c, plain));
  await fails('CBC: no iv', 'TypeError', () => s.encrypt({ name: 'AES-CBC' }, c, plain));

  // A counter of 4 bits wraps inside its own bits: the blocks are those of the counters ff, f0, f1.
  const t = await raw(new Uint8Array(16), 'AES-CTR', both);
  const at = (last, length, n) => s.encrypt({ name: 'AES-CTR', length, counter: new Uint8Array([...Array(15).fill(7), last]) }, t, new Uint8Array(n));
  const wrapped = hex(await at(0xff, 4, 40));
  check('CTR: a short counter wraps', wrapped === hex(await at(0xff, 128, 16)) + hex(await at(0xf0, 128, 24)));
  await fails('CTR: a counter comes twice', 'OperationError', () => at(0, 1, 33));
  await fails('CTR: length 0', 'OperationError', () => at(0, 0, 16));

  // The GCM specification's test cases 4 (12 bytes), 5 (8) and 6 (60), and 12 (192-bit key).
  const p = unhex('d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39');
  const additionalData = unhex('feedfacedeadbeeffeedfacedeadbeefabaddad2');
  const long = '9313225df88406e555909c5aff5269aa6a7a9538534f7da1e4c303d2a318a728c3c0c95156809539fcf0e2429a6b525416aedbf5a0de6a57a637b39b';
  for (const [name, key, nonce, cipher, tag] of [
    ['12-byte nonce', 'feffe9928665731c6d6a8f9467308308', 'cafebabefacedbaddecaf888', '42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091', '5bc94fbc3221a5db94fae95ae7121a47'],
    ['8-byte nonce', 'feffe9928665731c6d6a8f9467308308', 'cafebabefacedbad', '61353b4c2806934a777ff51fa22a4755699b2a714fcdc6f83766e5f97b6c742373806900e49f24b22b097544d4896b424989b5e1ebac0f07c23f4598', '3612d2e79e3b0785561be14aaca2fccb'],
    ['60-byte nonce', 'feffe9928665731c6d6a8f9467308308', long, '8ce24998625615b603a033aca13fb894be9112a5c3a211a8ba262a3cca7e2ca701e4a9a4fba43c90ccdcb281d48c7c6fd62875d2aca417034c34aee5', '619cc5aefffe0bfa462af43c1699d050'],
    ['192-bit key, 60-byte nonce', 'feffe9928665731c6d6a8f9467308308feffe9928665731c', long, 'd27e88681ce3243c4830165a8fdcf9ff1de9a1d8e6b447ef6ef7b79828666e4581e79012af34ddd9e2f037589b292db3e67c036745fa22e7e9b7373b', 'dcf566ff291c25bbb8568fc3d376a6d9'],
  ]) {
    const k = await raw(unhex(key), 'AES-GCM', both);
    for (const tagLength of [128, 96]) {
      const a = { name: 'AES-GCM', iv: unhex(nonce), additionalData, tagLength };
      const e = await s.encrypt(a, k, p);
      check(`GCM: ${name}, ${tagLength}-bit tag`, hex(e) === cipher + tag.slice(0, tagLength / 4));
      check(`GCM: ${name}, ${tagLength}-bit tag, decrypts`, hex(await s.decrypt(a, k, e)) === hex(p));
      const forged = new Uint8Array(e);
      forged[0] ^= 1;
      await fails(`GCM: ${name}, ${tagLength}-bit tag, forged`, 'OperationError', () => s.decrypt(a, k, forged));
    }
  }
  const k = await s.generateKey({ name: 'AES-GCM', length: 192 }, true, both);
  check('AES keys of 192 bits', k.algorithm.length === 192 && (await s.exportKey('jwk', k)).alg === 'A192GCM');
  await fails('GCM: shorter than its tag', 'OperationError', () => s.decrypt({ name: 'AES-GCM', iv: new Uint8Array(16) }, k, new Uint8Array(3)));
  await fails('GCM: a tag of 40 bits', 'OperationError', () => s.encrypt({ name: 'AES-GCM', iv: new Uint8Array(12), tagLength: 40 }, k, p));
}

async function rsa() {
  const message = text('made by OpenSSL');
  const imported = (format, name, hash, usages, extractable = true) =>
    s.importKey(format, b64(openssl[format]), { name, hash }, extractable, usages);

  const v15 = await imported('spki', 'RSASSA-PKCS1-v1_5', 'SHA-256', ['verify']);
  check('RSASSA verifies OpenSSL', await s.verify('RSASSA-PKCS1-v1_5', v15, b64(openssl.v15), message));
  check('RSASSA rejects another message', !(await s.verify('RSASSA-PKCS1-v1_5', v15, b64(openssl.v15), text('other'))));
  const v15key = await imported('pkcs8', 'RSASSA-PKCS1-v1_5', 'SHA-256', ['sign']);
  check('RSASSA signs as OpenSSL', hex(await s.sign('RSASSA-PKCS1-v1_5', v15key, message)) === hex(b64(openssl.v15)));
  check('RSA key algorithm', v15.algorithm.modulusLength === 2048 && v15.algorithm.publicExponent instanceof Uint8Array
    && v15.algorithm.publicExponent.join() === '1,0,1' && v15.algorithm.hash.name === 'SHA-256');
  check('RSA pkcs8 round-trips', hex(await s.exportKey('pkcs8', v15key)) === hex(b64(openssl.pkcs8)));
  check('RSA spki round-trips', hex(await s.exportKey('spki', v15)) === hex(b64(openssl.spki)));

  const pss = await imported('spki', 'RSA-PSS', 'SHA-384', ['verify']);
  check('PSS verifies OpenSSL', await s.verify({ name: 'RSA-PSS', saltLength: 20 }, pss, b64(openssl.pss), message));
  check('PSS rejects another salt length', !(await s.verify({ name: 'RSA-PSS', saltLength: 48 }, pss, b64(openssl.pss), message)));
  const psskey = await imported('pkcs8', 'RSA-PSS', 'SHA-384', ['sign']);
  for (const saltLength of [0, 48]) {
    const sig = await s.sign({ name: 'RSA-PSS', saltLength }, psskey, message);
    check(`PSS signs, salt ${saltLength}`, await s.verify({ name: 'RSA-PSS', saltLength }, pss, sig, message));
  }
  await fails('PSS: a salt longer than the key', 'OperationError', () => s.sign({ name: 'RSA-PSS', saltLength: 1000 }, psskey, message));
  await fails('PSS: a huge salt', 'OperationError', () => s.sign({ name: 'RSA-PSS', saltLength: 2 ** 31 }, psskey, message));

  for (const [hash, made] of [['SHA-256', openssl.oaep], ['SHA-1', openssl.oaep1]]) {
    const priv = await imported('pkcs8', 'RSA-OAEP', hash, ['decrypt', 'unwrapKey']);
    const pub = await imported('spki', 'RSA-OAEP', hash, ['encrypt', 'wrapKey']);
    check(`OAEP ${hash} reads OpenSSL`, hex(await s.decrypt('RSA-OAEP', priv, b64(made))) === hex(message));
    const a = { name: 'RSA-OAEP', label: text('label') };
    const e = await s.encrypt(a, pub, message);
    check(`OAEP ${hash} round-trips`, hex(await s.decrypt(a, priv, e)) === hex(message));
    await fails(`OAEP ${hash}: another label`, 'OperationError', () => s.decrypt('RSA-OAEP', priv, e));
    await fails(`OAEP ${hash}: too long`, 'OperationError', () => s.encrypt(a, pub, new Uint8Array(250)));
    const jwk = await s.exportKey('jwk', priv);
    check(`OAEP ${hash} JWK`, jwk.kty === 'RSA' && jwk.alg === (hash === 'SHA-1' ? 'RSA-OAEP' : 'RSA-OAEP-256')
      && ['n', 'e', 'd', 'p', 'q', 'dp', 'dq', 'qi'].every((m) => typeof jwk[m] === 'string'));
    const again = await s.importKey('jwk', jwk, { name: 'RSA-OAEP', hash }, true, ['decrypt']);
    check(`OAEP ${hash} JWK round-trips`, hex(await s.decrypt(a, again, e)) === hex(message));
    await fails(`OAEP ${hash}: a JWK for another algorithm`, 'DataError', () => s.importKey('jwk', jwk, { name: 'RSA-OAEP', hash: 'SHA-512' }, true, ['decrypt']));
  }
  await fails('RSA: a public key cannot sign', 'SyntaxError', () => imported('spki', 'RSA-PSS', 'SHA-256', ['sign']));
  await fails('RSA: broken data', 'DataError', () => s.importKey('spki', new Uint8Array(9), { name: 'RSA-PSS', hash: 'SHA-256' }, true, ['verify']));

  const pair = await s.generateKey({ name: 'RSA-OAEP', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' }, false, ['encrypt', 'decrypt']);
  const e = await s.encrypt('RSA-OAEP', pair.publicKey, message);
  check('RSA generates', hex(await s.decrypt('RSA-OAEP', pair.privateKey, e)) === hex(message)
    && pair.publicKey.usages.join() === 'encrypt' && pair.privateKey.usages.join() === 'decrypt'
    && pair.publicKey.extractable && !pair.privateKey.extractable);
}

async function derived() {
  // RFC 6070 and its SHA-256 counterpart (RFC 7914, section 11).
  const password = await raw(text('password'), 'PBKDF2', ['deriveBits', 'deriveKey']);
  const pbkdf2 = async (key, hash, salt, iterations, length) => hex(await s.deriveBits({ name: 'PBKDF2', hash, salt: text(salt), iterations }, key, length));
  check('PBKDF2 (RFC 6070) 1', await pbkdf2(password, 'SHA-1', 'salt', 1, 160) === '0c60c80f961f0e71f3a9b524af6012062fe037a6');
  check('PBKDF2 (RFC 6070) 4096', await pbkdf2(password, 'SHA-1', 'salt', 4096, 160) === '4b007901b765489abead49d926f721d065a429c1');
  const passwd = await raw(text('passwd'), 'PBKDF2', ['deriveBits']);
  check('PBKDF2 SHA-256 (RFC 7914)', await pbkdf2(passwd, 'SHA-256', 'salt', 1, 512) === '55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783');
  check('PBKDF2 of no password', (await pbkdf2(await raw(new Uint8Array(), 'PBKDF2', ['deriveBits']), 'SHA-256', 'salt', 1, 256)).length === 64);
  await fails('PBKDF2: no iterations', 'OperationError', () => pbkdf2(password, 'SHA-1', 'salt', 0, 160));
  await fails('PBKDF2: no length', 'OperationError', () => pbkdf2(password, 'SHA-1', 'salt', 1, null));
  await fails('PBKDF2 keys do not leave', 'SyntaxError', () => raw(text('x'), 'PBKDF2', ['deriveBits'], true));

  // RFC 5869, cases 1 and 3.
  const ikm = await raw(new Uint8Array(22).fill(11), 'HKDF', ['deriveBits']);
  const hkdf = async (salt, info) => hex(await s.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt: unhex(salt), info: unhex(info) }, ikm, 336));
  check('HKDF (RFC 5869) 1', await hkdf('000102030405060708090a0b0c', 'f0f1f2f3f4f5f6f7f8f9') === '3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865');
  check('HKDF (RFC 5869) 3', await hkdf('', '') === '8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8');
  await fails('HKDF: too long', 'OperationError', () => s.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt: unhex(''), info: unhex('') }, ikm, 255 * 256 + 8));

  // RFC 7748, section 6.1.
  const alice = await s.importKey('pkcs8', unhex('302e020100300506032b656e0422042077076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a'), 'X25519', false, ['deriveBits']);
  const bob = await raw(unhex('de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f'), 'X25519', [], true);
  check('X25519 (RFC 7748)', hex(await s.deriveBits({ name: 'X25519', public: bob }, alice, 256)) === '4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742');
  const zero = await raw(new Uint8Array(32), 'X25519', [], true);
  await fails('X25519: a point that gives zero', 'OperationError', () => s.deriveBits({ name: 'X25519', public: zero }, alice, 256));
}

async function agreed() {
  for (const algorithm of [{ name: 'ECDH', namedCurve: 'P-256' }, { name: 'X25519' }]) {
    const n = algorithm.name;
    const [a, b] = [await s.generateKey(algorithm, true, ['deriveBits', 'deriveKey']), await s.generateKey(algorithm, true, ['deriveBits', 'deriveKey'])];
    check(`${n} pair`, a.publicKey.usages.length === 0 && a.privateKey.usages.join() === 'deriveKey,deriveBits');
    const ab = hex(await s.deriveBits({ name: n, public: b.publicKey }, a.privateKey, 256));
    check(`${n} agrees`, ab === hex(await s.deriveBits({ name: n, public: a.publicKey }, b.privateKey, null)) && ab.length === 64);
    const some = new Uint8Array(await s.deriveBits({ name: n, public: b.publicKey }, a.privateKey, 12));
    check(`${n} gives some bits`, some.length === 2 && some[0] === parseInt(ab.slice(0, 2), 16) && some[1] === (parseInt(ab.slice(2, 4), 16) & 0xf0));
    await fails(`${n}: more bits than there are`, 'OperationError', () => s.deriveBits({ name: n, public: b.publicKey }, a.privateKey, 264));
    await fails(`${n}: a private key as the public one`, 'InvalidAccessError', () => s.deriveBits({ name: n, public: b.privateKey }, a.privateKey, 256));
    for (const [format, key, usages] of [['raw', a.publicKey, []], ['spki', a.publicKey, []], ['jwk', a.publicKey, []], ['pkcs8', a.privateKey, ['deriveBits']], ['jwk', a.privateKey, ['deriveBits']]]) {
      const out = await s.exportKey(format, key);
      const again = await s.importKey(format, out, algorithm, true, usages);
      const bits = key.type === 'public'
        ? await s.deriveBits({ name: n, public: again }, b.privateKey, 256)
        : await s.deriveBits({ name: n, public: b.publicKey }, again, 256);
      check(`${n} ${key.type} ${format} round-trips`, hex(bits) === ab);
    }
    const k = await s.deriveKey({ name: n, public: b.publicKey }, a.privateKey, { name: 'AES-GCM', length: 256 }, true, both);
    check(`${n} derives an AES key`, hex(await s.exportKey('raw', k)) === ab);
  }
}

async function wrapped() {
  const secret = await s.generateKey({ name: 'HMAC', hash: 'SHA-256' }, true, ['sign']);
  const plain = hex(await s.exportKey('raw', secret));
  const usages = ['wrapKey', 'unwrapKey'];
  const hidden = await s.generateKey({ name: 'AES-GCM', length: 256 }, false, both);
  for (const [algorithm, length] of [
    [{ name: 'AES-CBC', iv: new Uint8Array(16) }, 128],
    [{ name: 'AES-CTR', counter: new Uint8Array(16), length: 64 }, 192],
    [{ name: 'AES-GCM', iv: new Uint8Array(12) }, 256],
  ]) {
    const k = await s.generateKey({ name: algorithm.name, length }, false, usages);
    for (const format of ['raw', 'jwk']) {
      const w = await s.wrapKey(format, secret, k, algorithm);
      const u = await s.unwrapKey(format, w, k, algorithm, { name: 'HMAC', hash: 'SHA-256' }, true, ['sign']);
      check(`${algorithm.name} wraps ${format}`, hex(await s.exportKey('raw', u)) === plain);
    }
    await fails(`${algorithm.name}: a key that is not extractable`, 'InvalidAccessError', () => s.wrapKey('raw', hidden, k, algorithm));
    await fails(`${algorithm.name}: wrapping keys do not encrypt`, 'InvalidAccessError', () => s.encrypt(algorithm, k, new Uint8Array(1)));
  }
  // As a password manager does it: a key from the password opens the key of the data.
  const password = await raw(text('correct horse'), 'PBKDF2', ['deriveKey']);
  const kek = await s.deriveKey({ name: 'PBKDF2', hash: 'SHA-256', salt: text('salt'), iterations: 1000 }, password, { name: 'AES-GCM', length: 256 }, false, usages);
  check('a derived key keeps its secret', !kek.extractable && kek.usages.join() === 'wrapKey,unwrapKey');
  const rsa = await s.importKey('pkcs8', b64(openssl.pkcs8), { name: 'RSA-OAEP', hash: 'SHA-256' }, true, ['unwrapKey']);
  const iv = new Uint8Array(16);
  const w = await s.wrapKey('pkcs8', rsa, kek, { name: 'AES-GCM', iv });
  const u = await s.unwrapKey('pkcs8', w, kek, { name: 'AES-GCM', iv }, { name: 'RSA-OAEP', hash: 'SHA-256' }, false, ['unwrapKey']);
  const pub = await s.importKey('spki', b64(openssl.spki), { name: 'RSA-OAEP', hash: 'SHA-256' }, true, ['wrapKey']);
  const data = await s.wrapKey('raw', secret, pub, 'RSA-OAEP');
  const back = await s.unwrapKey('raw', data, u, 'RSA-OAEP', { name: 'HMAC', hash: 'SHA-256' }, true, ['sign']);
  check('RSA-OAEP wraps', hex(await s.exportKey('raw', back)) === plain && !u.extractable);
  await fails('a tampered wrapped key', 'OperationError', () => s.unwrapKey('pkcs8', new Uint8Array(w.byteLength), kek, { name: 'AES-GCM', iv }, { name: 'RSA-OAEP', hash: 'SHA-256' }, false, ['unwrapKey']));
}

async function refused() {
  await fails('usages are needed', 'SyntaxError', () => s.generateKey({ name: 'AES-CBC', length: 128 }, true, []));
  await fails('a private key needs usages', 'SyntaxError', () => s.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']));
  await fails('an unknown usage', 'TypeError', () => s.generateKey({ name: 'AES-CBC', length: 128 }, true, ['read']));
  await fails('an unknown algorithm', 'NotSupportedError', () => s.generateKey({ name: 'AES-XTS', length: 128 }, true, both));
  await fails('no name', 'TypeError', () => s.generateKey({ length: 128 }, true, both));
  await fails('a key of another algorithm', 'InvalidAccessError', async () =>
    s.encrypt({ name: 'AES-CBC', iv: new Uint8Array(16) }, await raw(new Uint8Array(16), 'AES-GCM', both), new Uint8Array(1)));
  await fails('a JWK that says it stays', 'DataError', () =>
    s.importKey('jwk', { kty: 'oct', k: 'AAAAAAAAAAAAAAAAAAAAAA', ext: false }, 'AES-CBC', true, both));
}

const done = (async () => {
  for (const part of [aes, rsa, derived, agreed, wrapped, refused]) {
    try { await part(); } catch (e) { check(`${part.name}: ${e.name}: ${e.message}`, false); }
  }
  return results;
})();
if (typeof document === 'undefined') done.then((r) => console.log(r.length, r.filter(([, ok]) => !ok)));
else done.then((r) => { document.getElementById('out').textContent = JSON.stringify(r); });
