//! Android Open Accessory bulk transfers on macOS. TLS still terminates on the phone.
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{c_int, c_void},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

type Opaque = *mut c_void;
const ACCESSORY: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
    Ipv4Addr::LOCALHOST,
    crate::protocol::PORT,
));
pub const ADDRESS: SocketAddr = ACCESSORY;

#[repr(C)]
struct DeviceDesc {
    length: u8,
    kind: u8,
    usb: u16,
    class: u8,
    sub: u8,
    protocol: u8,
    packet: u8,
    vendor: u16,
    product: u16,
    device: u16,
    manufacturer: u8,
    name: u8,
    serial: u8,
    configurations: u8,
}

#[repr(C)]
struct Config {
    length: u8,
    kind: u8,
    total: u16,
    interfaces: u8,
    configuration: u8,
    string: u8,
    attributes: u8,
    power: u8,
    interface: *const Interface,
    extra: *const u8,
    extra_length: c_int,
}
#[repr(C)]
struct Interface {
    alternatives: *const InterfaceDesc,
    count: c_int,
}
#[repr(C)]
struct InterfaceDesc {
    length: u8,
    kind: u8,
    number: u8,
    alternate: u8,
    endpoints: u8,
    class: u8,
    subclass: u8,
    protocol: u8,
    string: u8,
    endpoint: *const EndpointDesc,
    extra: *const u8,
    extra_length: c_int,
}
#[repr(C)]
struct EndpointDesc {
    length: u8,
    kind: u8,
    address: u8,
    attributes: u8,
    packet_size: u16,
    interval: u8,
    refresh: u8,
    synch: u8,
    extra: *const u8,
    extra_length: c_int,
}
type Bulk = unsafe extern "C" fn(Opaque, u8, *mut u8, c_int, *mut c_int, u32) -> c_int;
type Control = unsafe extern "C" fn(Opaque, u8, u8, u16, u16, *mut u8, u16, u32) -> c_int;

struct Usb {
    _library: libloading::Library,
    context: usize,
    list: unsafe extern "C" fn(Opaque, *mut *mut Opaque) -> isize,
    free_list: unsafe extern "C" fn(*mut Opaque, c_int),
    descriptor: unsafe extern "C" fn(Opaque, *mut DeviceDesc) -> c_int,
    config: unsafe extern "C" fn(Opaque, *mut *const Config) -> c_int,
    free_config: unsafe extern "C" fn(*const Config),
    open: unsafe extern "C" fn(Opaque, *mut Opaque) -> c_int,
    close: unsafe extern "C" fn(Opaque),
    claim: unsafe extern "C" fn(Opaque, c_int) -> c_int,
    release: unsafe extern "C" fn(Opaque, c_int) -> c_int,
    send: Bulk,
    control: Control,
    exit: unsafe extern "C" fn(Opaque),
}

impl Usb {
    fn open_library() -> Result<Self> {
        let packaged = std::env::current_exe().ok().and_then(|path| {
            path.parent()?
                .parent()
                .map(|bundle| bundle.join("Resources/libusb-1.0.0.dylib"))
        });
        let library = packaged
            .into_iter()
            .chain([
                "/opt/homebrew/lib/libusb-1.0.0.dylib".into(),
                "/usr/local/lib/libusb-1.0.0.dylib".into(),
            ])
            .find_map(|path| unsafe { libloading::Library::new(path).ok() })
            .context("VoxTether's USB accessory helper is unavailable")?;
        unsafe {
            let initialize: unsafe extern "C" fn(*mut Opaque) -> c_int =
                *library.get(b"libusb_init")?;
            let mut result = Self {
                context: 0,
                list: *library.get(b"libusb_get_device_list")?,
                free_list: *library.get(b"libusb_free_device_list")?,
                descriptor: *library.get(b"libusb_get_device_descriptor")?,
                config: *library.get(b"libusb_get_active_config_descriptor")?,
                free_config: *library.get(b"libusb_free_config_descriptor")?,
                open: *library.get(b"libusb_open")?,
                close: *library.get(b"libusb_close")?,
                claim: *library.get(b"libusb_claim_interface")?,
                release: *library.get(b"libusb_release_interface")?,
                send: *library.get(b"libusb_bulk_transfer")?,
                control: *library.get(b"libusb_control_transfer")?,
                exit: *library.get(b"libusb_exit")?,
                _library: library,
            };
            let mut context = ptr::null_mut();
            check(initialize(&mut context), "Initialize USB access")?;
            result.context = context as usize;
            Ok(result)
        }
    }

