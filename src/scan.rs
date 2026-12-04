//! Active local-network discovery.
//!
//! NDI devices answer on TCP 5960 (source discovery) and 5961+ (streams).
//! Discovery servers listen on TCP 5959. This module scans the local IPv4
//! subnets with short TCP connects; it deliberately does not rely on ICMP or
//! port scanners being installed.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream, UdpSocket};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const NDI_DISCOVERY_PORT: u16 = 5960;
pub const NDI_STREAM_PORT: u16 = 5961;
pub const NDI_SERVER_PORT: u16 = 5959;

/// Avoid turning a /16 into a 65k-host scan. The local /24 is always scanned.
const MAX_HOSTS: usize = 2048;
const MAX_WORKERS: usize = 128;
const PROGRESS_STEP: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    /// Interface name, e.g. `eth0` or `vlan11`.
    pub interface: String,
    pub local_ip: Ipv4Addr,
    /// Actual interface prefix length.
    pub prefix: u8,
}

impl Network {
    /// Prefix used for the scan. For networks larger than /24 we scan the
    /// local /24 so a /16 does not trigger a 65k-host probe.
    pub fn scan_prefix(&self) -> u8 {
        self.prefix.max(24).min(32)
    }

    pub fn scan_network(&self) -> Ipv4Addr {
        let prefix = self.scan_prefix();
        let mask = prefix_mask(prefix);
        Ipv4Addr::from(u32::from(self.local_ip) & mask)
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.scan_network(), self.scan_prefix())
    }

    pub fn hosts(&self) -> Vec<Ipv4Addr> {
        network_hosts(self.scan_network(), self.scan_prefix())
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScanProgress {
    pub scanned: usize,
    pub total: usize,
    pub ndi_hosts: usize,
    pub discovery_servers: usize,
}

#[derive(Clone, Debug)]
pub struct ScanHost {
    pub ip: Ipv4Addr,
    /// TCP 5960 open; this is the NDI discovery/query port.
    pub ndi_discovery: bool,
    /// TCP 5961 open; this is usually an active NDI stream port.
    pub ndi_stream: bool,
    /// TCP 5959 open; this looks like an NDI Discovery Server.
    pub discovery_server: bool,
}

impl ScanHost {
    pub fn is_ndi_device(&self) -> bool {
        self.ndi_discovery || self.ndi_stream
    }

    pub fn ports_label(&self) -> String {
        let mut ports = Vec::new();
        if self.ndi_discovery {
            ports.push(NDI_DISCOVERY_PORT);
        }
        if self.ndi_stream {
            ports.push(NDI_STREAM_PORT);
        }
        if self.discovery_server {
            ports.push(NDI_SERVER_PORT);
        }
        ports
            .into_iter()
            .map(|port| port.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub networks: Vec<String>,
    pub hosts: Vec<ScanHost>,
    pub local_ips: Vec<Ipv4Addr>,
    pub scanned: usize,
    pub total: usize,
    pub cancelled: bool,
    pub elapsed: Duration,
}

impl ScanResult {
    pub fn ndi_hosts(&self) -> impl Iterator<Item = &ScanHost> {
        self.hosts.iter().filter(|host| {
            host.is_ndi_device() && !host.ip.is_loopback() && !self.local_ips.contains(&host.ip)
        })
    }

    pub fn discovery_servers(&self) -> impl Iterator<Item = &ScanHost> {
        self.hosts.iter().filter(|host| host.discovery_server)
    }
}

/// Return local non-loopback IPv4 interfaces. Scans are limited to the local
/// /24 of each interface when the interface itself is larger.
pub fn local_networks() -> Vec<Network> {
    let mut all = Vec::new();
    let mut filtered = Vec::new();

    if let Ok(output) = Command::new("ip")
        .args(["-o", "-4", "addr", "show"])
        .output()
    {
        if output.status.success() {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let tokens: Vec<&str> = line.split_whitespace().collect();
                let interface = tokens.get(1).copied().unwrap_or("");
                let Some(inet) = tokens.iter().position(|token| *token == "inet") else {
                    continue;
                };
                let Some(cidr) = tokens.get(inet + 1) else {
                    continue;
                };
                let Some((ip_text, prefix_text)) = cidr.split_once('/') else {
                    continue;
                };
                let Ok(local_ip) = ip_text.parse::<Ipv4Addr>() else {
                    continue;
                };
                let Ok(prefix) = prefix_text.parse::<u8>() else {
                    continue;
                };
                if local_ip.is_loopback()
                    || local_ip.is_link_local()
                    || local_ip.is_multicast()
                    || local_ip.is_broadcast()
                    || local_ip.is_unspecified()
                    || prefix > 32
                {
                    continue;
                }

                let network = Network {
                    interface: interface.to_string(),
                    local_ip,
                    prefix,
                };
                if !all.iter().any(|existing: &Network| {
                    existing.local_ip == network.local_ip && existing.prefix == network.prefix
                }) {
                    all.push(network.clone());
                }
                if !is_virtual_interface(interface) {
                    filtered.push(network);
                }
            }
        }
    }

    let mut networks = if filtered.is_empty() { all } else { filtered };
    if networks.is_empty() {
        // Fallback for systems without iproute2: ask the OS which source
        // address it would use and scan that /24.
        if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
            if socket.connect("8.8.8.8:80").is_ok() {
                if let Ok(local) = socket.local_addr() {
                    if let std::net::IpAddr::V4(ip) = local.ip() {
                        if !ip.is_loopback() && !ip.is_unspecified() {
                            networks.push(Network {
                                interface: "default".to_string(),
                                local_ip: ip,
                                prefix: 24,
                            });
                        }
                    }
                }
            }
        }
    }

    let mut seen = BTreeSet::new();
    networks
        .retain(|network| seen.insert((u32::from(network.scan_network()), network.scan_prefix())));
    networks
}

fn is_virtual_interface(name: &str) -> bool {
    name.starts_with("docker")
        || name.starts_with("veth")
        || name.starts_with("virbr")
        || name.starts_with("lxc")
        || name.starts_with("incus")
        || name.starts_with("br-")
}

fn prefix_mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    }
}

