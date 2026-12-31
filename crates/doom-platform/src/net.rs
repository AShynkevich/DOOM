// SPDX-License-Identifier: GPL-2.0-only

//! Non-blocking UDP transport for doom-engine's multiplayer protocol.
//!
//! Node 0 is always the local node. Remote hosts are supplied in node order
//! (host or host:port; bare hosts use `default_port`). Each socket binds
//! `0.0.0.0:<port>` and receives datagrams non-blockingly, mapping the source
//! address back to its node index. Exact address matches are preferred (so
//! multiple loopback instances on different ports work); if no exact match
//! exists, a unique remote with the same IP matches, matching Linux Doom's
//! source-IP identification for C peers on separate machines.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};

pub const DEFAULT_PORT: u16 = 5029;

#[derive(Debug)]
pub struct UdpNet {
    socket: UdpSocket,
    remotes: Vec<SocketAddr>,
}

fn parse_host_port(host: &str, default_port: u16) -> Result<(String, u16), String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("empty network host".into());
    }
    // Support "host:port" and "ip:port"; bracketed IPv6 is passed through.
    if let Some(rest) = host.strip_prefix('[') {
        let Some((addr, tail)) = rest.split_once(']') else {
            return Err(format!("invalid IPv6 host '{host}'"));
        };
        let port = match tail.strip_prefix(':') {
            Some(p) => p
                .parse::<u16>()
                .map_err(|_| format!("invalid port in host '{host}'"))?,
            None => default_port,
        };
        return Ok((addr.to_string(), port));
    }
    if host.matches(':').count() == 1 {
        let (addr, port_str) = host.rsplit_once(':').unwrap();
        let port = port_str
            .parse::<u16>()
            .map_err(|_| format!("invalid port in host '{host}'"))?;
        if port == 0 {
            return Err(format!("invalid port 0 in host '{host}'"));
        }
        return Ok((addr.to_string(), port));
    }
    Ok((host.to_string(), default_port))
}

fn resolve_host(host: &str, default_port: u16) -> Result<SocketAddr, String> {
    let (host, port) = parse_host_port(host, default_port)?;
    if port == 0 {
        return Err(format!("invalid port 0 for host '{host}'"));
    }
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let addrs: Vec<SocketAddr> = target
        .to_socket_addrs()
        .map_err(|e| format!("couldn't resolve network host '{host}': {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("network host '{host}' did not resolve"));
    }
    // Prefer IPv4 because the receiving socket binds 0.0.0.0.
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
        .ok_or_else(|| format!("network host '{host}' did not resolve"))
}

impl UdpNet {
    /// Bind `0.0.0.0:local_port` and resolve one remote address per node
    /// (node 1..=hosts.len()).
    pub fn bind(local_port: u16, hosts: &[String], default_port: u16) -> Result<Self, String> {
        if local_port == 0 {
            return Err("network port must be non-zero".into());
        }
        let socket = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], local_port)))
            .map_err(|e| format!("BindToPort: bind port {local_port}: {e}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("network socket nonblocking: {e}"))?;
        let remotes = hosts
            .iter()
            .map(|h| resolve_host(h, default_port))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { socket, remotes })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, String> {
        self.socket
            .local_addr()
            .map_err(|e| format!("network local_addr: {e}"))
    }

    pub fn num_remote_nodes(&self) -> usize {
        self.remotes.len()
    }

    /// Send an encoded packet to node index 1..=remotes.len().
    pub fn send_to_node(&self, node: usize, bytes: &[u8]) -> Result<(), String> {
        if node == 0 || node > self.remotes.len() {
            return Err(format!("invalid network destination node {node}"));
        }
        self.socket
            .send_to(bytes, self.remotes[node - 1])
            .map(|_| ())
            .map_err(|e| format!("network send to node {node}: {e}"))
    }

    /// Drain all currently queued datagrams, mapping sender node indices.
    pub fn recv_all(&self) -> Result<Vec<(usize, Vec<u8>)>, String> {
        let mut out = Vec::new();
        let mut buf = [0u8; 2048];
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((n, src)) => {
                    if let Some(node) = self.node_for_source(src) {
                        out.push((node, buf[..n].to_vec()));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(format!("network recv: {err}")),
            }
        }
        Ok(out)
    }

    fn node_for_source(&self, src: SocketAddr) -> Option<usize> {
        if let Some(idx) = self.remotes.iter().position(|a| *a == src) {
            return Some(idx + 1);
        }
        let ip = src.ip();
        let mut matches = self
            .remotes
            .iter()
            .enumerate()
            .filter(|(_, a)| a.ip() == ip);
        match (matches.next(), matches.next()) {
            (Some((idx, _)), None) => Some(idx + 1),
            _ => None,
        }
    }
}

/// Best-effort helper for tests/callers that want an IPv4 loopback host.
pub fn loopback_host(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// True if `addr` is an unspecified bind address (`0.0.0.0`/`::`).
pub fn is_any_addr(addr: IpAddr) -> bool {
    addr.is_unspecified()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_port_parsing_supports_default_and_explicit_ports() {
        assert_eq!(
            parse_host_port("example.com", 5029).unwrap(),
            ("example.com".to_string(), 5029)
        );
        assert_eq!(
            parse_host_port("127.0.0.1:6100", 5029).unwrap(),
            ("127.0.0.1".to_string(), 6100)
        );
        assert!(parse_host_port("127.0.0.1:0", 5029).is_err());
        assert!(parse_host_port("127.0.0.1:nope", 5029).is_err());
        assert!(parse_host_port("", 5029).is_err());
    }

    #[test]
    fn udp_loopback_routes_by_exact_source_port() {
        // Pick free ports by binding ephemeral sockets, then release them.
        let free = || {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.local_addr().unwrap().port()
        };
        let (pa, pb) = (free(), free());
        if pa == pb {
            return;
        }
        let a = UdpNet::bind(pa, &[loopback_host(pb)], pa).unwrap();
        let b = UdpNet::bind(pb, &[loopback_host(pa)], pb).unwrap();
        a.send_to_node(1, b"hello").unwrap();
        // Loopback delivery can take a moment but is normally immediate.
        let mut got = Vec::new();
        for _ in 0..100 {
            got = b.recv_all().unwrap();
            if !got.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, 1);
        assert_eq!(got[0].1, b"hello");
        assert!(a.send_to_node(0, b"x").is_err());
        assert!(a.send_to_node(2, b"x").is_err());
    }
}
