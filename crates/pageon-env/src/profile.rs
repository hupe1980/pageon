//! Identity profiles: the honest `agent` default, or one pinned, coherent
//! Chrome chosen per session. Every layer reads its values from here: the network client, the
//! request headers, the client hints and what scripts see. Nothing is randomized.

use serde::{Deserialize, Serialize};

/// Who pageon says it is, at every layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Profile {
    /// pageon, an automated agent: its own user agent, which names the operating system (sites
    /// choose downloads by it), no client hints, `navigator.webdriver` true.
    Agent(Platform),
    /// pageon crawling a site: the agent's transport and script values, a crawler user agent
    /// (`pageon-crawler/<version>`) and its own robots.txt token, so sites can tell crawls from
    /// user-directed sessions.
    Crawler,
    /// Chrome 159 on a desktop platform, coherent across TLS, HTTP/2, headers, client hints
    /// and the values scripts read (the network layer needs the `chrome` feature).
    Chrome(Platform),
}

/// The desktop platform the Chrome profile runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    /// Windows 11, x86-64.
    Windows,
    /// macOS, on the host's architecture.
    Macos,
    /// Linux, on the host's architecture.
    Linux,
}

impl Platform {
    /// The machine's own platform.
    pub fn host() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }

    /// `windows`, `macos` or `linux`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }

    /// The user agent's platform token.
    fn ua_os(self) -> &'static str {
        match self {
            Self::Windows => "Windows NT 10.0; Win64; x64",
            // Chrome freezes the macOS token, on Apple silicon too.
            Self::Macos => "Macintosh; Intel Mac OS X 10_15_7",
            Self::Linux if arm() => "X11; Linux aarch64",
            Self::Linux => "X11; Linux x86_64",
        }
    }

    /// `navigator.platform`.
    pub fn navigator_platform(self) -> &'static str {
        match self {
            Self::Windows => "Win32",
            Self::Macos => "MacIntel",
            Self::Linux if arm() => "Linux aarch64",
            Self::Linux => "Linux x86_64",
        }
    }

    /// `sec-ch-ua-platform` and `userAgentData.platform`.
    pub fn ua_platform(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Macos => "macOS",
            Self::Linux => "Linux",
        }
    }

    /// `userAgentData`'s platform version.
    fn platform_version(self) -> &'static str {
        match self {
            // Windows 11 (as Chrome reports it).
            Self::Windows => "19.0.0",
            Self::Macos => "15.6.0",
            Self::Linux => "6.8.0",
        }
    }

    /// `userAgentData`'s architecture: the host's for macOS and Linux.
    fn architecture(self) -> &'static str {
        match self {
            Self::Windows => "x86",
            _ if arm() => "arm",
            _ => "x86",
        }
    }
}

fn arm() -> bool {
    cfg!(target_arch = "aarch64")
}

impl std::str::FromStr for Platform {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "host" => Ok(Self::host()),
            "windows" => Ok(Self::Windows),
            "macos" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            other => Err(format!(
                "unknown platform {other:?}: use host, windows, macos or linux"
            )),
        }
    }
}

/// The Chrome the Chrome profile pins (moving it is a bump of these and the
/// coherence test's values).
pub mod chrome {
    /// Major version.
    pub const MAJOR: u32 = 159;
    /// Full version (`navigator.userAgentData` high-entropy values).
    pub const FULL_VERSION: &str = "159.0.8154.113";
    /// `navigator.vendor`.
    pub const VENDOR: &str = "Google Inc.";
    /// Chrome's `accept` for documents.
    pub const ACCEPT_DOCUMENT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/jxl,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7";
    /// Chrome's `accept-encoding`.
    pub const ACCEPT_ENCODING: &str = "gzip, deflate, br, zstd";

    /// What a request is, for Chrome's header order.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind<'a> {
        /// An ordinary request with this Fetch destination (`document`, `style`, `empty`, …).
        Fetch(&'a str),
        /// An `EventSource` connection.
        EventSource,
        /// A WebSocket upgrade (HTTP/1.1, Chrome's header case).
        WebSocket,
    }

