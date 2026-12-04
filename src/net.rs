//! Сеть «как в Wireshark», но без драйвера захвата: кто куда подключён, адаптеры и адреса,
//! фильтр по словам и скрытие рутины (службы Windows, внутренние порты программ).
use crate::tools::{exe_name, routine_name};
use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6};

/// Соединения одной программы с одним адресом (несколько сокетов — одна строка).
#[derive(Clone, Debug, PartialEq)]
pub struct Conn {
    pub name: String,
    pub pid: u32,
    pub remote: String,
    pub rport: u16,
    pub count: u32,
    /// Адрес в локальной сети (а не в интернете).
    pub lan: bool,
    /// Служебное: петля 127.0.0.1 или системная программа.
    pub routine: bool,
}

/// Сетевой адаптер, который сейчас включён.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Adapter {
    pub name: String,
    pub desc: String,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub mac: String,
    pub mbps: u64,
    pub wifi: bool,
    /// Виртуальный: Hyper-V, WSL, Docker, VirtualBox, VMware, Bluetooth.
    pub routine: bool,
    /// Туннель VPN: WireGuard, OpenVPN, Tailscale, WARP, Amnezia и другие.
    pub vpn: bool,
}

/// Как называют порт удалённой стороны.
pub fn service(port: u16) -> &'static str {
    match port {
        20 | 21 => "ftp",
        22 => "ssh",
        25 | 465 | 587 => "smtp",
        53 => "dns",
        80 | 8080 => "http",
        110 | 995 => "pop3",
        143 | 993 => "imap",
        443 | 8443 => "https",
        1433 => "mssql",
        3306 => "mysql",
        3389 => "rdp",
        5222 | 5223 => "xmpp",
        5228 => "google push",
        5432 => "postgres",
        6379 => "redis",
        9000 => "minio",
        27017 => "mongo",
        _ => "",
    }
}

fn private_v4(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback() || ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])
}

fn private_v6(ip: &Ipv6Addr) -> bool {
    let s = ip.segments()[0];
    ip.is_loopback() || (s & 0xffc0) == 0xfe80 || (s & 0xfe00) == 0xfc00
}

fn table(af: u32, kind: TCP_TABLE_CLASS) -> Vec<u8> {
    unsafe {
        let mut size = 0u32;
        let _ = GetExtendedTcpTable(None, &mut size, false, af, kind, 0);
        let mut buf = vec![0u8; size as usize + 4096];
        let mut size = buf.len() as u32;
        if GetExtendedTcpTable(Some(buf.as_mut_ptr() as *mut _), &mut size, false, af, kind, 0) != 0 {
            return Vec::new();
        }
        buf
    }
}

/// Установленные TCP-соединения, сгруппированные по программе и адресу.
pub fn connections() -> Vec<Conn> {
    const ESTAB: u32 = 5;
    let mut names: HashMap<u32, Option<String>> = HashMap::new();
    let mut out: Vec<Conn> = Vec::new();
    let mut add = |pid: u32, remote: String, rport: u16, lan: bool, loopback: bool| {
        if pid == 0 {
            return;
        }
        let name = names.entry(pid).or_insert_with(|| if pid == 4 { Some("System".into()) } else { exe_name(pid) }).clone();
        let Some(name) = name else { return };
        if let Some(c) = out.iter_mut().find(|c| c.pid == pid && c.remote == remote && c.rport == rport) {
            c.count += 1;
            return;
        }
        let routine = loopback || routine_name(&name);
        out.push(Conn { name, pid, remote, rport, count: 1, lan, routine });
    };
    unsafe {
        let b4 = table(AF_INET.0 as u32, TCP_TABLE_OWNER_PID_CONNECTIONS);
        if b4.len() >= 4 {
            let t = &*(b4.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                if r.dwState != ESTAB {
                    continue;
                }
                let ip = Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes());
                add(r.dwOwningPid, ip.to_string(), u16::from_be((r.dwRemotePort & 0xffff) as u16), private_v4(ip), ip.is_loopback());
            }
        }
        let b6 = table(AF_INET6.0 as u32, TCP_TABLE_OWNER_PID_CONNECTIONS);
        if b6.len() >= 4 {
            let t = &*(b6.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
            for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                if r.dwState != ESTAB {
                    continue;
                }
                let ip = Ipv6Addr::from(r.ucRemoteAddr);
                // IPv4 внутри IPv6 (::ffff:1.2.3.4) — показываем как IPv4.
                let (text, lan, lo) = match ip.to_ipv4_mapped() {
                    Some(v4) => (v4.to_string(), private_v4(v4), v4.is_loopback()),
                    None => (ip.to_string(), private_v6(&ip), ip.is_loopback()),
                };
                add(r.dwOwningPid, text, u16::from_be((r.dwRemotePort & 0xffff) as u16), lan, lo);
            }
        }
    }
    out.sort_by(|a, b| a.routine.cmp(&b.routine).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(b.count.cmp(&a.count)));
    out
}

