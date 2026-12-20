//! Small shared helpers: random tokens, signed cookies, client IPs, flags.

use axum::http::{header, HeaderMap, HeaderValue};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub fn token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("random bytes");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Signs and verifies cookie values with HMAC-SHA256 over a key derived
/// from `SECRET_KEY_BASE`. Values are readable by the browser (they hold
/// nothing secret: an admin flag and expiry, a list of kudos'd paths) but
/// can't be forged.
#[derive(Clone)]
pub struct Signer {
    key: Vec<u8>,
}

impl Signer {
    pub fn new(secret: &str) -> Self {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac key");
        mac.update(b"blog cookie signing v1");
        Signer { key: mac.finalize().into_bytes().to_vec() }
    }

    fn mac(&self, data: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("hmac key");
        mac.update(data);
        mac
    }

    pub fn sign(&self, name: &str, value: &str) -> String {
        let payload = B64.encode(value);
        let sig = self.mac(format!("{name}={payload}").as_bytes()).finalize().into_bytes();
        format!("{payload}.{}", B64.encode(sig))
    }

    pub fn verify(&self, name: &str, signed: &str) -> Option<String> {
        let (payload, sig) = signed.split_once('.')?;
        let sig = B64.decode(sig).ok()?;
        self.mac(format!("{name}={payload}").as_bytes()).verify_slice(&sig).ok()?;
        String::from_utf8(B64.decode(payload).ok()?).ok()
    }

    /// Reads and verifies cookie `name` from the request.
    pub fn read(&self, headers: &HeaderMap, name: &str) -> Option<String> {
        cookie(headers, name).and_then(|v| self.verify(name, &v))
    }

    /// A `Set-Cookie` header value for a signed cookie (`max_age` seconds;
    /// 0 deletes it).
    pub fn set_cookie(&self, name: &str, value: &str, max_age: i64, secure: bool) -> HeaderValue {
        let v = if max_age == 0 { String::new() } else { self.sign(name, value) };
        let secure = if secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!("{name}={v}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}"))
            .expect("cookie header")
    }
}

pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|pair| {
        let (k, v) = pair.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

/// Best-effort client IP: the first `X-Forwarded-For` hop (litehouse's
/// Caddy sets it), or the socket peer. Same rule as the Elixir app.
pub fn client_ip(headers: &HeaderMap, peer: Option<std::net::SocketAddr>) -> Option<std::net::IpAddr> {
    if let Some(v) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(ip) = v.split(',').next().and_then(|s| s.trim().parse().ok()) {
            return Some(ip);
        }
    }
    peer.map(|p| p.ip())
}

/// "US" -> "🇺🇸"; anything that isn't two ASCII capitals gets a white flag.
pub fn flag(country: Option<&str>) -> String {
    match country.map(str::as_bytes) {
        Some([a, b]) if a.is_ascii_uppercase() && b.is_ascii_uppercase() => [*a, *b]
            .iter()
            .map(|c| char::from_u32(0x1F1E6 + (*c - b'A') as u32).unwrap())
            .collect(),
        _ => "🏳️".to_string(),
    }
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// "12345" -> "12,345".
pub fn format_count(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_cookies_round_trip_and_reject_tampering() {
        let s = Signer::new("secret");
        let signed = s.sign("admin", "yes");
        assert_eq!(s.verify("admin", &signed).as_deref(), Some("yes"));
        assert_eq!(s.verify("other", &signed), None, "bound to the cookie name");
        assert_eq!(Signer::new("different").verify("admin", &signed), None);
        let forged = format!("{}.{}", B64.encode("no"), signed.split_once('.').unwrap().1);
        assert_eq!(s.verify("admin", &forged), None);
    }

    #[test]
    fn flags_and_counts() {
        assert_eq!(flag(Some("US")), "🇺🇸");
        assert_eq!(flag(Some("us")), "🏳️");
        assert_eq!(flag(None), "🏳️");
        assert_eq!(format_count(12345), "12,345");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000000), "1,000,000");
    }

    #[test]
    fn forwarded_for_wins_over_peer() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9, 10.0.0.1"));
        let peer = "127.0.0.1:1234".parse().ok();
        assert_eq!(client_ip(&h, peer).unwrap().to_string(), "203.0.113.9");
        assert_eq!(client_ip(&HeaderMap::new(), peer).unwrap().to_string(), "127.0.0.1");
    }
}