    // Header orders observed on the wire (`crates/pageon-transport/tests/fixtures`). `*` is
    // where headers without a place go, in their given order.
    const NAVIGATION: &[&str] = &[
        "sec-ch-ua",
        "sec-ch-ua-mobile",
        "sec-ch-ua-platform",
        "upgrade-insecure-requests",
        "user-agent",
        "accept",
        "*",
        "sec-fetch-site",
        "sec-fetch-mode",
        "sec-fetch-user",
        "sec-fetch-dest",
        "referer",
        "accept-encoding",
        "accept-language",
        "cookie",
        "priority",
    ];
    const SUBRESOURCE: &[&str] = &[
        "sec-ch-ua-platform",
        "user-agent",
        "sec-ch-ua",
        "sec-ch-ua-mobile",
        "accept",
        "*",
        "sec-fetch-site",
        "sec-fetch-mode",
        "sec-fetch-dest",
        "referer",
        "accept-encoding",
        "accept-language",
        "cookie",
        "priority",
    ];
    const EVENT_SOURCE: &[&str] = &[
        "pragma",
        "cache-control",
        "sec-ch-ua-platform",
        "user-agent",
        "accept",
        "sec-ch-ua",
        "sec-ch-ua-mobile",
        "*",
        "sec-fetch-site",
        "sec-fetch-mode",
        "sec-fetch-dest",
        "referer",
        "accept-encoding",
        "accept-language",
        "cookie",
        "priority",
    ];
    const WEBSOCKET: &[&str] = &[
        "host",
        "connection",
        "pragma",
        "cache-control",
        "user-agent",
        "upgrade",
        "origin",
        "sec-websocket-version",
        "*",
        "accept-encoding",
        "accept-language",
        "cookie",
        "sec-websocket-key",
        "sec-websocket-protocol",
    ];

    /// The `priority` header Chrome sends for a destination, where a capture showed it.
    fn priority(destination: &str) -> Option<&'static str> {
        Some(match destination {
            "document" | "frame" => "u=0, i",
            "style" => "u=0",
            "script" => "u=1",
            "image" => "u=2, i",
            "fetch" | "xhr" => "u=1, i",
            _ => return None,
        })
    }

    /// Puts a request's headers in Chrome's order for its kind and adds the headers Chrome
    /// always sends with it (`priority`; `pragma` and `cache-control` on realtime
    /// connections). A WebSocket upgrade gets Chrome's HTTP/1.1 header case.
    pub fn order(kind: Kind<'_>, headers: &mut Vec<(String, String)>) {
        let has =
            |h: &[(String, String)], n: &str| h.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
        let order = match kind {
            Kind::Fetch("document" | "frame") => NAVIGATION,
            Kind::Fetch(_) => SUBRESOURCE,
            Kind::EventSource => EVENT_SOURCE,
            Kind::WebSocket => WEBSOCKET,
        };
        if matches!(kind, Kind::EventSource | Kind::WebSocket) {
            for n in ["pragma", "cache-control"] {
                if !has(headers, n) {
                    headers.push((n.into(), "no-cache".into()));
                }
            }
        }
        let destination = match kind {
            Kind::Fetch(d) => Some(d),
            Kind::EventSource => Some("empty"),
            Kind::WebSocket => None,
        };
        if let Some(p) = destination.and_then(priority)
            && !has(headers, "priority")
        {
            headers.push(("priority".into(), p.into()));
        }
        let rest = order.iter().position(|n| *n == "*").unwrap_or(order.len());
        let rank = |k: &str| {
            let k = k.to_ascii_lowercase();
            order.iter().position(|n| *n == k).unwrap_or(rest)
        };
        // Stable: headers of equal rank keep their order.
        headers.sort_by_key(|(k, _)| rank(k));
        if kind == Kind::WebSocket {
            for (k, _) in headers.iter_mut() {
                *k = websocket_case(k);
            }
        }
    }

    /// Chrome's case for a WebSocket upgrade's header names (`Sec-WebSocket-Key`).
    fn websocket_case(name: &str) -> String {
        let lower = name.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("sec-websocket-") {
            return format!("Sec-WebSocket-{}", title(rest));
        }
        title(&lower)
    }

    fn title(name: &str) -> String {
        name.split('-')
            .map(|w| {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join("-")
    }
}

/// The `userAgentData` of a profile (UA Client Hints).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UaData {
    /// Brands with major versions, in `sec-ch-ua` order.
    pub brands: Vec<(String, String)>,
    /// Brands with full versions.
    pub full_version_list: Vec<(String, String)>,
    /// Mobile.
    pub mobile: bool,
    /// Platform (`Linux`).
    pub platform: &'static str,
    /// High-entropy values: architecture, bitness, model, platform version, full version.
    pub architecture: &'static str,
    /// `64`.
    pub bitness: &'static str,
    /// Empty on desktops.
    pub model: &'static str,
    /// The OS version.
    pub platform_version: &'static str,
    /// The full browser version.
    pub ua_full_version: &'static str,
    /// Form factors (`Desktop`).
    pub form_factors: Vec<&'static str>,
}