fn network_hosts(network: Ipv4Addr, prefix: u8) -> Vec<Ipv4Addr> {
    let base = u32::from(network);
    let mask = prefix_mask(prefix);
    let network = base & mask;
    let broadcast = network | !mask;

    if prefix >= 31 {
        if prefix == 32 {
            return vec![Ipv4Addr::from(network)];
        }
        return vec![Ipv4Addr::from(network), Ipv4Addr::from(broadcast)];
    }

    (network + 1..broadcast).map(Ipv4Addr::from).collect()
}

pub fn host_count(networks: &[Network]) -> usize {
    collect_hosts(networks).len()
}

fn collect_hosts(networks: &[Network]) -> Vec<Ipv4Addr> {
    let mut hosts = BTreeSet::new();
    for network in networks {
        for host in network.hosts() {
            hosts.insert(host);
            if hosts.len() >= MAX_HOSTS {
                break;
            }
        }
        if hosts.len() >= MAX_HOSTS {
            break;
        }
    }
    // A server bound to loopback will not appear on an interface scan.
    hosts.insert(Ipv4Addr::LOCALHOST);
    hosts.into_iter().take(MAX_HOSTS).collect()
}

fn probe(host: Ipv4Addr, timeout: Duration) -> (bool, bool, bool) {
    let address = SocketAddrV4::new(host, NDI_DISCOVERY_PORT);
    let ndi_discovery = TcpStream::connect_timeout(&address.into(), timeout).is_ok();
    let address = SocketAddrV4::new(host, NDI_STREAM_PORT);
    let ndi_stream = TcpStream::connect_timeout(&address.into(), timeout).is_ok();
    let address = SocketAddrV4::new(host, NDI_SERVER_PORT);
    let discovery_server = TcpStream::connect_timeout(&address.into(), timeout).is_ok();
    (ndi_discovery, ndi_stream, discovery_server)
}

/// Scan all hosts in the supplied networks. Progress callbacks are invoked
/// from worker threads, so the callback must be `Send + Sync`.
pub fn scan<F>(
    networks: &[Network],
    timeout: Duration,
    cancel: Arc<AtomicBool>,
    progress: F,
) -> ScanResult
where
    F: Fn(ScanProgress) + Send + Sync,
{
    let started = Instant::now();
    let hosts = collect_hosts(networks);
    let total = hosts.len();
    let next = AtomicUsize::new(0);
    let scanned = AtomicUsize::new(0);
    let ndi_count = AtomicUsize::new(0);
    let server_count = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(total));

    progress(ScanProgress {
        scanned: 0,
        total,
        ndi_hosts: 0,
        discovery_servers: 0,
    });

    let workers = thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(8)
        .saturating_mul(8)
        .clamp(8, MAX_WORKERS)
        .min(total.max(1));

    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= hosts.len() {
                        break;
                    }
                    let host = hosts[index];
                    let (ndi_discovery, ndi_stream, discovery_server) = probe(host, timeout);
                    if ndi_discovery || ndi_stream {
                        ndi_count.fetch_add(1, Ordering::Relaxed);
                    }
                    if discovery_server {
                        server_count.fetch_add(1, Ordering::Relaxed);
                    }
                    let done = scanned.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Ok(mut results) = results.lock() {
                        results.push(ScanHost {
                            ip: host,
                            ndi_discovery,
                            ndi_stream,
                            discovery_server,
                        });
                    }
                    if done == total || done % PROGRESS_STEP == 0 {
                        progress(ScanProgress {
                            scanned: done,
                            total,
                            ndi_hosts: ndi_count.load(Ordering::Relaxed),
                            discovery_servers: server_count.load(Ordering::Relaxed),
                        });
                    }
                }
            });
        }
    });

    let mut hosts = results.into_inner().unwrap_or_default();
    hosts.sort_by_key(|host| u32::from(host.ip));
    let scanned = scanned.load(Ordering::Relaxed);
    let cancelled = cancel.load(Ordering::Relaxed) || scanned < total;

    ScanResult {
        networks: networks.iter().map(Network::label).collect(),
        local_ips: networks
            .iter()
            .map(|network| network.local_ip)
            .chain(std::iter::once(Ipv4Addr::LOCALHOST))
            .collect(),
        hosts,
        scanned,
        total,
        cancelled,
        elapsed: started.elapsed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_inside_small_network() {
        let network = Network {
            interface: "test0".to_string(),
            local_ip: "192.168.1.5".parse().unwrap(),
            prefix: 30,
        };
        assert_eq!(network.label(), "192.168.1.4/30");
        assert_eq!(
            network.hosts(),
            vec![
                "192.168.1.5".parse::<Ipv4Addr>().unwrap(),
                "192.168.1.6".parse::<Ipv4Addr>().unwrap()
            ]
        );
    }

    #[test]
    fn large_network_scans_local_24() {
        let network = Network {
            interface: "test0".to_string(),
            local_ip: "10.20.30.40".parse().unwrap(),
            prefix: 16,
        };
        assert_eq!(network.scan_prefix(), 24);
        assert_eq!(
            network.scan_network(),
            "10.20.30.0".parse::<Ipv4Addr>().unwrap()
        );
    }
}