    fn list(&self, mut inspect: impl FnMut(Opaque, DeviceDesc) -> Result<bool>) -> Result<bool> {
        unsafe {
            let mut devices = ptr::null_mut();
            let count = (self.list)(self.context as _, &mut devices);
            ensure!(count >= 0, "Could not enumerate USB devices ({count})");
            let result = (|| {
                if count == 0 {
                    return Ok(false);
                }
                for &device in std::slice::from_raw_parts(devices, count as usize) {
                    let mut description = std::mem::zeroed();
                    if (self.descriptor)(device, &mut description) == 0
                        && inspect(device, description)?
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            })();
            (self.free_list)(devices, 1);
            result
        }
    }

    fn endpoints(&self, device: Opaque) -> Result<(c_int, u8, u8)> {
        unsafe {
            let mut config = ptr::null();
            check(
                (self.config)(device, &mut config),
                "Read Android USB endpoints",
            )?;
            let result = (|| {
                let config = config.as_ref().context("No Android USB configuration")?;
                ensure!(
                    config.interfaces != 0 && !config.interface.is_null(),
                    "No Android USB accessory interface"
                );
                let interface = config
                    .interface
                    .as_ref()
                    .context("Invalid Android USB interface")?;
                ensure!(
                    interface.count > 0 && !interface.alternatives.is_null(),
                    "No Android USB interface descriptor"
                );
                let description = &*interface.alternatives;
                ensure!(
                    description.endpoints != 0 && !description.endpoint.is_null(),
                    "No Android USB bulk endpoints"
                );
                let endpoints = std::slice::from_raw_parts(
                    description.endpoint,
                    description.endpoints as usize,
                );
                let find = |incoming| {
                    endpoints
                        .iter()
                        .find(|endpoint| {
                            endpoint.attributes & 3 == 2
                                && (endpoint.address & 0x80 != 0) == incoming
                        })
                        .map(|endpoint| endpoint.address)
                };
                Ok((
                    description.number as c_int,
                    find(true).context("No USB input endpoint")?,
                    find(false).context("No USB output endpoint")?,
                ))
            })();
            (self.free_config)(config);
            result
        }
    }
}

impl Drop for Usb {
    fn drop(&mut self) {
        if self.context != 0 {
            unsafe {
                (self.exit)(self.context as _);
            }
        }
    }
}

fn check(status: c_int, activity: &str) -> Result<()> {
    ensure!(status >= 0, "{activity} failed (libusb status {status})");
    Ok(())
}
fn accessory(description: &DeviceDesc) -> bool {
    description.vendor == 0x18d1 && matches!(description.product, 0x2d00 | 0x2d01)
}

pub fn available() -> bool {
    Usb::open_library()
        .and_then(|usb| usb.list(|_, descriptor| Ok(accessory(&descriptor))))
        .unwrap_or(false)
}

pub fn prepare() -> Result<()> {
    let usb = Usb::open_library()?;
    let found = usb.list(|device, descriptor| {
        if accessory(&descriptor) {
            return Ok(true);
        }
        const ANDROID: &[u16] = &[
            0x18d1, 0x04e8, 0x2717, 0x22b8, 0x2a70, 0x22d9, 0x0e8d, 0x12d1, 0x1004, 0x0bb4, 0x2d95,
            0x17ef, 0x054c, 0x1bbb, 0x0489, 0x05c6,
        ];
        if !ANDROID.contains(&descriptor.vendor) {
            return Ok(false);
        }
        unsafe {
            let mut handle = ptr::null_mut();
            if (usb.open)(device, &mut handle) < 0 {
                return Ok(false);
            }
            let result = (|| {
                let mut version = [0u8; 2];
                if (usb.control)(handle, 0xc0, 51, 0, 0, version.as_mut_ptr(), 2, 750) != 2
                    || u16::from_le_bytes(version) == 0
                {
                    return Ok(false);
                }
                for (index, text) in [
                    c"ASDK",
                    c"VoxTether",
                    c"VoxTether Microphone",
                    c"1",
                    c"",
                    c"voxtether",
                ]
                .iter()
                .enumerate()
                {
                    let mut text = text.to_bytes_with_nul().to_vec();
                    let sent = (usb.control)(
                        handle,
                        0x40,
                        52,
                        0,
                        index as u16,
                        text.as_mut_ptr(),
                        text.len() as u16,
                        1200,
                    );
                    ensure!(
                        sent == text.len() as c_int,
                        "Android refused the accessory identity"
                    );
                }
                check(
                    (usb.control)(handle, 0x40, 53, 0, 0, ptr::null_mut(), 0, 1200),
                    "Start Android accessory mode",
                )?;
                Ok(true)
            })();
            (usb.close)(handle);
            result
        }
    })?;
    ensure!(
        found,
        "Connect a supported Android phone with a data cable and unlock the phone."
    );
    Ok(())
}

struct Device {
    usb: Usb,
    handle: usize,
    interface: c_int,
    incoming: u8,
    outgoing: u8,
}
impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            (self.usb.release)(self.handle as _, self.interface);
            (self.usb.close)(self.handle as _);
        }
    }
}

