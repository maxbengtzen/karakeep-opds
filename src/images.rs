//! Article images are fetched from the internet. So that nobody can use the service to reach
//! internal addresses (SSRF), the addresses are checked after the DNS lookup, and the connection
//! is only made to the addresses that passed (so there is no gap for DNS rebinding). A URL with
//! an IP address instead of a name is checked directly, since it is never looked up.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::epub::{SourceImage, image_ext};
use crate::karakeep::{header, read_limited};

pub const MAX_REMOTE_IMAGE_BYTES: usize = 2_000_000;
const MAX_REDIRECTS: usize = 3;

fn in_v4(ip: Ipv4Addr, net: [u8; 4], bits: u32) -> bool {
    let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
    u32::from(ip) & mask == u32::from(Ipv4Addr::from(net)) & mask
}

fn in_v6(ip: Ipv6Addr, net: u128, bits: u32) -> bool {
    let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
    u128::from(ip) & mask == net & mask
}

/// `safe_remote_ip`, with a few more internal networks (among them CGNAT and addresses that map
/// into IPv4 via IPv6).
pub fn public_ip(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => ![
            ([127, 0, 0, 0], 8),     // loopback
            ([10, 0, 0, 0], 8),      // private
            ([172, 16, 0, 0], 12),   // private
            ([192, 168, 0, 0], 16),  // private
            ([169, 254, 0, 0], 16),  // link-local
            ([224, 0, 0, 0], 4),     // multicast
            ([0, 0, 0, 0], 8),       // "this network", unspecified
            ([100, 64, 0, 0], 10),   // CGNAT
            ([192, 0, 0, 0], 24),    // IETF protocol assignments
            ([192, 0, 2, 0], 24),    // documentation
            ([192, 88, 99, 0], 24),  // 6to4 relays (deprecated)
            ([198, 18, 0, 0], 15),   // benchmarking
            ([198, 51, 100, 0], 24), // documentation
            ([203, 0, 113, 0], 24),  // documentation
            ([240, 0, 0, 0], 4),     // reserved, broadcast
        ]
        .iter()
        .any(|&(net, bits)| in_v4(v4, net, bits)),
        IpAddr::V6(v6) => ![
            (0, 96),                            // unspecified, loopback, IPv4-compatible (deprecated)
            (0xfc00 << 112, 7),                 // unique local (private)
            (0xfe80 << 112, 10),                // link-local
            (0xff00 << 112, 8),                 // multicast
            (0x0064_ff9b << 96, 96),            // NAT64
            ((0x0064_ff9b_0001u128) << 80, 48), // local NAT64
            (0x0100 << 112, 64),                // discard
            (0x2001 << 112, 23),                // IETF protocol assignments
            ((0x2001_0db8u128) << 96, 32),      // documentation
            (0x2002 << 112, 16),                // 6to4
            (0x3fff << 112, 20),                // documentation
            (0x5f00 << 112, 16),                // segment routing
            (0xfec0 << 112, 10),                // site-local (deprecated)
        ]
        .iter()
        .any(|&(net, bits)| in_v6(v6, net, bits)),
    }
}

/// Looks the name up and keeps only public addresses.
struct PublicResolver;

impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| public_ip(a.ip())).collect();
            if addrs.is_empty() {
                return Err("images: address is not public".into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// The client for article images.
pub struct ImageClient {
    http: reqwest::Client,
    /// Off only in tests, which fetch from 127.0.0.1.
    protect: bool,
    user_agent: String,
}

pub fn tls() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    // ring rather than aws-lc-rs (C and cmake); rustls deprecates ring's provider only because it
    // lacks post-quantum key exchange.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

impl ImageClient {
    /// A client that only connects to public addresses and does not follow redirects by itself.
    pub fn new(timeout: Duration, version: &str) -> ImageClient {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .pool_max_idle_per_host(10)
            .pool_idle_timeout(Duration::from_secs(30))
            .dns_resolver(Arc::new(PublicResolver))
            .tls_backend_preconfigured(tls())
            .build()
            .expect("HTTP client");
        ImageClient { http, protect: true, user_agent: format!("karakeep-opds/{version}") }
    }

    #[cfg(test)]
    pub fn unprotected() -> ImageClient {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .tls_backend_preconfigured(tls())
            .build()
            .unwrap();
        ImageClient { http, protect: false, user_agent: "karakeep-opds/test".into() }
    }

    /// `fetch_remote_image`: only http(s), at most three redirects, only GIF, JPEG and PNG, at
    /// most 2 MB. Errors give `None`.
    pub async fn fetch(&self, raw_url: &str) -> Option<SourceImage> {
        let mut current = Url::parse(raw_url).ok()?;
        // Go's url.Parse leaves "https:///a" without a host, where WHATWG URLs find one.
        let after_scheme = raw_url.split_once("://").map_or("", |(_, rest)| rest);
        if after_scheme.is_empty() || after_scheme.starts_with(['/', '?', '#']) {
            return None;
        }
        for _ in 0..=MAX_REDIRECTS {
            if !matches!(current.scheme(), "http" | "https") {
                return None;
            }
            let ip = match current.host()? {
                url::Host::Domain(_) => None,
                url::Host::Ipv4(v4) => Some(IpAddr::V4(v4)),
                url::Host::Ipv6(v6) => Some(IpAddr::V6(v6)),
            };
            if self.protect && ip.is_some_and(|ip| !public_ip(ip)) {
                return None;
            }
            let resp = self.http.get(current.clone()).header("User-Agent", &self.user_agent).send().await.ok()?;
            let status = resp.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                current =
                    current.join(header(&resp, "location")).ok().filter(|_| !header(&resp, "location").is_empty())?;
                continue;
            }
            if !(200..=299).contains(&status) {
                return None;
            }
            let mt = crate::mime::media_type(header(&resp, "content-type"), "");
            image_ext(&mt)?;
            let data = read_limited(resp, MAX_REMOTE_IMAGE_BYTES).await.ok()??;
            return Some(SourceImage { data, media_type: mt, source: raw_url.to_string() });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_ips() {
        for (s, want) in [
            ("8.8.8.8", true),
            ("2606:4700::1111", true),
            ("93.184.216.34", true),
            ("127.0.0.1", false),
            ("10.1.2.3", false),
            ("172.16.0.1", false),
            ("192.168.1.1", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("0.0.0.0", false),
            ("224.0.0.1", false),
            ("::1", false),
            ("fe80::1", false),
            ("fd00::1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:192.168.1.1", false),
            ("64:ff9b::a00:1", false),
            ("198.18.0.1", false),
            ("255.255.255.255", false),
            ("::", false),
            ("ff02::1", false),
            ("2001:db8::1", false),
            ("::7f00:1", false),
            ("::ffff:0808:0808", true),
            ("192.88.99.1", false),
            ("3fff::1", false),
            ("fec0::1", false),
            ("2001:4860:4860::8888", true),
        ] {
            assert_eq!(public_ip(s.parse().unwrap()), want, "{s}");
        }
    }
}