/// What `navigator` says under a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Navigator {
    /// `navigator.userAgent`.
    pub user_agent: String,
    /// `navigator.platform`.
    pub platform: &'static str,
    /// `navigator.vendor`.
    pub vendor: &'static str,
    /// `navigator.webdriver`: whether an automation tool controls the user agent.
    pub webdriver: bool,
    /// `navigator.userAgentData` (absent for the agent profile).
    pub ua_data: Option<UaData>,
}

/// Chromium's GREASE brand for a major version, and the order of the three brands
/// (`components/embedder_support/user_agent_utils.cc`).
pub fn chrome_brands(major: u32, full: Option<&str>) -> Vec<(String, String)> {
    const CHARS: [&str; 11] = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
    const VERSIONS: [&str; 3] = ["8", "99", "24"];
    const ORDERS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let s = major as usize;
    let grease = format!("Not{}A{}Brand", CHARS[s % 11], CHARS[(s + 1) % 11]);
    let gv = VERSIONS[s % 3];
    let v = full.map_or_else(|| major.to_string(), str::to_string);
    let input = [
        (
            grease,
            full.map_or_else(|| gv.to_string(), |_| format!("{gv}.0.0.0")),
        ),
        ("Chromium".to_string(), v.clone()),
        ("Google Chrome".to_string(), v),
    ];
    let mut out = vec![(String::new(), String::new()); 3];
    for (i, b) in input.into_iter().enumerate() {
        out[ORDERS[s % 6][i]] = b;
    }
    out
}

