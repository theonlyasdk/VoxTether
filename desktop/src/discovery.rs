use crate::protocol::{PORT, SERVICE};
use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent};
use serde::Serialize;
use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Clone, Serialize)]
pub struct Device {
    pub name: String,
    pub address: String,
    pub usb: bool,
    pub service: Option<String>,
    pub paired: bool,
    pub peer_id: Option<String>,
}

#[derive(Clone, Copy)]
pub struct Wired {
    pub local: Ipv4Addr,
    pub phone: Ipv4Addr,
}

pub type Discovered = Arc<Mutex<HashMap<String, Vec<Device>>>>;

#[derive(Clone)]
pub struct Browser {
    pub discovered: Discovered,
    refresh: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
}

impl Browser {
    pub fn refresh(&self) {
        self.refresh.store(true, Ordering::Release);
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
    }
}

fn resolved_devices(info: &ResolvedService) -> Vec<Device> {
    let name = info
        .get_fullname()
        .strip_suffix(SERVICE)
        .unwrap_or(info.get_fullname())
        .trim_end_matches('.')
        .to_owned();
    let service = info
        .get_property_val_str("id")
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| Some(info.get_fullname().to_owned()));
    info.get_addresses_v4()
        .into_iter()
        .map(|ip| Device {
            name: name.clone(),
            address: SocketAddr::from((ip, info.get_port())).to_string(),
            usb: false,
            service: service.clone(),
            paired: false,
            peer_id: None,
        })
        .collect()
}

pub fn apply_resolved(
    discovered: &Discovered,
    fullname: &str,
    devices: Vec<Device>,
) {
    if devices.is_empty() {
        return;
    }
    discovered.lock().unwrap().insert(fullname.to_owned(), devices);
}

pub fn remove_address(discovered: &Discovered, address: &str) {
    let mut map = discovered.lock().unwrap();
    map.retain(|_, entries| {
        entries.retain(|device| device.address != address);
        !entries.is_empty()
    });
}

pub fn browse() -> Browser {
    let discovered = Discovered::default();
    let shared = discovered.clone();
    let refresh = Arc::new(AtomicBool::new(false));
    let trigger = refresh.clone();
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    thread::spawn(move || {
        let Ok(daemon) = ServiceDaemon::new() else {
            return;
        };
        let _ = daemon.set_ip_check_interval(5);
        let Ok(mut events) = daemon.browse(SERVICE) else {
            let _ = daemon.shutdown();
            return;
        };
        while !stop.load(Ordering::Acquire) {
            match events.recv_timeout(Duration::from_millis(500)) {
                Ok(ServiceEvent::ServiceResolved(info)) => {
                    let devices = resolved_devices(&info);
                    apply_resolved(&shared, info.get_fullname(), devices);
                }
                Ok(ServiceEvent::ServiceRemoved(_, name)) => {
                    shared.lock().unwrap().remove(&name);
                }
                Ok(_) => {}
                Err(_) if events.is_disconnected() => break,
                Err(_) => {
                    if trigger.swap(false, Ordering::AcqRel) {
                        let _ = daemon.stop_browse(SERVICE);
                        if let Ok(next) = daemon.browse(SERVICE) {
                            events = next;
                        } else {
                            break;
                        }
                    }
                }
            }
        }
        let _ = daemon.shutdown();
    });
    Browser {
        discovered,
        refresh,
        shutdown,
    }
}

pub fn list(discovered: &Discovered, wired: &[Wired]) -> Vec<Device> {
    let mut devices: Vec<_> = discovered
        .lock()
        .unwrap()
        .values()
        .flatten()
        .cloned()
        .collect();
    devices.extend(wired.iter().map(|adapter| Device {
        name: "USB tethered phone".into(),
        address: SocketAddr::from((adapter.phone, PORT)).to_string(),
        usb: true,
        service: None,
        paired: false,
        peer_id: None,
    }));
    #[cfg(target_os = "macos")]
    if crate::accessory_mac::available() {
        devices.push(Device {
            name: "USB accessory".into(),
            address: crate::accessory_mac::ADDRESS.to_string(),
            usb: true,
            service: None,
            paired: false,
            peer_id: None,
        });
    }
    devices.sort_by(|a, b| {
        b.usb
            .cmp(&a.usb)
            .then(a.name.cmp(&b.name))
            .then(a.address.cmp(&b.address))
    });
    devices.dedup_by(|a, b| a.address == b.address && a.usb == b.usb);
    devices
}

