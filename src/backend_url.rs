use std::net::IpAddr;

/// Port the node's WebSocket server listens on.
const BACKEND_PORT: u16 = 8081;

/// Build the backend WebSocket URL for a client-supplied `target_ip`.
///
/// The value must be a plain IPv4/IPv6 address. Anything else (a hostname, or a
/// string carrying a port, path or fragment such as `host:80/#`) is rejected,
/// so the client cannot change the host or port this proxy connects to.
pub fn backend_url(target_ip: &str) -> Option<String> {
    let ip: IpAddr = target_ip.parse().ok()?;
    Some(match ip {
        IpAddr::V4(ip) => format!("ws://{}:{}", ip, BACKEND_PORT),
        IpAddr::V6(ip) => format!("ws://[{}]:{}", ip, BACKEND_PORT),
    })
}

#[cfg(test)]
mod tests {
    use super::backend_url;

    #[test]
    fn accepts_ipv4() {
        assert_eq!(
            backend_url("10.0.0.5").as_deref(),
            Some("ws://10.0.0.5:8081")
        );
    }

    #[test]
    fn accepts_ipv6_with_brackets_in_url() {
        assert_eq!(backend_url("::1").as_deref(), Some("ws://[::1]:8081"));
    }

    #[test]
    fn rejects_values_that_change_host_or_port() {
        for bad in [
            "evil.example:80/#",
            "10.0.0.5:9999",
            "10.0.0.5/path",
            "10.0.0.5#frag",
            "user@10.0.0.5",
            "example.com",
            " 10.0.0.5",
            "",
        ] {
            assert_eq!(backend_url(bad), None, "should reject {:?}", bad);
        }
    }
}
