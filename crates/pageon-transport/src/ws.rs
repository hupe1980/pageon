//! WebSockets: the HTTP/1.1 upgrade on a fresh connection, then tungstenite framing over it.

use bytes::Bytes;
use http_body_util::Full;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use wreq_proto::conn::http1;
use wreq_proto::upgrade::Upgraded;

use crate::pool::{Target, build, open};
use crate::{Error, Request, Route, Transport};

/// An open WebSocket.
pub type WebSocket = WebSocketStream<Upgraded>;

fn accept_key(key: &str) -> String {
    use base64::Engine as _;
    let mut ctx = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA1_FOR_LEGACY_USE_ONLY);
    ctx.update(key.trim().as_bytes());
    ctx.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64::engine::general_purpose::STANDARD.encode(ctx.finish().as_ref())
}

/// Sends the upgrade request (headers exactly as given; `Sec-WebSocket-Key`,
/// `Sec-WebSocket-Version`, `Connection` and `Upgrade` added at the end if missing) and checks
/// the 101 reply. Any other status returns its head with an error.
pub(crate) async fn open_ws(
    t: &Transport,
    mut req: Request,
    route: &Route,
    max_message: usize,
) -> Result<(u16, Vec<(String, String)>, WebSocket), Error> {
    let target = Target::parse(&req.url)?;
    let has = |r: &Request, n: &str| r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
    for (k, v) in [
        ("Connection", "Upgrade"),
        ("Upgrade", "websocket"),
        ("Sec-WebSocket-Version", "13"),
    ] {
        if !has(&req, k) {
            req.headers.push((k.into(), v.into()));
        }
    }
    if !has(&req, "sec-websocket-key") {
        use base64::Engine as _;
        let mut nonce = [0u8; 16];
        aws_lc_rs::rand::fill(&mut nonce).map_err(|_| Error::Network("no randomness".into()))?;
        req.headers.push((
            "Sec-WebSocket-Key".into(),
            base64::engine::general_purpose::STANDARD.encode(nonce),
        ));
    }
    let key = req
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    // A new WebSocket connection offers only HTTP/1.1 (Chrome sends no ALPS then either).
    let (io, proxied) = open(t, &target, route, &["http/1.1"], true).await?;
    let (mut sender, conn) = http1::Builder::default()
        .handshake::<_, Full<Bytes>>(io)
        .await
        .map_err(crate::net)?;
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    req.method = "GET".into();
    let wire = build(&req, &target, false, proxied.as_ref(), t.config.identity)?;
    let resp = sender
        .try_send_request(wire)
        .await
        .map_err(|e| crate::net(e.into_error()))?;
    let status = resp.status().as_u16();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    if status != 101 {
        return Err(Error::Network(format!(
            "the server answered the WebSocket handshake with {status}"
        )));
    }
    let header = |n: &str| {
        headers
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    };
    if header("sec-websocket-accept") != Some(accept_key(&key).as_str())
        || !header("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
    {
        return Err(Error::Network(
            "the server's WebSocket handshake is invalid".into(),
        ));
    }
    let upgraded = wreq_proto::upgrade::on(resp).await.map_err(crate::net)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(max_message))
        .max_frame_size(Some(max_message));
    let ws = WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(config)).await;
    Ok((status, headers, ws))
}

#[cfg(test)]
mod tests {
    #[test]
    fn accept_key_matches_rfc6455() {
        assert_eq!(
            super::accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }
}
