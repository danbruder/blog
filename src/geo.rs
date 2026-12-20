//! IP -> ISO 3166-1 alpha-2 country, from DB-IP's free country file baked
//! into the image (like jumpy), so no visitor IP is ever sent anywhere.
//! The Elixir app asked ip-api.com; both return the same two-letter codes.

use std::net::IpAddr;
use std::sync::OnceLock;

fn reader() -> Option<&'static maxminddb::Reader<Vec<u8>>> {
    static GEO: OnceLock<Option<maxminddb::Reader<Vec<u8>>>> = OnceLock::new();
    GEO.get_or_init(|| {
        let path = std::env::var("GEO_DB").unwrap_or_else(|_| "/usr/share/blog/geo.mmdb".into());
        match maxminddb::Reader::open_readfile(&path) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::warn!(%path, error = %e, "no country lookups");
                None
            }
        }
    })
    .as_ref()
}

pub fn country(ip: Option<IpAddr>) -> Option<String> {
    let (geo, ip) = (reader()?, ip?);
    geo.lookup(ip)
        .ok()
        .and_then(|r| r.decode::<maxminddb::geoip2::Country>().ok().flatten())
        .and_then(|c| c.country.iso_code.map(|s| s.to_uppercase()))
        .filter(|c| c.len() == 2)
}