fn is_virtual_adapter(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "vethernet",
        "wsl",
        "hyper-v",
        "docker",
        "veth",
        "virbr",
        "vmware",
        "vmnet",
        "virtualbox",
        "vbox",
        "tailscale",
        "zerotier",
        "wireguard",
        "nordlynx",
        "protonvpn",
        "wintun",
        "tap-",
        "utun",
        "loopback",
    ]
    .iter()
    .any(|term| lower.contains(term))
}

fn is_usb_tether_adapter(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "rndis",
        "ndis based internet sharing",
        "usb ncm",
        "usbncm",
        "usb tether",
        "remote ndis",
        "cdc ncm",
        "cdc ecm",
        "usb ethernet",
        "android",
    ]
    .iter()
    .any(|term| lower.contains(term))
}

fn prioritize_invite_ips(mut candidates: Vec<(Ipv4Addr, bool /* has_gateway */, bool /* is_virtual */)>) -> Vec<Ipv4Addr> {
    candidates.sort_by_key(|(ip, has_gw, is_virt)| {
        let is_172 = (16..=31).contains(&ip.octets()[1]) && ip.octets()[0] == 172;
        (*is_virt, !*has_gw, is_172)
    });
    let mut result = Vec::new();
    for (ip, _, _) in candidates {
        if ip.is_private() && !ip.is_link_local() && !result.contains(&ip) {
            result.push(ip);
        }
    }
    result
}

#[cfg(target_os = "windows")]
struct AdapterInfo {
    name: String,
    up: bool,
    local: Ipv4Addr,
    gateway: Option<Ipv4Addr>,
}

#[cfg(target_os = "windows")]
fn windows_adapters() -> Vec<AdapterInfo> {
    use windows::Win32::{
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_INCLUDE_GATEWAYS, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, SOCKADDR, SOCKADDR_IN},
    };
    fn ip(pointer: *const SOCKADDR) -> Option<Ipv4Addr> {
        if pointer.is_null() || unsafe { (*pointer).sa_family } != AF_INET {
            return None;
        }
        let value = unsafe { (*pointer.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr };
        Some(Ipv4Addr::from(value.to_ne_bytes()))
    }
    let mut result = Vec::new();
    let mut length = 32_768;
    let mut buffer = vec![0u64; length as usize / 8];
    loop {
        let code = unsafe {
            GetAdaptersAddresses(
                AF_INET.0.into(),
                GAA_FLAG_INCLUDE_GATEWAYS,
                None,
                Some(buffer.as_mut_ptr().cast()),
                &mut length,
            )
        };
        if code == 0 {
            break;
        }
        if code != 111 || length as usize <= buffer.len() * 8 {
            return result;
        }
        buffer.resize((length as usize).div_ceil(8), 0);
    }
    let mut pointer = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while let Some(adapter) = unsafe { pointer.as_ref() } {
        pointer = adapter.Next;
        let description = unsafe { adapter.Description.to_string() }.unwrap_or_default();
        let friendly = unsafe { adapter.FriendlyName.to_string() }.unwrap_or_default();
        let Some(local) = (unsafe { adapter.FirstUnicastAddress.as_ref() })
            .and_then(|entry| ip(entry.Address.lpSockaddr))
        else {
            continue;
        };
        if local.is_loopback() || local.is_link_local() {
            continue;
        }
        let gateway = (unsafe { adapter.FirstGatewayAddress.as_ref() })
            .and_then(|entry| ip(entry.Address.lpSockaddr))
            .filter(|gw| gw.is_private() && !gw.is_link_local());
        result.push(AdapterInfo {
            name: format!("{description} {friendly}"),
            up: adapter.OperStatus == IfOperStatusUp,
            local,
            gateway,
        });
    }
    result
}

