use crate::{audio::Mode, session::App};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Hotkeys {
    pub mute: String,
    pub talk: String,
    pub marker: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            mute: "F8".into(),
            talk: "F9".into(),
            marker: "F10".into(),
        }
    }
}
impl Hotkeys {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [&self.mute, &self.talk, &self.marker]
                .iter()
                .all(|key| key_index(key).is_some())
                && self.mute != self.talk
                && self.mute != self.marker
                && self.talk != self.marker,
            "Choose three different function keys"
        );
        Ok(())
    }
}

fn key_index(key: &str) -> Option<usize> {
    let number = key.strip_prefix('F')?.parse::<usize>().ok()?;
    (1..=12).contains(&number).then(|| number - 1)
}

static PROBLEM: OnceLock<Arc<Mutex<String>>> = OnceLock::new();
fn issue() -> &'static Arc<Mutex<String>> {
    PROBLEM.get_or_init(Arc::default)
}
pub fn limitation() -> String {
    issue().lock().unwrap().clone()
}

pub fn start(app: App) {
    thread::spawn(move || {
        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let message = match crate::wayland::run(&app) {
                Ok(()) => "The Wayland shortcut session has closed.".into(),
                Err(error) => format!("Wayland global shortcuts are unavailable: {error:#}"),
            };
            *app.0.ptt_held.lock().unwrap() = false;
            *issue().lock().unwrap() = message;
            return;
        }
        while !app.0.shutdown.load(std::sync::atomic::Ordering::Acquire) {
            if let Err(error) = poll(&app) {
                *app.0.ptt_held.lock().unwrap() = false;
                *issue().lock().unwrap() = error.to_string();
                thread::sleep(Duration::from_secs(3));
            } else {
                break;
            }
        }
    });
}

pub(crate) fn action(app: &App, index: usize, pressed: bool) {
    match (index, pressed) {
        (0, true) => app.toggle_mute(),
        (1, down) => *app.0.ptt_held.lock().unwrap() = down,
        (2, true) => {
            let _ = app.mark("Marker".into());
        }
        _ => {}
    }
}

fn poll(app: &App) -> Result<()> {
    let keyboard = Keyboard::new()?;
    issue().lock().unwrap().clear();
    let mut old = [false; 3];
    let mut previous = Hotkeys::default();
    while !app.0.shutdown.load(std::sync::atomic::Ordering::Acquire) {
        let prefs = app.0.prefs.lock().unwrap();
        let keys = prefs.hotkeys.clone();
        let enabled = matches!(prefs.audio.mode, Mode::PushToTalk | Mode::PushToMute);
        drop(prefs);
        if keys != previous {
            old = [false; 3];
            action(app, 1, false);
            previous = keys.clone();
        }
        for (index, key) in [&keys.mute, &keys.talk, &keys.marker]
            .into_iter()
            .enumerate()
        {
            let down =
                (index != 1 || enabled) && key_index(key).is_some_and(|key| keyboard.down(key));
            if down != old[index] {
                action(app, index, down);
                old[index] = down;
            }
        }
        thread::sleep(Duration::from_millis(12));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
struct Keyboard;
#[cfg(target_os = "windows")]
impl Keyboard {
    fn new() -> Result<Self> {
        Ok(Self)
    }
    fn down(&self, index: usize) -> bool {
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x70 + index as i32) < 0
        }
    }
}

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
}
#[cfg(target_os = "macos")]
struct Keyboard;
#[cfg(target_os = "macos")]
impl Keyboard {
    fn new() -> Result<Self> {
        ensure!(
            unsafe { CGPreflightListenEventAccess() },
            "Allow VoxTether in Privacy & Security → Input Monitoring for global shortcuts."
        );
        Ok(Self)
    }
    fn down(&self, index: usize) -> bool {
        const CODES: [u16; 12] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111];
        unsafe { CGPreflightListenEventAccess() && CGEventSourceKeyState(1, CODES[index]) }
    }
}

#[cfg(target_os = "linux")]
struct Keyboard {
    _lib: libloading::Library,
    display: *mut std::ffi::c_void,
    lookup: unsafe extern "C" fn(*mut std::ffi::c_void, usize) -> u8,
    query: unsafe extern "C" fn(*mut std::ffi::c_void, *mut i8) -> i32,
    close: unsafe extern "C" fn(*mut std::ffi::c_void) -> i32,
}
#[cfg(target_os = "linux")]
impl Keyboard {
    fn new() -> Result<Self> {
        unsafe {
            let lib = libloading::Library::new("libX11.so.6")?;
            let open: unsafe extern "C" fn(*const i8) -> *mut std::ffi::c_void =
                *lib.get(b"XOpenDisplay")?;
            let lookup = *lib.get(b"XKeysymToKeycode")?;
            let query = *lib.get(b"XQueryKeymap")?;
            let close = *lib.get(b"XCloseDisplay")?;
            let display = open(std::ptr::null());
            ensure!(
                !display.is_null(),
                "X11 global shortcuts require an active X display."
            );
            Ok(Self {
                _lib: lib,
                display,
                lookup,
                query,
                close,
            })
        }
    }
    fn down(&self, index: usize) -> bool {
        let mut data = [0i8; 32];
        unsafe {
            let keycode = (self.lookup)(self.display, 0xffbe + index) as usize;
            keycode != 0
                && (self.query)(self.display, data.as_mut_ptr()) != 0
                && data[keycode / 8] as u8 & (1 << (keycode % 8)) != 0
        }
    }
}
#[cfg(target_os = "linux")]
impl Drop for Keyboard {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.display);
        }
    }
}