/// A brand list as a structured header (`"A";v="1", "B";v="2"`).
pub fn brand_header(brands: &[(String, String)]) -> String {
    brands
        .iter()
        .map(|(b, v)| format!("\"{b}\";v=\"{v}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Default for Profile {
    fn default() -> Self {
        Self::agent()
    }
}

impl Profile {
    /// `agent:<platform>`, `crawler` or `chrome:<platform>`.
    pub fn name(self) -> String {
        match self {
            Self::Agent(p) => format!("agent:{}", p.as_str()),
            Self::Crawler => "crawler".into(),
            Self::Chrome(p) => format!("chrome:{}", p.as_str()),
        }
    }

    /// The robots.txt product tokens that address this profile, most specific first
    /// ([`Profile::Crawler`]: `pageon-crawler`, then `pageon`).
    pub fn robots_tokens(self) -> &'static [&'static str] {
        match self {
            Self::Crawler => &["pageon-crawler", "pageon"],
            Self::Agent(_) | Self::Chrome(_) => &["pageon"],
        }
    }

    /// The agent profile on the machine's own platform.
    pub fn agent() -> Self {
        Self::Agent(Platform::host())
    }

    /// The Chrome profile on the machine's own platform.
    pub fn chrome() -> Self {
        Self::Chrome(Platform::host())
    }

    /// The `user-agent` header and `navigator.userAgent`.
    pub fn user_agent(self) -> String {
        match self {
            Self::Agent(p) => format!(
                "pageon/{} ({}; automated agent; +https://github.com/hupe1980/pageon)",
                env!("CARGO_PKG_VERSION"),
                p.ua_os(),
            ),
            Self::Crawler => crate::crawler_user_agent(),
            Self::Chrome(p) => format!(
                "Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{}.0.0.0 Safari/537.36",
                p.ua_os(),
                chrome::MAJOR
            ),
        }
    }

    /// The low-entropy client hints sent on requests to potentially trustworthy URLs.
    pub fn client_hints(self) -> Vec<(&'static str, String)> {
        match self {
            Self::Agent(_) | Self::Crawler => Vec::new(),
            Self::Chrome(p) => vec![
                (
                    "sec-ch-ua",
                    brand_header(&chrome_brands(chrome::MAJOR, None)),
                ),
                ("sec-ch-ua-mobile", "?0".into()),
                ("sec-ch-ua-platform", format!("\"{}\"", p.ua_platform())),
            ],
        }
    }

    /// What scripts read from `navigator`.
    pub fn navigator(self) -> Navigator {
        match self {
            Self::Agent(_) | Self::Crawler => Navigator {
                user_agent: self.user_agent(),
                platform: "",
                vendor: "",
                webdriver: true,
                ua_data: None,
            },
            Self::Chrome(p) => Navigator {
                user_agent: self.user_agent(),
                platform: p.navigator_platform(),
                vendor: chrome::VENDOR,
                webdriver: false,
                ua_data: Some(UaData {
                    brands: chrome_brands(chrome::MAJOR, None),
                    full_version_list: chrome_brands(chrome::MAJOR, Some(chrome::FULL_VERSION)),
                    mobile: false,
                    platform: p.ua_platform(),
                    architecture: p.architecture(),
                    bitness: "64",
                    model: "",
                    platform_version: p.platform_version(),
                    ua_full_version: chrome::FULL_VERSION,
                    form_factors: vec!["Desktop"],
                }),
            },
        }
    }
}

impl Serialize for Profile {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.name())
    }
}

