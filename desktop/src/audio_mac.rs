use super::Endpoint;
use crate::protocol::Format;
use anyhow::{Result, ensure};
use std::{
    ffi::{c_char, c_void},
    ptr,
    sync::Mutex,
};

type Reference = *const c_void;
type Queue = *mut c_void;
const UTF8: u32 = 0x0800_0100;
const fn code(text: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*text)
}

#[repr(C)]
struct Property {
    selector: u32,
    scope: u32,
    element: u32,
}
#[repr(C)]
struct Description {
    rate: f64,
    id: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}
#[repr(C)]
struct Buffer {
    capacity: u32,
    data: *mut c_void,
    size: u32,
    user: *mut c_void,
    packet_capacity: u32,
    packets: *mut c_void,
    packet_count: u32,
}
type BufferRef = *mut Buffer;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        id: u32,
        address: *const Property,
        qualifier_size: u32,
        qualifier: Reference,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        id: u32,
        address: *const Property,
        qualifier_size: u32,
        qualifier: Reference,
        size: *mut u32,
        value: *mut c_void,
    ) -> i32;
}
#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(
        format: *const Description,
        callback: unsafe extern "C" fn(*mut c_void, Queue, BufferRef),
        context: *mut c_void,
        loop_ref: Reference,
        mode: Reference,
        flags: u32,
        queue: *mut Queue,
    ) -> i32;
    fn AudioQueueSetProperty(queue: Queue, property: u32, value: Reference, size: u32) -> i32;
    fn AudioQueueAllocateBuffer(queue: Queue, bytes: u32, buffer: *mut BufferRef) -> i32;
    fn AudioQueueEnqueueBuffer(
        queue: Queue,
        buffer: BufferRef,
        count: u32,
        packets: Reference,
    ) -> i32;
    fn AudioQueueStart(queue: Queue, time: Reference) -> i32;
    fn AudioQueueDispose(queue: Queue, immediate: bool) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringGetCString(
        value: Reference,
        output: *mut c_char,
        size: isize,
        encoding: u32,
    ) -> bool;
    fn CFStringCreateWithBytes(
        allocator: Reference,
        bytes: *const u8,
        count: isize,
        encoding: u32,
        external: bool,
    ) -> Reference;
    fn CFRelease(value: Reference);
}

fn check(status: i32, what: &str) -> Result<()> {
    ensure!(status == 0, "{what} failed (Core Audio status {status})");
    Ok(())
}
fn property(selector: &[u8; 4]) -> Property {
    Property {
        selector: code(selector),
        scope: code(b"glob"),
        element: 0,
    }
}

fn get<T: Copy>(device: u32, selector: &[u8; 4], default: T) -> Result<T> {
    let mut value = default;
    let mut size = size_of::<T>() as u32;
    check(
        unsafe {
            AudioObjectGetPropertyData(
                device,
                &property(selector),
                0,
                ptr::null(),
                &mut size,
                (&mut value as *mut T).cast(),
            )
        },
        "Read Core Audio device properties",
    )?;
    Ok(value)
}

fn string(device: u32, selector: &[u8; 4]) -> Result<String> {
    let value: Reference = get(device, selector, ptr::null())?;
    ensure!(!value.is_null(), "Empty Core Audio device identity");
    let mut buffer = [0i8; 768];
    let ok = unsafe { CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) };
    unsafe {
        CFRelease(value);
    }
    ensure!(ok, "Could not read Core Audio device name");
    Ok(unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .into_owned())
}

fn devices() -> Result<Vec<(u32, Endpoint)>> {
    let selector = property(b"dev#");
    let mut size = 0u32;
    check(
        unsafe { AudioObjectGetPropertyDataSize(1, &selector, 0, ptr::null(), &mut size) },
        "List Core Audio devices",
    )?;
    let mut list = vec![0u32; size as usize / size_of::<u32>()];
    check(
        unsafe {
            AudioObjectGetPropertyData(
                1,
                &selector,
                0,
                ptr::null(),
                &mut size,
                list.as_mut_ptr().cast(),
            )
        },
        "List Core Audio devices",
    )?;
    let mut result = Vec::new();
    for id in list {
        let Ok(name) = string(id, b"lnam") else {
            continue;
        };
        if name.to_ascii_lowercase().contains("blackhole") {
            result.push((
                id,
                Endpoint {
                    id: string(id, b"uid ")?,
                    name,
                },
            ));
        }
    }
    Ok(result)
}