pub struct Relay {
    pub address: SocketAddr,
    done: Arc<AtomicBool>,
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

pub fn relay() -> Result<Relay> {
    let usb = Usb::open_library()?;
    let mut selection = None;
    usb.list(|device, descriptor| {
        if !accessory(&descriptor) {
            return Ok(false);
        }
        let (interface, incoming, outgoing) = usb.endpoints(device)?;
        let mut handle = ptr::null_mut();
        unsafe {
            check((usb.open)(device, &mut handle), "Open Android accessory")?;
            if let Err(error) = check((usb.claim)(handle, interface), "Claim Android accessory") {
                (usb.close)(handle);
                return Err(error);
            }
        }
        selection = Some((handle as usize, interface, incoming, outgoing));
        Ok(true)
    })?;
    let Some((handle, interface, incoming, outgoing)) = selection else {
        bail!("Android accessory disconnected");
    };
    let device = Arc::new(Device {
        usb,
        handle,
        interface,
        incoming,
        outgoing,
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let done = Arc::new(AtomicBool::new(false));
    let active = Arc::clone(&done);
    thread::spawn(move || {
        while !active.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((socket, _)) => {
                    let _ = pipe(socket, device, Arc::clone(&active));
                    active.store(true, Ordering::Release);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(10))
                }
                Err(_) => break,
            }
        }
    });
    Ok(Relay { address, done })
}

fn pipe(mut input: std::net::TcpStream, usb: Arc<Device>, done: Arc<AtomicBool>) -> Result<()> {
    let mut output = input.try_clone()?;
    input.set_nodelay(true)?;
    input.set_read_timeout(Some(std::time::Duration::from_millis(200)))?;
    output.set_write_timeout(Some(std::time::Duration::from_secs(2)))?;
    let reader_usb = usb.clone();
    let reader_done = Arc::clone(&done);
    let reader = thread::spawn(move || {
        let mut data = [0u8; 16384];
        while !reader_done.load(Ordering::Acquire) {
            let mut read = 0;
            let status = unsafe {
                (reader_usb.usb.send)(
                    reader_usb.handle as _,
                    reader_usb.incoming,
                    data.as_mut_ptr(),
                    data.len() as c_int,
                    &mut read,
                    250,
                )
            };
            if status != 0 && status != -7 {
                break;
            }
            if read > 0 && output.write_all(&data[..read as usize]).is_err() {
                break;
            }
        }
        reader_done.store(true, Ordering::Release);
        let _ = output.shutdown(std::net::Shutdown::Both);
    });
    let mut data = [0u8; 16384];
    while !done.load(Ordering::Acquire) {
        match input.read(&mut data) {
            Ok(0) => break,
            Ok(count) => {
                let mut wrote = 0;
                let status = unsafe {
                    (usb.usb.send)(
                        usb.handle as _,
                        usb.outgoing,
                        data.as_mut_ptr(),
                        count as c_int,
                        &mut wrote,
                        1500,
                    )
                };
                if status != 0 || wrote as usize != count {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
    done.store(true, Ordering::Release);
    let _ = reader.join();
    Ok(())
}
