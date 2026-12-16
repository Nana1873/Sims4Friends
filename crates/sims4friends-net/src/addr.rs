//! Address rules (LAN / tunnel only) and interface listing.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Turns an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) into plain IPv4.
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

fn allowed_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10
        || (o[0] == 172 && (o[1] & 0xF0) == 16)
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 100 && (o[1] & 0xC0) == 64)
        || (o[0] == 169 && o[1] == 254)
        || o[0] == 127
}

fn allowed_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip == Ipv6Addr::LOCALHOST || (first & 0xFE00) == 0xFC00 || (first & 0xFFC0) == 0xFE80
}

/// `true` for addresses Sims4Friends may talk to: RFC1918, CGNAT 100.64/10,
/// link-local, loopback, IPv6 ULA / link-local and IPv4-mapped forms of those.
pub fn is_allowed_peer(ip: IpAddr) -> bool {
    match canonical(ip) {
        IpAddr::V4(v4) => allowed_v4(v4),
        IpAddr::V6(v6) => allowed_v6(v6),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfaceKind {
    /// Ordinary private network (Ethernet, Wi-Fi, virtual switch).
    Lan,
    /// Point-to-point tunnel such as WireGuard, Tailscale or ZeroTier.
    Tunnel,
    Loopback,
    /// Public or otherwise unusable address.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub ip: IpAddr,
    pub kind: IfaceKind,
    /// Prefix length as reported by the system.
    pub prefix: u8,
    /// Directed broadcast address (IPv4, non-/32 only).
    pub broadcast: Option<Ipv4Addr>,
    /// The adapter has a default gateway, as the one to the real network does.
    pub gateway: bool,
    /// Only virtual machines on this computer can reach it.
    pub internal: bool,
}

/// Classifies one interface address. Pure, so it can be table-tested.
pub fn classify(name: &str, ip: IpAddr, prefix: u8) -> IfaceKind {
    let ip = canonical(ip);
    if ip.is_loopback() {
        return IfaceKind::Loopback;
    }
    if !is_allowed_peer(ip) {
        return IfaceKind::Other;
    }
    let lower = name.to_lowercase();
    let by_name = ["wg", "wireguard", "tun", "tailscale", "zerotier"].iter().any(|k| lower.contains(k));
    // A host route (/32) on a private address is how WireGuard adapters show
    // up on Windows regardless of what the user named the adapter.
    let host_route = ip.is_ipv4() && prefix >= 32;
    if by_name || host_route {
        IfaceKind::Tunnel
    } else {
        IfaceKind::Lan
    }
}

/// `true` for the networks between this computer and its virtual machines
/// (Hyper-V/WSL, VirtualBox, VMware, Docker, libvirt): nobody else can reach
/// them. An adapter with a gateway is never one, e.g. a virtual switch that
/// is bridged to the real network.
pub fn is_internal(name: &str, description: &str, gateway: bool) -> bool {
    if gateway {
        return false;
    }
    let (name, description) = (name.to_lowercase(), description.to_lowercase());
    ["virtualbox", "hyper-v", "vmware"].iter().any(|k| description.contains(k))
        || ["vethernet", "virtualbox", "vmware", "vboxnet", "vmnet", "virbr", "docker", "br-", "veth"].iter().any(|k| name.starts_with(k))
}

/// What is known about an adapter beyond its addresses.
struct Adapter {
    addresses: Vec<IpAddr>,
    name: String,
    description: String,
    gateway: bool,
}

/// All adapters as the system describes them; empty if it does not say.
#[cfg(windows)]
fn adapters() -> Vec<Adapter> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN};

    /// # Safety
    /// `text` is null or NUL-terminated.
    unsafe fn text(text: *const u16) -> String {
        if text.is_null() {
            return String::new();
        }
        let len = (0..1024).take_while(|n| *text.add(*n) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }

    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut out = Vec::new();
    let mut size = 32 * 1024u32;
    for _ in 0..4 {
        // u64 for the alignment the structures need.
        let mut buffer = vec![0u64; size as usize / 8 + 1];
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the buffer is writable and at least `size` bytes long.
        let result = unsafe { GetAdaptersAddresses(AF_UNSPEC.into(), flags, std::ptr::null(), first, &mut size) };
        const ERROR_BUFFER_OVERFLOW: u32 = 111;
        if result == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if result != 0 {
            return out;
        }
        let mut next: *const IP_ADAPTER_ADDRESSES_LH = first;
        // SAFETY: on success the buffer holds linked lists that end with null
        // and point into the buffer, which lives until after the loop.
        unsafe {
            while let Some(adapter) = next.as_ref() {
                let mut addresses = Vec::new();
                let mut unicast = adapter.FirstUnicastAddress.cast_const();
                while let Some(u) = unicast.as_ref() {
                    if let Some(sa) = u.Address.lpSockaddr.as_ref().filter(|sa| sa.sa_family == AF_INET) {
                        let v4 = &*(sa as *const _ as *const SOCKADDR_IN);
                        addresses.push(IpAddr::V4(Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr))));
                    }
                    unicast = u.Next;
                }
                out.push(Adapter {
                    addresses,
                    name: text(adapter.FriendlyName),
                    description: text(adapter.Description),
                    gateway: !adapter.FirstGatewayAddress.is_null(),
                });
                next = adapter.Next;
            }
        }
        return out;
    }
    out
}

#[cfg(not(windows))]
fn adapters() -> Vec<Adapter> {
    // Interface, destination, gateway, ...; destination 0 is the default route.
    let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let mut out = Vec::new();
    for line in routes.lines().skip(1) {
        let mut columns = line.split_whitespace();
        if let (Some(name), Some("00000000")) = (columns.next(), columns.next()) {
            out.push(Adapter { addresses: Vec::new(), name: name.to_string(), description: String::new(), gateway: true });
        }
    }
    out
}

/// All addresses of all interfaces that are up. Never fails; an error from
/// the system yields an empty list.
pub fn list_interfaces() -> Vec<Iface> {
    let mut out = Vec::new();
    let adapters = adapters();
    let Ok(all) = if_addrs::get_if_addrs() else { return out };
    for i in all {
        let (ip, prefix, broadcast) = match &i.addr {
            if_addrs::IfAddr::V4(a) => {
                // Windows reports the on-link prefix in `prefixlen`, which can be
                // narrower than the netmask (WireGuard: mask /24, prefix /32).
                let mask_bits = u32::from(a.netmask).count_ones() as u8;
                let prefix = a.prefixlen.max(mask_bits);
                let bc = if prefix >= 31 || a.ip.is_loopback() {
                    None
                } else {
                    Some(a.broadcast.unwrap_or_else(|| Ipv4Addr::from(u32::from(a.ip) | !u32::from(a.netmask))))
                };
                (IpAddr::V4(a.ip), prefix, bc)
            }
            if_addrs::IfAddr::V6(a) => (IpAddr::V6(a.ip), a.prefixlen, None),
        };
        let kind = classify(&i.name, ip, prefix);
        let adapter = adapters.iter().find(|a| a.addresses.contains(&ip) || a.name == i.name);
        let gateway = adapter.is_some_and(|a| a.gateway);
        let internal = kind == IfaceKind::Lan && is_internal(&i.name, adapter.map_or("", |a| &a.description), gateway);
        out.push(Iface { name: i.name, ip, kind, prefix, broadcast, gateway, internal });
    }
    out
}