pub fn endpoints() -> Result<Vec<Endpoint>> {
    Ok(devices()?
        .into_iter()
        .map(|(_, endpoint)| endpoint)
        .collect())
}
pub fn default_capture_name() -> &'static str {
    "BlackHole 2ch"
}
pub fn setup() -> Result<()> {
    open::that("https://github.com/ExistentialAudio/BlackHole#installation-instructions")?;
    Ok(())
}

struct FreeBuffers(Mutex<Vec<BufferRef>>);
pub struct Output {
    queue: Queue,
    buffers: Box<FreeBuffers>,
    rate: u32,
    started: bool,
}

unsafe extern "C" fn recycle(data: *mut c_void, _: Queue, buffer: BufferRef) {
    let free = unsafe { &*data.cast::<FreeBuffers>() };
    if let Ok(mut buffers) = free.0.lock() {
        buffers.push(buffer);
    }
}

impl Output {
    pub fn open(endpoint: &Endpoint, _: &Format) -> Result<Self> {
        let (id, _) = devices()?
            .into_iter()
            .find(|(_, candidate)| candidate.id == endpoint.id)
            .ok_or_else(|| anyhow::anyhow!("The selected BlackHole device is unavailable"))?;
        let rate = get(id, b"nsrt", 48000.0f64)? as u32;
        let description = Description {
            rate: rate as f64,
            id: code(b"lpcm"),
            flags: 1 | 8,
            bytes_per_packet: 8,
            frames_per_packet: 1,
            bytes_per_frame: 8,
            channels: 2,
            bits: 32,
            reserved: 0,
        };
        let mut buffers = Box::new(FreeBuffers(Mutex::new(Vec::new())));
        let mut queue = ptr::null_mut();
        check(
            unsafe {
                AudioQueueNewOutput(
                    &description,
                    recycle,
                    (&mut *buffers as *mut FreeBuffers).cast(),
                    ptr::null(),
                    ptr::null(),
                    0,
                    &mut queue,
                )
            },
            "Create BlackHole output",
        )?;
        let output = Self {
            queue,
            buffers,
            rate,
            started: false,
        };
        let uid = unsafe {
            CFStringCreateWithBytes(
                ptr::null(),
                endpoint.id.as_ptr(),
                endpoint.id.len() as isize,
                UTF8,
                false,
            )
        };
        ensure!(!uid.is_null(), "Invalid BlackHole device identity");
        let result = unsafe {
            AudioQueueSetProperty(
                queue,
                code(b"aqcd"),
                (&uid as *const Reference).cast(),
                size_of::<Reference>() as u32,
            )
        };
        unsafe {
            CFRelease(uid);
        }
        check(result, "Select BlackHole playback endpoint")?;
        for _ in 0..3 {
            let mut buffer = ptr::null_mut();
            check(
                unsafe { AudioQueueAllocateBuffer(queue, (rate / 100) * 8, &mut buffer) },
                "Allocate playback buffer",
            )?;
            output.buffers.0.lock().unwrap().push(buffer);
        }
        Ok(output)
    }
    pub fn format(&self) -> (u32, u16, String) {
        (
            self.rate,
            2,
            format!("{} Hz · 32-bit float · 2 ch", self.rate),
        )
    }
    pub fn available(&self) -> Result<usize> {
        Ok(if self.buffers.0.lock().unwrap().is_empty() {
            0
        } else {
            self.rate as usize / 100
        })
    }
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let Some(buffer) = self.buffers.0.lock().unwrap().pop() else {
            return Ok(());
        };
        unsafe {
            let bytes = (samples.len() * size_of::<f32>()) as u32;
            ensure!(
                bytes <= (*buffer).capacity,
                "BlackHole playback buffer is too small"
            );
            ptr::copy_nonoverlapping(samples.as_ptr(), (*buffer).data.cast(), samples.len());
            (*buffer).size = bytes;
            check(
                AudioQueueEnqueueBuffer(self.queue, buffer, 0, ptr::null()),
                "Enqueue BlackHole audio",
            )?;
            if !self.started && self.buffers.0.lock().unwrap().len() <= 1 {
                check(
                    AudioQueueStart(self.queue, ptr::null()),
                    "Start BlackHole audio",
                )?;
                self.started = true;
            }
        }
        Ok(())
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            AudioQueueDispose(self.queue, true);
        }
    }
}
