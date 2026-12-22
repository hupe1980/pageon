//! What each profile sends: TLS parameters (Chrome), HTTP/2 settings and orders.

use wreq_proto::http2::{
    Http2Options, PseudoId, PseudoOrder, SettingId, SettingsOrder, StreamDependency, StreamId,
};

/// The agent profile's HTTP/2 receive windows. A peer may send at most a stream window ahead
/// of the reader, so this bounds what a stalled event stream holds before its queue charges it.
pub const AGENT_STREAM_WINDOW: u32 = 1 << 20;
/// The agent profile's connection-wide window: room for several streams of one page.
pub const AGENT_CONNECTION_WINDOW: u32 = 4 << 20;

/// The agent profile's HTTP/2 options.
pub fn agent_http2() -> Http2Options {
    Http2Options::builder()
        .initial_window_size(AGENT_STREAM_WINDOW)
        .initial_connection_window_size(AGENT_CONNECTION_WINDOW)
        .adaptive_window(false)
        .enable_push(false)
        .build()
}

/// One Chrome release's TLS parameters.
#[derive(Debug)]
pub struct ChromeTls {
    /// Release, such as 149.
    pub release: u16,
    /// Supported groups, in order.
    pub curves: &'static str,
    /// Signature algorithms, in order.
    pub sigalgs: &'static str,
    /// Cipher suites, in order.
    pub ciphers: &'static str,
    /// ALPS uses the new codepoint (0x44cd).
    pub alps_new_codepoint: bool,
}

/// Chrome's TLS parameters (unchanged since 132 apart from the ALPS codepoint).
pub static CHROME: ChromeTls = ChromeTls {
    release: 149,
    curves: "X25519MLKEM768:X25519:P-256:P-384",
    sigalgs: "ecdsa_secp256r1_sha256:rsa_pss_rsae_sha256:rsa_pkcs1_sha256:\
              ecdsa_secp384r1_sha384:rsa_pss_rsae_sha384:rsa_pkcs1_sha384:\
              rsa_pss_rsae_sha512:rsa_pkcs1_sha512",
    ciphers: "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:\
              TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256:TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256:\
              TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384:TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384:\
              TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256:\
              TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256:\
              TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA:TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA:\
              TLS_RSA_WITH_AES_128_GCM_SHA256:TLS_RSA_WITH_AES_256_GCM_SHA384:\
              TLS_RSA_WITH_AES_128_CBC_SHA:TLS_RSA_WITH_AES_256_CBC_SHA",
    alps_new_codepoint: true,
};

/// Chrome's HTTP/2 options: settings and their order, windows, the HEADERS priority and
/// pseudo-header order.
pub fn chrome_http2() -> Http2Options {
    Http2Options::builder()
        .initial_window_size(6_291_456)
        .initial_connection_window_size(15_728_640)
        .max_header_list_size(262_144)
        .header_table_size(65_536)
        .enable_push(false)
        // A document's HEADERS: exclusive on stream 0, weight 256 on the wire (captured).
        .headers_stream_dependency(StreamDependency::new(StreamId::zero(), 255, true))
        .headers_pseudo_order(
            PseudoOrder::builder()
                .extend([
                    PseudoId::Method,
                    PseudoId::Authority,
                    PseudoId::Scheme,
                    PseudoId::Path,
                ])
                .build(),
        )
        .settings_order(
            SettingsOrder::builder()
                .extend([
                    SettingId::HeaderTableSize,
                    SettingId::EnablePush,
                    SettingId::MaxConcurrentStreams,
                    SettingId::InitialWindowSize,
                    SettingId::MaxFrameSize,
                    SettingId::MaxHeaderListSize,
                    SettingId::EnableConnectProtocol,
                    SettingId::NoRfc7540Priorities,
                ])
                .build(),
        )
        .build()
}
