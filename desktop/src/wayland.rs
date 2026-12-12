use crate::{
    session::App,
    shortcuts::{self, Hotkeys},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr, thread,
    time::{Duration, Instant},
};

type Object = *mut c_void;
type Text = *const c_char;
type Callback = unsafe extern "C" fn(Object, Text, Text, Text, Text, Object, Object);
const DEST: Text = c"org.freedesktop.portal.Desktop".as_ptr();
const DESKTOP: Text = c"/org/freedesktop/portal/desktop".as_ptr();
const GLOBAL: Text = c"org.freedesktop.portal.GlobalShortcuts".as_ptr();

#[repr(C)]
struct Error {
    domain: u32,
    code: i32,
    message: Text,
}

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_bus_get_sync(kind: i32, cancel: Object, error: *mut *mut Error) -> Object;
    fn g_dbus_connection_get_unique_name(connection: Object) -> Text;
    fn g_dbus_connection_is_closed(connection: Object) -> i32;
    fn g_dbus_connection_call_sync(
        connection: Object,
        destination: Text,
        path: Text,
        interface: Text,
        method: Text,
        parameters: Object,
        reply: Object,
        flags: i32,
        milliseconds: i32,
        cancel: Object,
        error: *mut *mut Error,
    ) -> Object;
    fn g_dbus_connection_signal_subscribe(
        connection: Object,
        sender: Text,
        interface: Text,
        signal: Text,
        path: Text,
        first_argument: Text,
        flags: i32,
        callback: Callback,
        data: Object,
        destroy: Object,
    ) -> u32;
    fn g_dbus_connection_signal_unsubscribe(connection: Object, subscription: u32);
}
#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_unref(object: Object);
}
#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_main_context_new() -> Object;
    fn g_main_context_unref(context: Object);
    fn g_main_context_push_thread_default(context: Object);
    fn g_main_context_pop_thread_default(context: Object);
    fn g_main_context_iteration(context: Object, block: i32) -> i32;
    fn g_error_free(error: *mut Error);
    fn g_variant_parse(
        kind: Object,
        text: Text,
        limit: Text,
        end: *mut Text,
        error: *mut *mut Error,
    ) -> Object;
    fn g_variant_get_child_value(value: Object, index: usize) -> Object;
    fn g_variant_get_string(value: Object, size: *mut usize) -> Text;
    fn g_variant_get_uint32(value: Object) -> u32;
    fn g_variant_lookup_value(value: Object, key: Text, expected: Object) -> Object;
    fn g_variant_unref(value: Object);
}

fn null() -> Object {
    ptr::null_mut()
}
fn from_error(error: *mut Error) -> anyhow::Error {
    if error.is_null() {
        return anyhow::anyhow!("No response from the desktop portal");
    }
    unsafe {
        let message = CStr::from_ptr((*error).message)
            .to_string_lossy()
            .into_owned();
        g_error_free(error);
        anyhow::anyhow!("{message}")
    }
}

struct Variant(Object);
impl Drop for Variant {
    fn drop(&mut self) {
        unsafe {
            g_variant_unref(self.0);
        }
    }
}
impl Variant {
    fn child(&self, index: usize) -> Self {
        Self(unsafe { g_variant_get_child_value(self.0, index) })
    }
    fn string(&self) -> String {
        unsafe {
            CStr::from_ptr(g_variant_get_string(self.0, ptr::null_mut()))
                .to_string_lossy()
                .into_owned()
        }
    }
    fn status(&self) -> u32 {
        unsafe { g_variant_get_uint32(self.0) }
    }
}

struct Portal {
    bus: Object,
    context: Object,
}
impl Drop for Portal {
    fn drop(&mut self) {
        unsafe {
            g_object_unref(self.bus);
            g_main_context_pop_thread_default(self.context);
            g_main_context_unref(self.context);
        }
    }
}
impl Portal {
    fn open() -> Result<Self> {
        unsafe {
            let context = g_main_context_new();
            g_main_context_push_thread_default(context);
            let mut error = ptr::null_mut();
            let bus = g_bus_get_sync(2, null(), &mut error);
            if bus.is_null() {
                g_main_context_pop_thread_default(context);
                g_main_context_unref(context);
                return Err(from_error(error));
            }
            Ok(Self { bus, context })
        }
    }

    fn dispatch(&self) {
        unsafe { while g_main_context_iteration(self.context, 0) != 0 {} }
    }

    fn call(&self, path: Text, interface: Text, method: &CStr, args: &str) -> Result<Variant> {
        let args = CString::new(args)?;
        let mut error = ptr::null_mut();
        unsafe {
            let parameters = g_variant_parse(
                null(),
                args.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                &mut error,
            );
            if parameters.is_null() {
                return Err(from_error(error));
            }
            let response = g_dbus_connection_call_sync(
                self.bus,
                DEST,
                path,
                interface,
                method.as_ptr(),
                parameters,
                null(),
                0,
                5000,
                null(),
                &mut error,
            );
            if response.is_null() {
                return Err(from_error(error));
            }
            Ok(Variant(response))
        }
    }

