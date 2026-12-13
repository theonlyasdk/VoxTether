use crate::{protocol, session::App};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    process::Command,
    time::{Duration, Instant},
};

// This stable identifier is never dialed. Each USB session owns a new ADB port.
pub const USB: &str = "127.0.0.1:41874";

pub struct Invite {
    socket: UdpSocket,
    key: LessSafeKey,
    created: Instant,
    pixels: String,
}

impl Invite {
    fn new() -> Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_nonblocking(true)?;
        let mut ips: Vec<String> = crate::discovery::invite_ips()
            .into_iter()
            .map(|ip| ip.to_string())
            .collect();
        ensure!(!ips.is_empty(), "Join a local network to pair by QR.");
        ips.truncate(6);
        let mut raw = [0; 32];
        getrandom::fill(&mut raw).map_err(|_| anyhow::anyhow!("No system randomness"))?;
        let payload = format!(
            "VT1:{}:{}:{}",
            URL_SAFE_NO_PAD.encode(raw),
            socket.local_addr()?.port(),
            ips.join(",")
        );
        let qr = qrcode::QrCode::new(payload)?;
        let pixels = qr
            .into_colors()
            .iter()
            .map(|color| {
                if *color == qrcode::Color::Dark {
                    '1'
                } else {
                    '0'
                }
            })
            .collect();
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &raw).unwrap());
        Ok(Self {
            socket,
            key,
            created: Instant::now(),
            pixels,
        })
    }

    fn receive(&self) -> Option<(String, String)> {
        let mut packet = [0; 77];
        for _ in 0..32 {
            let (size, sender) = self.socket.recv_from(&mut packet).ok()?;
            if size != 76 || !matches!(sender.ip(), IpAddr::V4(ip) if ip.is_private()) {
                continue;
            }
            if let Some(code) = decode_reply(&self.key, &mut packet[..size]) {
                return Some((
                    SocketAddr::new(sender.ip(), protocol::PORT).to_string(),
                    code,
                ));
            }
        }
        None
    }
}

fn decode_reply(key: &LessSafeKey, packet: &mut [u8]) -> Option<String> {
    // 12-byte GCM nonce, 48-byte phone code, 16-byte authentication tag.
    if packet.len() != 76 {
        return None;
    }
    let nonce = Nonce::assume_unique_for_key(packet[..12].try_into().ok()?);
    let code = key
        .open_in_place(nonce, Aad::empty(), &mut packet[12..])
        .ok()?;
    Some(URL_SAFE_NO_PAD.encode(code))
}

pub fn wifi(app: &App) -> Result<String> {
    let mut slot = app.0.invite.lock().unwrap();
    if slot
        .as_ref()
        .is_none_or(|i| i.created.elapsed() >= Duration::from_secs(120))
    {
        *slot = Some(Invite::new()?);
    }
    let invite = slot.as_ref().unwrap();
    if let Some((address, code)) = invite.receive() {
        *slot = None;
        drop(slot);
        app.launch_link(address, "Android phone".into(), false, Some(code), None, None)?;
        return Ok(String::new());
    }
    Ok(invite.pixels.clone())
}

fn adb_executable() -> std::path::PathBuf {
    ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(std::env::var_os)
        .chain(std::env::var_os("LOCALAPPDATA").map(|p| {
            std::path::PathBuf::from(p)
                .join("Android/Sdk")
                .into_os_string()
        }))
        .map(|p| {
            std::path::PathBuf::from(p)
                .join("platform-tools")
                .join(if cfg!(windows) { "adb.exe" } else { "adb" })
        })
        .find(|p| p.is_file())
        .unwrap_or_else(|| "adb".into())
}

fn run_adb(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut command = Command::new(adb_executable());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    // -d selects exactly one physical USB transport and excludes wireless ADB.
    command.arg("-d").args(args).output()
}

