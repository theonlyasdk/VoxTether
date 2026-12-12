use crate::protocol::{PORT, SERVICE};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::Serialize;
use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    thread,
};

#[derive(Clone, Serialize)]
pub struct Device {
    pub name: String,
    pub address: String,
    pub usb: bool,
}

#[derive(Clone, Copy)]
pub struct Wired {
    pub local: Ipv4Addr,
    pub phone: Ipv4Addr,
}

pub type Discovered = Arc<Mutex<HashMap<String, Vec<Device>>>>;

pub fn browse() -> Discovered {
    let discovered = Discovered::default();
    let shared = discovered.clone();
    thread::spawn(move || {
        let Ok(daemon) = ServiceDaemon::new() else {
            return;
        };
        let Ok(events) = daemon.browse(SERVICE) else {
            return;
        };
        while let Ok(event) = events.recv() {
            match event {
                ServiceEvent::ServiceResolved(info) => {
                    let name = info
                        .get_fullname()
                        .strip_suffix(SERVICE)
                        .unwrap_or(info.get_fullname())
                        .trim_end_matches('.')
                        .to_owned();
                    let devices = info
                        .get_addresses_v4()
                        .into_iter()
                        .map(|ip| Device {
                            name: name.clone(),
                            address: SocketAddr::from((ip, info.get_port())).to_string(),
                            usb: false,
                        })
                        .collect();
                    shared
                        .lock()
                        .unwrap()
                        .insert(info.get_fullname().to_owned(), devices);
                }
                ServiceEvent::ServiceRemoved(_, name) => {
                    shared.lock().unwrap().remove(&name);
                }
                _ => {}
            }
        }
        let _ = daemon.shutdown();
    });
    discovered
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
    }));
    #[cfg(target_os = "macos")]
    if crate::accessory_mac::available() {
        devices.push(Device {
            name: "USB accessory".into(),
            address: crate::accessory_mac::ADDRESS.to_string(),
            usb: true,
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

#[cfg(target_os = "windows")]
pub fn wired() -> Vec<Wired> {
    use windows::Win32::{
        NetworkManagement::IpHelper::{
            GAA_FLAG_INCLUDE_GATEWAYS, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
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
        let description = unsafe { adapter.Description.to_string() }
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ![
            "rndis",
            "ndis based internet sharing",
            "usb ncm",
            "usb tether",
            "remote ndis",
            "cdc ncm",
            "usb ethernet",
        ]
        .iter()
        .any(|term| description.contains(term))
        {
            continue;
        }
        let Some(local) = (unsafe { adapter.FirstUnicastAddress.as_ref() })
            .and_then(|entry| ip(entry.Address.lpSockaddr))
        else {
            continue;
        };
        let Some(phone) = (unsafe { adapter.FirstGatewayAddress.as_ref() })
            .and_then(|entry| ip(entry.Address.lpSockaddr))
        else {
            continue;
        };
        if !local.is_link_local() {
            result.push(Wired { local, phone });
        }
    }
    result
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