impl<'de> Deserialize<'de> for Profile {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl std::str::FromStr for Profile {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s.split_once(':') {
            None if s == "agent" => Ok(Self::agent()),
            None if s == "crawler" => Ok(Self::Crawler),
            None if s == "chrome" => Ok(Self::chrome()),
            Some(("agent", p)) => Ok(Self::Agent(p.parse()?)),
            Some(("chrome", p)) => Ok(Self::Chrome(p.parse()?)),
            _ => Err(format!("unknown profile {s:?}: use agent or chrome")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(kind: chrome::Kind<'_>, given: &[&str]) -> Vec<String> {
        let mut h: Vec<(String, String)> = given
            .iter()
            .map(|n| (n.to_string(), String::new()))
            .collect();
        chrome::order(kind, &mut h);
        h.into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn chrome_header_order_follows_the_capture() {
        use chrome::Kind;
        // pageon-net's assembly order, then the transport's additions.
        let built = [
            "sec-ch-ua",
            "sec-ch-ua-mobile",
            "sec-ch-ua-platform",
            "accept",
            "accept-language",
            "referer",
            "sec-fetch-dest",
            "sec-fetch-mode",
            "sec-fetch-site",
            "user-agent",
            "accept-encoding",
        ];
        assert_eq!(
            names(Kind::Fetch("style"), &built),
            [
                "sec-ch-ua-platform",
                "user-agent",
                "sec-ch-ua",
                "sec-ch-ua-mobile",
                "accept",
                "sec-fetch-site",
                "sec-fetch-mode",
                "sec-fetch-dest",
                "referer",
                "accept-encoding",
                "accept-language",
                "priority",
            ]
        );
        let mut nav = built.to_vec();
        nav.extend(["upgrade-insecure-requests", "sec-fetch-user"]);
        assert_eq!(
            names(Kind::Fetch("document"), &nav),
            [
                "sec-ch-ua",
                "sec-ch-ua-mobile",
                "sec-ch-ua-platform",
                "upgrade-insecure-requests",
                "user-agent",
                "accept",
                "sec-fetch-site",
                "sec-fetch-mode",
                "sec-fetch-user",
                "sec-fetch-dest",
                "referer",
                "accept-encoding",
                "accept-language",
                "priority",
            ]
        );
        // A frame's document is a navigation too, by the name its request has.
        assert_eq!(
            names(Kind::Fetch("frame"), &nav),
            names(Kind::Fetch("document"), &nav)
        );
        for kind in ["fetch", "xhr"] {
            let last = names(Kind::Fetch(kind), &built).pop();
            assert_eq!(last.as_deref(), Some("priority"), "{kind}");
        }
        assert_eq!(
            names(Kind::EventSource, &built)[..5],
            [
                "pragma",
                "cache-control",
                "sec-ch-ua-platform",
                "user-agent",
                "accept"
            ]
        );
        assert_eq!(
            names(
                Kind::WebSocket,
                &["origin", "user-agent", "accept-language", "accept-encoding"]
            ),
            [
                "Pragma",
                "Cache-Control",
                "User-Agent",
                "Origin",
                "Accept-Encoding",
                "Accept-Language",
            ]
        );
    }

    #[test]
    fn grease_brands_follow_chromium() {
        // Observed on the wire: Chrome 157 and Chrome 149.
        assert_eq!(
            brand_header(&chrome_brands(157, None)),
            r#""Not-A.Brand";v="99", "Google Chrome";v="157", "Chromium";v="157""#
        );
        assert_eq!(
            brand_header(&chrome_brands(149, None)),
            r#""Google Chrome";v="149", "Chromium";v="149", "Not)A;Brand";v="24""#
        );
    }

    #[test]
    fn profiles_are_coherent() {
        for (platform, os, nav, ch) in [
            (Platform::Windows, "Windows NT 10.0", "Win32", "Windows"),
            (Platform::Macos, "Mac OS X", "MacIntel", "macOS"),
            (Platform::Linux, "Linux", "Linux", "Linux"),
        ] {
            let p = Profile::Chrome(platform);
            let n = p.navigator();
            assert_eq!(n.user_agent, p.user_agent());
            assert!(n.user_agent.contains(os) && n.user_agent.contains("Chrome/159.0.0.0"));
            assert!(n.platform.starts_with(nav), "{}", n.platform);
            let hints = p.client_hints();
            let ua = n.ua_data.unwrap();
            assert_eq!(ua.platform, ch);
            assert_eq!(hints[0].1, brand_header(&ua.brands));
            assert_eq!(hints[2].1, format!("\"{ch}\""));
            assert!(!n.webdriver);
            assert_eq!(p.name().parse::<Profile>(), Ok(p));
        }
        for (platform, os) in [
            (Platform::Windows, "Windows NT"),
            (Platform::Macos, "Macintosh"),
            (Platform::Linux, "Linux"),
        ] {
            let p = Profile::Agent(platform);
            let ua = p.user_agent();
            assert!(ua.starts_with("pageon/") && ua.contains(os) && ua.contains("automated agent"));
            assert_eq!(p.name().parse::<Profile>(), Ok(p));
        }
        assert_eq!("agent".parse::<Profile>(), Ok(Profile::agent()));
        let a = Profile::agent().navigator();
        assert!(a.webdriver && a.ua_data.is_none() && Profile::agent().client_hints().is_empty());
        assert_eq!("chrome".parse::<Profile>(), Ok(Profile::chrome()));
        assert!("chrome:beos".parse::<Profile>().is_err());
        let c = Profile::Crawler;
        assert_eq!(c.name().parse::<Profile>(), Ok(c));
        assert!(c.user_agent().starts_with("pageon-crawler/"));
        assert!(c.client_hints().is_empty() && c.navigator().webdriver);
    }
}
