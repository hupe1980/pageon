//! Whether an identity works: its key directory is reachable, holds the key and is signed, and a
//! request signed by the identity verifies with what the directory publishes.

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

use crate::identity::{Identity, sha256, signature_base};
use crate::{Env, Request, Response};

/// Where verifiers look for the keys of an agent, below its address.
const WELL_KNOWN: &str = "/.well-known/http-message-signatures-directory";
/// A directory whose signature ends within this time is reported, in s.
const SOON_S: u64 = 7 * 86_400;

/// One thing that was looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Whether it is as it has to be.
    pub ok: bool,
    /// What was found.
    pub found: String,
    /// What to do about it; empty when there is nothing to do.
    pub fix: String,
}

impl Check {
    fn good(found: impl Into<String>) -> Self {
        Self {
            ok: true,
            found: found.into(),
            fix: String::new(),
        }
    }

    fn bad(found: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            ok: false,
            found: found.into(),
            fix: fix.into(),
        }
    }
}

/// The value of the first header `name`.
fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    (headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))).map(|(_, v)| v.trim())
}

/// The number of a signature parameter (`;expires=1700000000`).
fn number(params: &str, name: &str) -> Option<u64> {
    let at = params.find(&format!(";{name}="))? + name.len() + 2;
    let digits = params[at..].split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

/// Checks the signature `name` of a message: `value` gives its components. What is wrong, if
/// something is.
fn verify(
    key: &[u8],
    input: &str,
    signature: &str,
    value: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let (label, params) = input
        .split_once('=')
        .ok_or("Signature-Input has no label")?;
    let list = params
        .strip_prefix('(')
        .and_then(|p| p.split_once(')'))
        .ok_or("Signature-Input has no list of components")?
        .0;
    let mut components = Vec::new();
    for id in list.split_ascii_whitespace() {
        let v = value(id).ok_or_else(|| format!("it signs {id}, which is not in the answer"))?;
        components.push((id, v));
    }
    let components: Vec<(&str, &str)> = components.iter().map(|(i, v)| (*i, v.as_str())).collect();
    let bytes = signature
        .strip_prefix(&format!("{label}=:"))
        .and_then(|s| s.strip_suffix(':'))
        .and_then(|s| STANDARD.decode(s).ok())
        .ok_or("Signature does not belong to Signature-Input")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(signature_base(&components, params).as_bytes(), &bytes)
        .map_err(|_| "it was not made with this key for this address and this body".to_string())?;
    Ok(params.to_string())
}

impl Identity {
    /// The address of the key directory.
    pub fn directory_url(&self) -> String {
        format!("{}{WELL_KNOWN}", self.agent().trim_end_matches('/'))
    }

    /// Fetches the key directory as a verifier does and checks it at `now` (s since the epoch).
    /// Ends with the first finding that leaves nothing more to check.
    pub fn check(&self, env: &dyn Env, now: u64) -> Vec<Check> {
        let url = self.directory_url();
        let host = "host the output of `pageon identity directory` there";
        match env.fetch(&Request::get(&url)) {
            Err(e) => vec![Check::bad(format!("{url}: {e}"), host)],
            Ok(r) if r.status != 200 => {
                vec![Check::bad(format!("{url} answers {}", r.status), host)]
            }
            Ok(r) => {
                let mut all = vec![Check::good(format!("{url} answers"))];
                all.extend(self.check_directory(&r, now));
                all
            }
        }
    }

    fn check_directory(&self, r: &Response, now: u64) -> Vec<Check> {
        let new = "make it again with `pageon identity directory` and host the new one";
        let keys = serde_json::from_slice::<serde_json::Value>(&r.body).ok();
        let keys = keys.as_ref().and_then(|v| v["keys"].as_array());
        let Some(keys) = keys else {
            return vec![Check::bad(
                "the directory is no JSON with a list of keys",
                new,
            )];
        };
        let own = URL_SAFE_NO_PAD.encode(self.public_key());
        let Some(key) = keys.iter().find(|k| k["x"] == own.as_str()) else {
            let found = format!("none of its {} keys is {}", keys.len(), self.keyid());
            return vec![Check::bad(found, new)];
        };
        let mut all = Vec::new();
        let date = |name: &str| key[name].as_u64();
        if date("exp").is_some_and(|t| t <= now) || date("nbf").is_some_and(|t| t > now) {
            all.push(Check::bad("the key is there, but not valid today", new));
        } else {
            all.push(Check::good(format!("it holds the key {}", self.keyid())));
        }

        // A request as a site gets it, checked with the key that is published.
        let authority = "site.example";
        let published = key["x"]
            .as_str()
            .and_then(|x| URL_SAFE_NO_PAD.decode(x).ok());
        let [agent, input, signature] = self.sign(authority, now, &[0; 32]);
        let signed = verify(
            &published.unwrap_or_default(),
            &input.1,
            &signature.1,
            |id| match id {
                "\"@authority\"" => Some(authority.into()),
                "\"signature-agent\"" => Some(agent.1.clone()),
                _ => None,
            },
        );
        all.push(match signed {
            Ok(_) => Check::good("a request signed by this identity verifies with it"),
            Err(e) => Check::bad(format!("a signed request does not verify: {e}"), new),
        });

        let media = header(&r.headers, "content-type").unwrap_or_default();
        let media = media.split(';').next().unwrap_or_default().trim();
        if media != "application/http-message-signatures-directory+json" {
            all.push(Check::bad(
                format!("its Content-Type is {media:?}"),
                "serve it as application/http-message-signatures-directory+json",
            ));
        }
        all.push(self.check_binding(r, now));
        all
    }

    /// The directory's own signature, which binds it to its host.
    fn check_binding(&self, r: &Response, now: u64) -> Check {
        let serve = "serve it with the headers that `pageon identity directory` prints";
        let h = |name: &str| header(&r.headers, name);
        let (Some(input), Some(signature)) = (h("signature-input"), h("signature")) else {
            return Check::bad(
                "the directory is not signed, so some verifiers refuse it",
                serve,
            );
        };
        let digest = format!("sha-256=:{}:", STANDARD.encode(sha256(&r.body)));
        let found = verify(self.public_key(), input, signature, |id| match id {
            "\"@authority\";req" => Some(self.authority()),
            "\"content-digest\"" => Some(digest.clone()),
            _ => None,
        });
        match found {
            Err(e) => Check::bad(format!("the directory's signature is wrong: {e}"), serve),
            Ok(params) => match number(&params, "expires").map(|t| t.saturating_sub(now)) {
                Some(0) => Check::bad("the directory's signature has expired", serve),
                Some(left) => {
                    let mut c = Check::good(format!(
                        "the directory is signed for {} more days",
                        left / 86_400
                    ));
                    if left < SOON_S {
                        c.fix = "sign it again before then: `pageon identity directory`".into();
                    }
                    c
                }
                None => Check::good("the directory is signed"),
            },
        }
    }

    /// The host (and port) of the agent's address.
    pub fn authority(&self) -> String {
        let rest = self.agent().trim_start_matches("https://");
        rest.split('/')
            .next()
            .unwrap_or_default()
            .trim_end_matches(":443")
            .to_ascii_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NetError;

    const NOW: u64 = 1_800_000_000;

    /// A site that answers every request with the same.
    struct Host(Result<Response, NetError>);

    impl Env for Host {
        fn fetch(&self, req: &Request) -> Result<Response, NetError> {
            assert_eq!(req.url, format!("https://bot.test{WELL_KNOWN}"));
            assert!(req.headers.is_empty() && !req.allow_private);
            self.0.clone()
        }
        fn now_ms(&self) -> Result<u64, NetError> {
            Ok(NOW * 1000)
        }
        fn random_u64(&self) -> Result<u64, NetError> {
            Ok(4)
        }
    }

    fn identity(seed: u8) -> Identity {
        Identity::from_seed([seed; 32], "https://bot.test/").unwrap()
    }

    fn hosted(by: &Identity, created: u64, days: u64) -> Response {
        let (body, headers) = by.directory("bot.test", created, created + days * 86_400);
        Response {
            status: 200,
            headers,
            body: body.into_bytes(),
            cache: crate::CacheUse::default(),
        }
    }

    fn wrong(r: Response) -> Vec<String> {
        let all = identity(7).check(&Host(Ok(r)), NOW);
        let bad = all.iter().filter(|c| !c.ok);
        bad.map(|c| {
            assert!(!c.fix.is_empty(), "{c:?}");
            c.found.clone()
        })
        .collect()
    }

    #[test]
    fn a_hosted_directory_is_checked_as_a_verifier_does() {
        let id = identity(7);
        let good = || hosted(&id, NOW - 60, 90);
        assert!(wrong(good()).is_empty());
        let all = id.check(&Host(Ok(good())), NOW);
        assert_eq!(all.len(), 4, "{all:?}");

        let has = |r: Response, what: &str| {
            let w = wrong(r);
            assert!(w.len() == 1 && w[0].contains(what), "{what}: {w:?}");
        };
        has(
            Response {
                status: 404,
                ..good()
            },
            "answers 404",
        );
        has(hosted(&identity(8), NOW, 90), "none of its 1 keys");
        has(hosted(&id, NOW - 91 * 86_400, 90), "has expired");
        has(
            Response {
                body: b"<p>Hi</p>".to_vec(),
                ..good()
            },
            "no JSON",
        );
        let mut changed = good();
        changed.body.push(b'\n');
        has(changed, "signature is wrong");
        let mut elsewhere = good();
        elsewhere.headers = id.directory("other.test", NOW, NOW + 900).1;
        has(elsewhere, "signature is wrong");
        let mut bare = good();
        bare.headers.truncate(1);
        has(bare, "is not signed");
        let mut text = good();
        text.headers[0].1 = "text/plain".into();
        has(text, "text/plain");
        // It works, but not for long.
        let soon = id.check(&Host(Ok(hosted(&id, NOW, 2))), NOW);
        assert!(
            soon.iter().all(|c| c.ok) && !soon[3].fix.is_empty(),
            "{soon:?}"
        );
        let gone = id.check(&Host(Err(NetError::Network("no route".into()))), NOW);
        assert!(gone.len() == 1 && !gone[0].ok, "{gone:?}");
    }
}
