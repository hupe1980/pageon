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
    /// Release, such as 159.
    pub release: u16,
    /// Supported groups, in order.
    pub curves: &'static str,
    /// Signature algorithms, in order.
    pub sigalgs: &'static str,
    /// Cipher suites, in order.
    pub ciphers: &'static str,
    /// ALPS uses the new codepoint (0x44cd).
    pub alps_new_codepoint: bool,
    /// The trust anchor IDs requested in the `trust_anchors` extension (each prefixed by its
    /// length), as the release's root store sends them.
    pub trust_anchors: &'static [u8],
}

/// Chrome 159's TLS parameters (captured from 159.0.8154.113: ML-DSA signature algorithms
/// first, and the `trust_anchors` extension).
pub static CHROME: ChromeTls = ChromeTls {
    release: 159,
    curves: "X25519MLKEM768:X25519:P-256:P-384",
    sigalgs: "mldsa44:mldsa65:mldsa87:ecdsa_secp256r1_sha256:rsa_pss_rsae_sha256:rsa_pkcs1_sha256:\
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
    trust_anchors: &[
        0x05, 0x82, 0xdf, 0x13, 0x02, 0x01, 0x05, 0x82, 0xdf, 0x13, 0x02, 0x06, 0x05, 0x82, 0xdf,
        0x13, 0x02, 0x0d, 0x05, 0x82, 0xdf, 0x13, 0x02, 0x0e, 0x05, 0x82, 0xdf, 0x13, 0x02, 0x0f,
        0x05, 0x82, 0xdf, 0x13, 0x02, 0x12, 0x05, 0x82, 0xdf, 0x13, 0x02, 0x13, 0x05, 0x82, 0xdf,
        0x13, 0x02, 0x14, 0x08, 0x83, 0x9a, 0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x07, 0x08, 0x83, 0x9a,
        0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x08, 0x08, 0x83, 0x9a, 0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x09,
        0x08, 0x83, 0x9a, 0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x0a, 0x08, 0x83, 0x9a, 0x64, 0x8c, 0x9b,
        0x2d, 0x01, 0x0b, 0x08, 0x83, 0x9a, 0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x0c, 0x08, 0x83, 0x9a,
        0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x0d, 0x08, 0x83, 0x9a, 0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x12,
        0x08, 0x83, 0x9a, 0x64, 0x8c, 0x9b, 0x2d, 0x01, 0x13, 0x04, 0xd6, 0x79, 0x09, 0x01, 0x04,
        0xd6, 0x79, 0x09, 0x04, 0x04, 0xd6, 0x79, 0x09, 0x05, 0x04, 0xd6, 0x79, 0x09, 0x06, 0x04,
        0xd6, 0x79, 0x09, 0x07, 0x04, 0xd6, 0x79, 0x09, 0x08, 0x04, 0xd6, 0x79, 0x09, 0x0a, 0x04,
        0xd6, 0x79, 0x09, 0x0b, 0x04, 0xd6, 0x79, 0x09, 0x0c, 0x04, 0xd6, 0x79, 0x09, 0x0d, 0x04,
        0xd6, 0x79, 0x09, 0x0f,
    ],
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