    fn request(&self, token: &str, method: &CStr, args: &str) -> Result<Option<String>> {
        let sender = unsafe { CStr::from_ptr(g_dbus_connection_get_unique_name(self.bus)) }
            .to_string_lossy();
        let sender = sender.trim_start_matches(':').replace('.', "_");
        let path = CString::new(format!(
            "/org/freedesktop/portal/desktop/request/{sender}/{token}"
        ))?;
        let mut response: Option<(u32, Option<String>)> = None;
        let subscription = unsafe {
            g_dbus_connection_signal_subscribe(
                self.bus,
                DEST,
                c"org.freedesktop.portal.Request".as_ptr(),
                c"Response".as_ptr(),
                path.as_ptr(),
                ptr::null(),
                0,
                request_response,
                (&mut response as *mut Option<(u32, Option<String>)>).cast(),
                null(),
            )
        };
        let result = (|| {
            let request = self.call(DESKTOP, GLOBAL, method, args)?.child(0).string();
            ensure!(
                request == path.to_str()?,
                "Unexpected Wayland portal response"
            );
            let deadline = Instant::now() + Duration::from_secs(60);
            while Instant::now() < deadline {
                self.dispatch();
                if let Some((code, session)) = response.take() {
                    ensure!(code == 0, "The global shortcut request was declined");
                    return Ok(session);
                }
                thread::sleep(Duration::from_millis(20));
            }
            bail!("The shortcut request timed out")
        })();
        unsafe {
            g_dbus_connection_signal_unsubscribe(self.bus, subscription);
        }
        result
    }
}

unsafe extern "C" fn request_response(
    _: Object,
    _: Text,
    _: Text,
    _: Text,
    _: Text,
    value: Object,
    data: Object,
) {
    unsafe {
        let result = Variant(g_variant_get_child_value(value, 0)).status();
        let details = Variant(g_variant_get_child_value(value, 1));
        let path = g_variant_lookup_value(details.0, c"session_handle".as_ptr(), null());
        let session = if path.is_null() {
            None
        } else {
            Some(Variant(path).string())
        };
        *data.cast::<Option<(u32, Option<String>)>>() = Some((result, session));
    }
}

struct Active {
    app: App,
    session: String,
    closed: bool,
}

unsafe extern "C" fn shortcuts_event(
    _: Object,
    _: Text,
    path: Text,
    _: Text,
    signal: Text,
    value: Object,
    data: Object,
) {
    unsafe {
        let active = &mut *data.cast::<Active>();
        let signal = CStr::from_ptr(signal).to_bytes();
        if signal == b"Closed" && CStr::from_ptr(path).to_bytes() == active.session.as_bytes() {
            active.closed = true;
            return;
        }
        if !matches!(signal, b"Activated" | b"Deactivated") {
            return;
        }
        if Variant(g_variant_get_child_value(value, 0)).string() != active.session {
            return;
        }
        let id = Variant(g_variant_get_child_value(value, 1)).string();
        let index = match id.as_str() {
            "mute" => 0,
            "talk" => 1,
            "marker" => 2,
            _ => return,
        };
        shortcuts::action(&active.app, index, signal == b"Activated");
    }
}

pub fn run(app: &App) -> Result<()> {
    let portal = Portal::open()?;
    loop {
        let keys = app.0.prefs.lock().unwrap().hotkeys.clone();
        keys.validate()?;
        let nonce = crate::recording::identifier()?;
        let handle = format!("request_{nonce}");
        let session = portal.request(&handle, c"CreateSession",
            &format!("({{'handle_token': <'{handle}'>, 'session_handle_token': <'session_{nonce}'>}},)"))?
            .context("The shortcut portal returned no session")?;
        let close = CString::new(session.as_str())?;
        let result = bind(&portal, app, session, &nonce, keys);
        let _ = portal.call(
            close.as_ptr(),
            c"org.freedesktop.portal.Session".as_ptr(),
            c"Close",
            "()",
        );
        shortcuts::action(app, 1, false);
        result?;
    }
}

fn bind(portal: &Portal, app: &App, session: String, nonce: &str, keys: Hotkeys) -> Result<()> {
    let handle = format!("bindings_{nonce}");
    let keys_variant = format!(
        "[('mute', {{'description': <'Toggle VoxTether mute'>, 'preferred_trigger': <'{}'>}}), ('talk', {{'description': <'VoxTether push-to-talk'>, 'preferred_trigger': <'{}'>}}), ('marker', {{'description': <'Add a VoxTether recording marker'>, 'preferred_trigger': <'{}'>}})]",
        keys.mute, keys.talk, keys.marker
    );
    portal.request(
        &handle,
        c"BindShortcuts",
        &format!("(objectpath '{session}', {keys_variant}, '', {{'handle_token': <'{handle}'>}})"),
    )?;
    let mut active = Active {
        app: app.clone(),
        session,
        closed: false,
    };
    let data = (&mut active as *mut Active).cast();
    let (key_events, closed) = unsafe {
        (
            g_dbus_connection_signal_subscribe(
                portal.bus,
                DEST,
                GLOBAL,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                0,
                shortcuts_event,
                data,
                null(),
            ),
            g_dbus_connection_signal_subscribe(
                portal.bus,
                DEST,
                c"org.freedesktop.portal.Session".as_ptr(),
                c"Closed".as_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                shortcuts_event,
                data,
                null(),
            ),
        )
    };
    while !active.closed && unsafe { g_dbus_connection_is_closed(portal.bus) } == 0 {
        portal.dispatch();
        if app.0.prefs.lock().unwrap().hotkeys != keys {
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }
    unsafe {
        g_dbus_connection_signal_unsubscribe(portal.bus, key_events);
        g_dbus_connection_signal_unsubscribe(portal.bus, closed);
    }
    ensure!(
        !active.closed && unsafe { g_dbus_connection_is_closed(portal.bus) } == 0,
        "The compositor closed the shortcut session"
    );
    Ok(())
}
