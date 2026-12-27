//! Защита веб-тулов от SSRF и утечки сведений о сервере.
//!
//! Модель управляет только `search_web` и `fetch_url`. Эта проверка не даёт ей
//! обратиться к loopback, приватным сетям, link-local (облачные метаданные
//! 169.254.169.254), служебным доменам и нестандартным портам. Основная защита
//! стоит на уровне сети (WEB_PROXY → Tor), это — дополнительный слой.

use std::net::{IpAddr, Ipv4Addr};

const ALLOWED_PORTS: [u16; 4] = [80, 443, 8080, 8443];

const BAD_SUFFIXES: [&str; 10] = [
    ".localhost", ".local", ".internal", ".lan", ".home", ".home.arpa", ".intranet", ".corp",
    ".private", ".localdomain",
];

fn ipv4_is_public(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (o[1] & 0xfe) == 18)
        || o[0] >= 240)
}

pub fn ip_is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_public(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ipv4_is_public(v4);
            }
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8))
        }
    }
}

/// Ok(()) — URL можно открывать; Err(причина) — нельзя.
pub fn check_url(raw: &str) -> Result<(), String> {
    let url = url::Url::parse(raw.trim()).map_err(|e| format!("некорректный URL ({e})"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("схема {} не разрешена", url.scheme()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("логин/пароль в URL запрещены".into());
    }
    if let Some(port) = url.port() {
        if !ALLOWED_PORTS.contains(&port) {
            return Err(format!("порт {port} не разрешён"));
        }
    }
    match url.host() {
        None => Err("в URL нет хоста".into()),
        Some(url::Host::Ipv4(ip)) => {
            if ip_is_public(IpAddr::V4(ip)) { Ok(()) } else { Err("внутренний IP-адрес".into()) }
        }
        Some(url::Host::Ipv6(ip)) => {
            if ip_is_public(IpAddr::V6(ip)) { Ok(()) } else { Err("внутренний IP-адрес".into()) }
        }
        Some(url::Host::Domain(domain)) => {
            let d = domain.trim_end_matches('.').to_ascii_lowercase();
            if d.is_empty()
                || !d.contains('.')
                || d == "localhost"
                || BAD_SUFFIXES.iter().any(|s| d.ends_with(s))
            {
                Err("внутреннее имя хоста".into())
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_public_sites() {
        assert!(check_url("https://example.com/page?q=1").is_ok());
        assert!(check_url("http://93.184.216.34/").is_ok());
        assert!(check_url("https://example.com:8443/").is_ok());
    }

    #[test]
    fn blocks_internal_addresses() {
        for u in [
            "http://127.0.0.1/",
            "http://localhost/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.5/",
            "http://192.168.1.1/",
            "http://172.16.0.1/",
            "http://100.64.0.1/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://2130706433/",
            "http://0x7f.0.0.1/",
            "http://metadata.google.internal/",
            "http://printer.local/",
            "http://tor:8118/",
        ] {
            assert!(check_url(u).is_err(), "должен блокироваться: {u}");
        }
    }

    #[test]
    fn blocks_bad_schemes_ports_and_credentials() {
        for u in [
            "file:///etc/passwd",
            "ftp://example.com/",
            "gopher://example.com/",
            "https://example.com:22/",
            "https://user:pass@example.com/",
            "не url",
        ] {
            assert!(check_url(u).is_err(), "должен блокироваться: {u}");
        }
    }
}