#[cfg(target_os = "windows")]
pub fn wired() -> Vec<Wired> {
    windows_adapters()
        .into_iter()
        .filter_map(|adapter| {
            if !adapter.up || !is_usb_tether_adapter(&adapter.name) {
                return None;
            }
            Some(Wired {
                local: adapter.local,
                phone: adapter.gateway?,
            })
        })
        .collect()
}

#[cfg(target_os = "windows")]
pub fn gateways() -> Vec<Ipv4Addr> {
    let mut adapters = windows_adapters();
    adapters.sort_by_key(|a| is_virtual_adapter(&a.name));
    let mut result = Vec::new();
    for adapter in adapters {
        if adapter.up
            && let Some(gw) = adapter.gateway
            && !result.contains(&gw)
        {
            result.push(gw);
        }
    }
    result
}

#[cfg(target_os = "windows")]
pub fn invite_ips() -> Vec<Ipv4Addr> {
    let candidates = windows_adapters()
        .into_iter()
        .filter(|a| a.up)
        .map(|a| (a.local, a.gateway.is_some(), is_virtual_adapter(&a.name)))
        .collect();
    prioritize_invite_ips(candidates)
}

#[cfg(target_os = "linux")]
pub fn wired() -> Vec<Wired> {
    use std::{fs, process::Command};
    let Ok(addresses) = local_ip_address::list_afinet_netifas() else {
        return Vec::new();
    };
    addresses
        .into_iter()
        .filter_map(|(name, address)| {
            let std::net::IpAddr::V4(local) = address else {
                return None;
            };
            let path = fs::canonicalize(format!("/sys/class/net/{name}/device")).ok()?;
            if !path
                .components()
                .any(|part| part.as_os_str().to_string_lossy().starts_with("usb"))
            {
                return None;
            }
            let output = Command::new("ip")
                .args(["-j", "-4", "route", "show", "dev", &name])
                .output()
                .ok()?;
            let routes: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).ok()?;
            let phone = routes
                .iter()
                .find_map(|route| route.get("gateway")?.as_str()?.parse().ok())?;
            Some(Wired { local, phone })
        })
        .collect()
}

#[cfg(target_os = "linux")]
pub fn gateways() -> Vec<Ipv4Addr> {
    use std::process::Command;
    let Ok(output) = Command::new("ip")
        .args(["-j", "-4", "route", "show"])
        .output()
    else {
        return Vec::new();
    };
    let Ok(routes) = serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for route in routes {
        if let Some(gw) = route
            .get("gateway")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            && gw.is_private()
            && !gw.is_link_local()
            && !result.contains(&gw)
        {
            result.push(gw);
        }
    }
    result
}

#[cfg(target_os = "linux")]
pub fn invite_ips() -> Vec<Ipv4Addr> {
    let Ok(addresses) = local_ip_address::list_afinet_netifas() else {
        return Vec::new();
    };
    let wired_locals: Vec<Ipv4Addr> = wired().into_iter().map(|w| w.local).collect();
    let candidates = addresses
        .into_iter()
        .filter_map(|(name, addr)| match addr {
            std::net::IpAddr::V4(ip) if ip.is_private() && !ip.is_link_local() => Some((
                ip,
                wired_locals.contains(&ip) || name.starts_with("wl") || name.starts_with("en") || name.starts_with("eth"),
                is_virtual_adapter(&name),
            )),
            _ => None,
        })
        .collect();
    prioritize_invite_ips(candidates)
}