unsafe fn sock_ip(sa: *const SOCKADDR) -> Option<String> {
    if sa.is_null() {
        return None;
    }
    match (*sa).sa_family {
        AF_INET => {
            let s = &*(sa as *const SOCKADDR_IN);
            Some(Ipv4Addr::from(s.sin_addr.S_un.S_addr.to_ne_bytes()).to_string())
        }
        AF_INET6 => {
            let s = &*(sa as *const SOCKADDR_IN6);
            Some(Ipv6Addr::from(s.sin6_addr.u.Byte).to_string())
        }
        _ => None,
    }
}

fn virtual_adapter(name: &str, desc: &str) -> bool {
    let t = format!("{name} {desc}").to_lowercase();
    ["hyper-v", "vethernet", "wsl", "docker", "virtualbox", "vmware", "bluetooth", "loopback", "npcap", "teredo", "isatap", "6to4"].iter().any(|k| t.contains(k))
}

/// Туннель VPN — по типу интерфейса (PPP, туннель) и по названию драйвера.
fn vpn_adapter(name: &str, desc: &str, if_type: u32) -> bool {
    let t = format!("{name} {desc}").to_lowercase();
    if [23, 131].contains(&if_type) {
        return !t.contains("teredo") && !t.contains("isatap") && !t.contains("6to4");
    }
    [
        "vpn", "wireguard", "wintun", "tap-windows", "tap-win", "openvpn", "tailscale", "zerotier", "cloudflare warp", "warp interface", "anyconnect", "globalprotect", "fortinet", "forticlient", "nordlynx", "proton", "expressvpn", "amnezia", "outline", "hiddify", "sing-tun", "singbox", "clash", "v2ray", "xray", "nekoray", "happ", "radmin", "hamachi", "softether", "pangp", "juniper", "pulse secure", "windscribe", "mullvad", "surfshark", "kaspersky secure connection", "adguard",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// Первый включённый туннель VPN — его название для подписи.
pub fn vpn_name(list: &[Adapter]) -> Option<String> {
    list.iter().find(|a| a.vpn).map(|a| if a.name.is_empty() { a.desc.clone() } else { a.name.clone() })
}

/// Системный прокси Windows (так работают многие «VPN» без туннеля): адрес или None.
pub fn proxy() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::*;
    unsafe {
        let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
        let mut on = 0u32;
        let mut len = 4u32;
        if RegGetValueW(HKEY_CURRENT_USER, key, w!("ProxyEnable"), RRF_RT_REG_DWORD, None, Some(&mut on as *mut u32 as *mut _), Some(&mut len)) != windows::Win32::Foundation::ERROR_SUCCESS || on == 0 {
            return None;
        }
        let mut buf = [0u16; 256];
        let mut len = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_CURRENT_USER, key, w!("ProxyServer"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) != windows::Win32::Foundation::ERROR_SUCCESS {
            return Some(String::new());
        }
        let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

/// Включённые адаптеры с адресами; сначала настоящие, с выходом в сеть.
pub fn adapters() -> Vec<Adapter> {
    let mut out = Vec::new();
    unsafe {
        let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
        let mut size = 16 * 1024u32;
        let mut buf: Vec<u64> = Vec::new();
        for _ in 0..3 {
            buf = vec![0u64; size as usize / 8 + 1];
            let r = GetAdaptersAddresses(0, flags, None, Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH), &mut size);
            if r == 0 {
                break;
            }
            if r != 111 {
                // 111 — буфер мал, повторить с новым размером; иначе — ошибка.
                return out;
            }
        }
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = &*p;
            p = a.Next;
            if a.OperStatus != IfOperStatusUp || a.IfType == 24 {
                continue;
            }
            let name = a.FriendlyName.to_string().unwrap_or_default();
            let desc = a.Description.to_string().unwrap_or_default();
            let vpn = vpn_adapter(&name, &desc, a.IfType);
            let mut ad = Adapter { routine: !vpn && virtual_adapter(&name, &desc), vpn, wifi: a.IfType == 71, mbps: a.TransmitLinkSpeed / 1_000_000, ..Default::default() };
            ad.name = name;
            ad.desc = desc;
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                if let Some(ip) = sock_ip((*u).Address.lpSockaddr) {
                    if ip.contains(':') {
                        if !ip.starts_with("fe80") {
                            ad.ipv6.push(ip);
                        }
                    } else {
                        ad.ipv4.push(ip);
                    }
                }
                u = (*u).Next;
            }
            let mut gw = a.FirstGatewayAddress;
            while !gw.is_null() && ad.gateway.is_none() {
                ad.gateway = sock_ip((*gw).Address.lpSockaddr).filter(|g| !g.contains(':') && g != "0.0.0.0");
                gw = (*gw).Next;
            }
            let mut d = a.FirstDnsServerAddress;
            while !d.is_null() && ad.dns.len() < 3 {
                if let Some(ip) = sock_ip((*d).Address.lpSockaddr).filter(|ip| !ip.starts_with("fec0")) {
                    ad.dns.push(ip);
                }
                d = (*d).Next;
            }
            let n = (a.PhysicalAddressLength as usize).min(8);
            ad.mac = a.PhysicalAddress[..n].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
            if ad.ipv4.is_empty() && ad.ipv6.is_empty() {
                continue;
            }
            out.push(ad);
        }
    }
    out.sort_by_key(|a| (a.routine, !a.vpn, a.gateway.is_none(), !a.wifi));
    out
}