fn adb(args: &[&str]) -> Result<String> {
    let output = run_adb(args).context("Install Android platform-tools to use USB debugging.")?;
    ensure!(
        output.status.success(),
        "Connect one phone and authorize USB debugging."
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

pub enum UsbPoll {
    Pair { address: String, code: String },
    Status(String),
}

pub fn probe_usb(auto_usb: bool, has_wired: bool) -> UsbPoll {
    if auto_usb && let Ok((address, code)) = probe() {
        return UsbPoll::Pair { address, code };
    }
    #[cfg(target_os = "macos")]
    if crate::accessory_mac::available() {
        return UsbPoll::Status("USB accessory ready".into());
    }
    if has_wired {
        return UsbPoll::Status("USB cable detected via Tethering".into());
    }
    if !auto_usb {
        return UsbPoll::Status("Select USB again to resume automatic pairing.".into());
    }
    match run_adb(&["get-state"]) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => UsbPoll::Status(
            "Waiting for USB · Enable USB tethering on your phone (or install ADB for USB debugging)."
                .into(),
        ),
        Ok(output)
            if output.status.success()
                && String::from_utf8_lossy(&output.stdout).trim() == "device" =>
        {
            UsbPoll::Status("USB debugging ready · Start USB hosting on your phone.".into())
        }
        _ => UsbPoll::Status(
            "Waiting for USB · Authorize USB debugging or enable USB tethering.".into(),
        ),
    }
}

pub fn adb_missing(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    })
}

pub fn probe() -> Result<(String, String)> {
    adb(&["shell", "pidof", "com.asdk.voxtether"])?;
    let result = adb(&[
        "shell",
        "content",
        "query",
        "--uri",
        "content://com.asdk.voxtether.usb/pair",
    ])?;
    parse_usb(&result)
}

fn parse_usb(result: &str) -> Result<(String, String)> {
    if let Some(code) = result.strip_prefix("Row: 0 code=") {
        protocol::pairing_code(code)?;
        return Ok((USB.to_owned(), code.to_owned()));
    }
    let (_, row) = result
        .split_once("address=")
        .context("Start USB hosting in VoxTether on your phone.")?;
    let (address, code) = row
        .split_once(", code=")
        .context("Update VoxTether on your phone.")?;
    protocol::pairing_code(code)?;
    let address = if address == "adb" {
        USB.to_owned()
    } else {
        let endpoint = protocol::parse_address(address)?;
        ensure!(
            endpoint.port() == protocol::PORT && !endpoint.ip().is_loopback(),
            "Invalid tether address"
        );
        endpoint.to_string()
    };
    Ok((address, code.to_owned()))
}

pub struct Forward(pub SocketAddr);

impl Forward {
    pub fn open() -> Result<Self> {
        let port: u16 = adb(&["forward", "tcp:0", &format!("tcp:{}", protocol::PORT)])?.parse()?;
        Ok(Self((Ipv4Addr::LOCALHOST, port).into()))
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        let port = self.0.port();
        std::thread::spawn(move || {
            let _ = adb(&["forward", "--remove", &format!("tcp:{port}")]);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_requires_a_complete_code_and_a_valid_transport() {
        let code = URL_SAFE_NO_PAD.encode([9; 48]);
        let row = |address| format!("Row: 0 address={address}, code={code}");
        assert_eq!(parse_usb(&row("adb")).unwrap().0, USB);
        assert_eq!(
            parse_usb(&row("192.168.1.2:41873")).unwrap().0,
            "192.168.1.2:41873"
        );
        assert!(parse_usb(&row("127.0.0.1:41873")).is_err());
        assert!(parse_usb("No result found.").is_err());
        assert!(parse_usb("Row: 0 address=adb, code=abc").is_err());
    }

    #[test]
    fn qr_response_rejects_modified_packets() {
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[9; 32]).unwrap());
        let mut data = vec![7; 48];
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key([1; 12]),
            Aad::empty(),
            &mut data,
        )
        .unwrap();
        let mut packet = vec![1; 12];
        packet.extend_from_slice(&data);
        let mut altered = packet.clone();
        altered[14] ^= 1;
        assert!(decode_reply(&key, &mut altered).is_none());
        assert!(decode_reply(&key, &mut packet[..75]).is_none());
        let code = decode_reply(&key, &mut packet).unwrap();
        let (pin, proof) = protocol::pairing_code(&code).unwrap();
        assert_eq!(pin, [7; 32]);
        assert_eq!(proof, URL_SAFE_NO_PAD.encode([7; 16]));
    }

    #[test]
    fn usb_tethering_silences_adb_errors() {
        let UsbPoll::Status(status) = probe_usb(false, true) else {
            panic!("expected USB tethering status");
        };
        assert_eq!(status, "USB cable detected via Tethering");
    }
}
