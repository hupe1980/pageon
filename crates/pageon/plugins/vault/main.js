// Logins from `vault.json`: in Bitwarden, Settings > Export > .json (Encrypted) > Password
// protected. VAULT_PASSWORD is the password of the export. Nothing leaves this file but the one
// value that pageon asks for, for the site it asks for.

const text = new TextEncoder();
const bytes = (base64) => Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
const hmac = (key, usage) =>
  crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, [usage]);

/** The keys of the export: PBKDF2, then one step of HKDF for each. */
async function keys(file, password) {
  const base = await crypto.subtle.importKey("raw", text.encode(password), "PBKDF2", false, ["deriveBits"]);
  const kdf = { name: "PBKDF2", hash: "SHA-256", salt: text.encode(file.salt), iterations: file.kdfIterations };
  const master = await hmac(await crypto.subtle.deriveBits(kdf, base, 256), "sign");
  const expand = (use) => crypto.subtle.sign("HMAC", master, text.encode(`${use}\x01`));
  return {
    decrypt: await crypto.subtle.importKey("raw", await expand("enc"), "AES-CBC", false, ["decrypt"]),
    check: await hmac(await expand("mac"), "verify"),
  };
}

/** Opens a text of the form `2.iv|data|mac`. */
async function open({ decrypt, check }, sealed) {
  const [iv, data, mac] = sealed.replace(/^2\./, "").split("|").map(bytes);
  const signed = new Uint8Array([...iv, ...data]);
  if (!(await crypto.subtle.verify("HMAC", check, mac, signed))) throw new Error("VAULT_PASSWORD is wrong");
  return new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-CBC", iv }, decrypt, data));
}

async function load({ VAULT_PASSWORD }) {
  const file = await fetch("./vault.json").then((r) => r.json(), () => null);
  if (!file) throw new Error("save the export as vault.json in the folder of the plugin");
  if (!file.passwordProtected) throw new Error("vault.json is not a password-protected export");
  if (file.kdfType !== 0) throw new Error("vault.json uses Argon2id: export from an account that is set to PBKDF2");
  const { items } = JSON.parse(await open(await keys(file, VAULT_PASSWORD), file.data));
  const seen = new Map();
  return items.filter((item) => item.login && !item.deletedDate).map((item) => {
    const word = item.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 50) || "login";
    const n = (seen.get(word) ?? 0) + 1;
    seen.set(word, n);
    return { ...item.login, name: n > 1 ? `${word}-${n}` : word, origins: (item.login.uris ?? []).map(origin) };
  });
}

function origin({ uri }) {
  const url = /^[a-z][a-z0-9+.-]*:/i.test(uri ?? "") ? uri : `https://${uri}`;
  return URL.canParse(url) ? new URL(url).origin : null;
}

/** @param {import("./pageon").Pageon} pageon */
export default (pageon) => {
  let vault;
  const logins = async (site) =>
    (await (vault ??= load(pageon.settings))).filter((login) => login.origins.includes(site));

  // The agent learns which logins there are for the site: handles, never values.
  pageon.on("page", async ({ url }) => {
    const found = await logins(new URL(url).origin);
    const lines = found.slice(0, 8).map(({ name, username, totp }) =>
      `${username || name}: password secret://vault/${name}${totp ? `, code secret://vault/${name}/otp` : ""}`);
    if (lines.length) return { note: `logins to type on this site: ${lines.join("; ")}` };
  });

  // It types a handle, and pageon asks for the value. The seed of a code is an otpauth: address.
  pageon.on("secret", async ({ name, origin }) => {
    const [word, field] = name.split("/");
    const login = (await logins(origin)).find((login) => login.name === word);
    if (field !== "otp") return login?.password;
    if (!login?.totp) return;
    return login.totp.startsWith("otpauth:") ? login.totp : `otpauth://totp/?secret=${login.totp.replace(/\s/g, "")}`;
  });
};