/// Адрес этого компьютера в локальной сети: настоящий адаптер с шлюзом.
pub fn lan_ip(list: &[Adapter]) -> Option<String> {
    list.iter().filter(|a| !a.routine && !a.vpn).find(|a| a.gateway.is_some()).or_else(|| list.iter().find(|a| !a.routine && !a.vpn)).and_then(|a| a.ipv4.first().cloned())
}

/// Фильтр как строка поиска Wireshark, только проще: слова через пробел должны найтись все;
/// `!слово` — исключить; число — номер порта; `:3000` — то же.
pub fn filter_ok(filter: &str, hay: &str, ports: &[u16]) -> bool {
    let hay = hay.to_lowercase();
    filter.split_whitespace().all(|tok| {
        let (neg, t) = match tok.strip_prefix('!') {
            Some(t) => (true, t),
            None => (false, tok),
        };
        let t = t.trim_start_matches(':').to_lowercase();
        if t.is_empty() {
            return true;
        }
        let hit = match t.parse::<u16>() {
            Ok(n) => ports.contains(&n) || hay.contains(&t),
            Err(_) => hay.contains(&t),
        };
        hit != neg
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter() {
        let hay = "node.exe :3000 lan сеть";
        assert!(filter_ok("", hay, &[3000]));
        assert!(filter_ok("node", hay, &[3000]));
        assert!(filter_ok(":3000", hay, &[3000]));
        assert!(filter_ok("3000 node", hay, &[3000]));
        assert!(!filter_ok("!node", hay, &[3000]));
        assert!(!filter_ok("python", hay, &[3000]));
        assert!(filter_ok("!python", hay, &[3000]));
    }

    #[test]
    fn live_lists() {
        // Не падает и даёт осмысленные данные на любой машине.
        let ad = adapters();
        for a in &ad {
            assert!(!a.ipv4.is_empty() || !a.ipv6.is_empty());
        }
        let c = connections();
        assert!(c.iter().all(|c| c.count >= 1 && !c.name.is_empty()));
    }
}

#[cfg(test)]
mod probe {
    #[test]
    #[ignore]
    fn net_probe() {
        for a in super::adapters() {
            eprintln!("adapter vpn={} routine={} wifi={} v4={} v6={} gw={} dns={} mbps={}", a.vpn, a.routine, a.wifi, a.ipv4.len(), a.ipv6.len(), a.gateway.is_some(), a.dns.len(), a.mbps);
        }
        eprintln!("lan_ip found: {} vpn: {} proxy: {}", super::lan_ip(&super::adapters()).is_some(), super::vpn_name(&super::adapters()).is_some(), super::proxy().is_some());
        let c = super::connections();
        eprintln!("conns {} routine {} lan {}", c.len(), c.iter().filter(|c| c.routine).count(), c.iter().filter(|c| c.lan).count());
        for x in c.iter().filter(|c| !c.routine).take(12) {
            eprintln!("  {} x{} :{} {}", x.name, x.count, x.rport, super::service(x.rport));
        }
    }
}