#[cfg(target_os = "macos")]
pub fn wired() -> Vec<Wired> {
    use std::process::Command;
    let Ok(ports) = Command::new("networksetup")
        .arg("-listallhardwareports")
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&ports.stdout)
        .split("\n\n")
        .filter_map(|block| {
            let port = block
                .lines()
                .find_map(|line| line.strip_prefix("Hardware Port: "))?;
            if !(port.contains("USB") || port.contains("NCM") || port.contains("Android")) {
                return None;
            }
            let name = block
                .lines()
                .find_map(|line| line.strip_prefix("Device: "))?;
            let option = |key: &str| -> Option<Ipv4Addr> {
                let args = if key == "address" {
                    vec!["getifaddr", name]
                } else {
                    vec!["getoption", name, key]
                };
                let output = Command::new("ipconfig").args(args).output().ok()?;
                String::from_utf8_lossy(&output.stdout).trim().parse().ok()
            };
            Some(Wired {
                local: option("address")?,
                phone: option("router")?,
            })
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub fn gateways() -> Vec<Ipv4Addr> {
    use std::process::Command;
    let mut result = Vec::new();
    if let Ok(output) = Command::new("route").args(["-n", "get", "default"]).output() {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if let Some(gw) = line.trim().strip_prefix("gateway:")
                && let Ok(ip) = gw.trim().parse::<Ipv4Addr>()
                && ip.is_private()
                && !ip.is_link_local()
                && !result.contains(&ip)
            {
                result.push(ip);
            }
        }
    }
    for w in wired() {
        if w.phone.is_private() && !w.phone.is_link_local() && !result.contains(&w.phone) {
            result.push(w.phone);
        }
    }
    result
}

#[cfg(target_os = "macos")]
pub fn invite_ips() -> Vec<Ipv4Addr> {
    let Ok(addresses) = local_ip_address::list_afinet_netifas() else {
        return Vec::new();
    };
    let wired_locals: Vec<Ipv4Addr> = wired().into_iter().map(|w| w.local).collect();
    let candidates = addresses
        .into_iter()
        .filter_map(|(name, addr)| match addr {
            std::net::IpAddr::V4(ip) if ip.is_private() && !ip.is_link_local() => Some((
                ip,
                wired_locals.contains(&ip) || name.starts_with("en"),
                is_virtual_adapter(&name),
            )),
            _ => None,
        })
        .collect();
    prioritize_invite_ips(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_ignores_empty_ipv4_and_prunes_stale_addresses() {
        let discovered = Discovered::default();
        let device = Device {
            name: "VoxTether · Pixel 8".into(),
            address: "192.168.1.24:41873".into(),
            usb: false,
            service: Some("svc-1".into()),
            paired: false,
            peer_id: None,
        };
        apply_resolved(&discovered, "svc._voxtether._tcp.local.", vec![device]);
        assert_eq!(list(&discovered, &[]).len(), 1);

        // An IPv6-only resolve with no IPv4 addresses must not erase the valid IPv4 entry.
        apply_resolved(&discovered, "svc._voxtether._tcp.local.", Vec::new());
        assert_eq!(list(&discovered, &[]).len(), 1);

        // Removing the stale IPv4 address clears the empty service bucket.
        remove_address(&discovered, "192.168.1.24:41873");
        assert!(list(&discovered, &[]).is_empty());
        assert!(discovered.lock().unwrap().is_empty());
    }

    #[test]
    fn prioritize_invite_ips_puts_real_gateway_adapters_before_virtual_ones() {
        let ips = prioritize_invite_ips(vec![
            ("172.25.16.1".parse().unwrap(), false, true),
            ("192.168.56.1".parse().unwrap(), false, true),
            ("192.168.43.100".parse().unwrap(), true, false),
            ("192.168.42.10".parse().unwrap(), true, false),
        ]);
        assert_eq!(
            ips,
            vec![
                "192.168.43.100".parse::<Ipv4Addr>().unwrap(),
                "192.168.42.10".parse::<Ipv4Addr>().unwrap(),
                "192.168.56.1".parse::<Ipv4Addr>().unwrap(),
                "172.25.16.1".parse::<Ipv4Addr>().unwrap(),
            ]
        );
        assert!(is_usb_tether_adapter("UsbNcm Host Device"));
    }
}
