//! Adresse du réseau local : IPv4 de l'interface qui porte la route par défaut (Wi-Fi, Ethernet),
//! jamais celles de Docker, des ponts, de Tailscale ou des VPN (sauf `bind` explicite).

use std::net::Ipv4Addr;

/// Interfaces à ignorer pour l'écoute automatique.
pub fn is_virtual(name: &str) -> bool {
    const PREFIXES: &[&str] = &["lo", "docker", "br-", "veth", "virbr", "vnet", "tailscale", "tun", "tap", "wg", "zt", "vmnet", "vboxnet", "lxc", "lxd", "cni", "flannel", "podman", "bnc"];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Interfaces des routes par défaut, d'après le texte de /proc/net/route (destination 00000000).
pub fn default_route_ifaces(route_table: &str) -> Vec<String> {
    let mut out: Vec<(u32, String)> = route_table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 8 || f[1] != "00000000" || f[7] != "00000000" {
                return None;
            }
            let metric = f[6].parse::<u32>().unwrap_or(u32::MAX);
            Some((metric, f[0].to_string()))
        })
        .collect();
    out.sort();
    let mut names: Vec<String> = Vec::new();
    for (_, n) in out {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// (interface, adresse IPv4) de toutes les interfaces actives.
fn all_ipv4() -> Vec<(String, Ipv4Addr)> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY : liste libérée par freeifaddrs ; pointeurs lus tant qu'elle vit.
    unsafe {
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut p = ifap;
        while !p.is_null() {
            let a = &*p;
            if !a.ifa_addr.is_null()
                && (*a.ifa_addr).sa_family as i32 == libc::AF_INET
                && a.ifa_flags & libc::IFF_UP as u32 != 0
            {
                let sin = &*(a.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr(a.ifa_name).to_string_lossy().into_owned();
                out.push((name, ip));
            }
            p = a.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}

/// Adresses d'écoute automatiques : celles de l'interface de la route par défaut si elles sont
/// privées ; à défaut, les adresses privées des interfaces non virtuelles.
pub fn lan_ipv4() -> Vec<Ipv4Addr> {
    let all = all_ipv4();
    let table = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    pick(&all, &default_route_ifaces(&table))
}

pub fn pick(all: &[(String, Ipv4Addr)], default_ifaces: &[String]) -> Vec<Ipv4Addr> {
    let private = |ip: &Ipv4Addr| ip.is_private() || ip.is_link_local();
    let mut v: Vec<Ipv4Addr> = default_ifaces
        .iter()
        .filter(|n| !is_virtual(n))
        .flat_map(|n| all.iter().filter(move |(m, _)| m == n).map(|(_, ip)| *ip))
        .filter(private)
        .collect();
    if v.is_empty() {
        v = all.iter().filter(|(n, ip)| !is_virtual(n) && private(ip)).map(|(_, ip)| *ip).collect();
    }
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table relevée sur le portable (Wi-Fi wlp0s20f3, passerelle 192.168.3.1, plus Docker et Tailscale).
    const ROUTE: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
wlp0s20f3\t00000000\t0103A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
wlp0s20f3\t0003A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n\
docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n";

    #[test]
    fn choix_de_l_adresse_du_reseau_local() {
        assert_eq!(default_route_ifaces(ROUTE), vec!["wlp0s20f3".to_string()]);
        let all = vec![
            ("lo".to_string(), Ipv4Addr::new(127, 0, 0, 1)),
            ("wlp0s20f3".to_string(), Ipv4Addr::new(192, 168, 3, 44)),
            ("tailscale0".to_string(), Ipv4Addr::new(100, 121, 18, 114)),
            ("docker0".to_string(), Ipv4Addr::new(172, 17, 0, 1)),
            ("br-3abc3fa3b9ac".to_string(), Ipv4Addr::new(172, 25, 0, 1)),
        ];
        assert_eq!(pick(&all, &default_route_ifaces(ROUTE)), vec![Ipv4Addr::new(192, 168, 3, 44)]);
        // Sans route par défaut (réseau local sans Internet) : interfaces physiques privées.
        assert_eq!(pick(&all, &[]), vec![Ipv4Addr::new(192, 168, 3, 44)]);
        // Route par défaut par le VPN : ignorée, repli sur le Wi-Fi.
        assert_eq!(pick(&all, &["tailscale0".into()]), vec![Ipv4Addr::new(192, 168, 3, 44)]);
    }
}
