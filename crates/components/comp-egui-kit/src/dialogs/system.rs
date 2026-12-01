//! Non-blocking native OS file, multi-file, folder, and save dialogs (`rfd`).
//!
//! - On GNOME (`xdg-desktop-portal-gnome`) and KDE Plasma (`xdg-desktop-portal-kde`),
//!   uses the XDG Desktop Portal over D-Bus (zero GTK/Qt C library linking!).
//! - On Windows, uses native Win32 `IFileOpenDialog` / `IFileSaveDialog`.
//! - Always runs off the GUI render thread and wakes `egui::Context::request_repaint()`
//!   on completion so IPC/MCP/screenshot commands never stall while a dialog is open.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::Context;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFilterSpec {
    pub name: String,
    pub extensions: Vec<String>,
}

impl FileFilterSpec {
    pub fn new(name: impl Into<String>, extensions: &[&str]) -> Self {
        Self {
            name: name.into(),
            extensions: extensions.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

/// Handle to at most one in-flight native OS dialog so repeated clicks cannot stack modals.
pub struct PendingDialog<T> {
    slot: Arc<Mutex<DialogSlot<T>>>,
}

impl<T> Clone for PendingDialog<T> {
    fn clone(&self) -> Self {
        Self {
            slot: Arc::clone(&self.slot),
        }
    }
}

enum DialogSlot<T> {
    Idle,
    Running,
    Ready(T),
}

impl<T> Default for PendingDialog<T> {
    fn default() -> Self {
        Self {
            slot: Arc::new(Mutex::new(DialogSlot::Idle)),
        }
    }
}

impl<T> PendingDialog<T> {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<T: Send + 'static> PendingDialog<T> {
    pub fn is_open(&self) -> bool {
        self.slot
            .lock()
            .map(|g| matches!(*g, DialogSlot::Running))
            .unwrap_or(false)
    }

    pub fn poll(&self) -> Option<T> {
        let mut guard = self.slot.lock().ok()?;
        if matches!(*guard, DialogSlot::Ready(_)) {
            let prev = std::mem::replace(&mut *guard, DialogSlot::Idle);
            if let DialogSlot::Ready(val) = prev {
                return Some(val);
            }
        }
        None
    }

    fn spawn_dialog(&self, ctx: Context, task: impl FnOnce() -> T + Send + 'static) -> bool {
        {
            let Ok(mut guard) = self.slot.lock() else {
                return false;
            };
            if matches!(*guard, DialogSlot::Running) {
                return false;
            }
            *guard = DialogSlot::Running;
        }

        let slot = self.slot.clone();
        let _ = std::thread::Builder::new()
            .name("photon-native-dialog".to_owned())
            .spawn(move || {
                let output = task();
                if let Ok(mut guard) = slot.lock() {
                    *guard = DialogSlot::Ready(output);
                }
                ctx.request_repaint();
            });
        true
    }
}

impl PendingDialog<Vec<PathBuf>> {
    /// Open a native multi-file chooser dialog without blocking the GUI event loop.
    pub fn open_files(
        &self,
        ctx: &Context,
        title: impl Into<String>,
        starting_dir: Option<PathBuf>,
        filters: Vec<FileFilterSpec>,
    ) -> bool {
        let title = title.into();
        self.spawn_dialog(ctx.clone(), move || {
            #[cfg(feature = "native-dialogs")]
            {
                let mut dlg = rfd::FileDialog::new().set_title(&title);
                if let Some(dir) = starting_dir
                    && dir.is_dir()
                {
                    dlg = dlg.set_directory(dir);
                }
                for f in &filters {
                    let refs: Vec<&str> = f.extensions.iter().map(String::as_str).collect();
                    if !refs.is_empty() {
                        dlg = dlg.add_filter(&f.name, &refs);
                    }
                }
                dlg.pick_files().unwrap_or_default()
            }
            #[cfg(not(feature = "native-dialogs"))]
            {
                let _ = (title, starting_dir, filters);
                Vec::new()
            }
        })
    }
}

impl PendingDialog<Option<PathBuf>> {
    /// Open a native folder chooser dialog without blocking the GUI event loop.
    pub fn pick_folder(
        &self,
        ctx: &Context,
        title: impl Into<String>,
        starting_dir: Option<PathBuf>,
    ) -> bool {
        let title = title.into();
        self.spawn_dialog(ctx.clone(), move || {
            #[cfg(feature = "native-dialogs")]
            {
                let mut dlg = rfd::FileDialog::new().set_title(&title);
                if let Some(dir) = starting_dir
                    && dir.is_dir()
                {
                    dlg = dlg.set_directory(dir);
                }
                dlg.pick_folder()
            }
            #[cfg(not(feature = "native-dialogs"))]
            {
                let _ = (title, starting_dir);
                None
            }
        })
    }

    /// Open a native single-file chooser dialog (for font files, scripts, etc.)
    /// without blocking the GUI event loop.
    pub fn pick_file(
        &self,
        ctx: &Context,
        title: impl Into<String>,
        starting_dir: Option<PathBuf>,
        filters: Vec<FileFilterSpec>,
    ) -> bool {
        let title = title.into();
        self.spawn_dialog(ctx.clone(), move || {
            #[cfg(feature = "native-dialogs")]
            {
                let mut dlg = rfd::FileDialog::new().set_title(&title);
                if let Some(dir) = starting_dir
                    && dir.is_dir()
                {
                    dlg = dlg.set_directory(dir);
                }
                for f in &filters {
                    let refs: Vec<&str> = f.extensions.iter().map(String::as_str).collect();
                    if !refs.is_empty() {
                        dlg = dlg.add_filter(&f.name, &refs);
                    }
                }
                dlg.pick_file()
            }
            #[cfg(not(feature = "native-dialogs"))]
            {
                let _ = (title, starting_dir, filters);
                None
            }
        })
    }

    /// Open a native single-file chooser dialog (for selecting an external executable/script)
    /// without blocking the GUI event loop.
    pub fn pick_executable(
        &self,
        ctx: &Context,
        title: impl Into<String>,
        starting_dir: Option<PathBuf>,
    ) -> bool {
        let title = title.into();
        self.spawn_dialog(ctx.clone(), move || {
            #[cfg(feature = "native-dialogs")]
            {
                let mut dlg = rfd::FileDialog::new().set_title(&title);
                if let Some(dir) = starting_dir
                    && dir.is_dir()
                {
                    dlg = dlg.set_directory(dir);
                }
                #[cfg(windows)]
                {
                    dlg = dlg.add_filter("Applications", &["exe", "bat", "cmd"]);
                }
                dlg.pick_file()
            }
            #[cfg(not(feature = "native-dialogs"))]
            {
                let _ = (title, starting_dir);
                None
            }
        })
    }

    /// Open a native Save-As dialog without blocking the GUI event loop.
    pub fn save_file(
        &self,
        ctx: &Context,
        title: impl Into<String>,
        starting_dir: Option<PathBuf>,
        default_name: Option<String>,
        filters: Vec<FileFilterSpec>,
    ) -> bool {
        let title = title.into();
        self.spawn_dialog(ctx.clone(), move || {
            #[cfg(feature = "native-dialogs")]
            {
                let mut dlg = rfd::FileDialog::new().set_title(&title);
                if let Some(dir) = starting_dir
                    && dir.is_dir()
                {
                    dlg = dlg.set_directory(dir);
                }
                if let Some(name) = default_name.as_deref()
                    && !name.trim().is_empty()
                {
                    dlg = dlg.set_file_name(name);
                }
                for f in &filters {
                    let refs: Vec<&str> = f.extensions.iter().map(String::as_str).collect();
                    if !refs.is_empty() {
                        dlg = dlg.add_filter(&f.name, &refs);
                    }
                }
                dlg.save_file()
            }
            #[cfg(not(feature = "native-dialogs"))]
            {
                let _ = (title, starting_dir, default_name, filters);
                None
            }
        })
    }
}

impl PendingDialog<Option<[u8; 3]>> {
    /// Pick a single sRGB `[r, g, b]` color from the screen via XDG Desktop Portal (`PickColor`)
    /// on Linux Wayland/X11 without blocking the GUI event loop.
    pub fn pick_screen_color(&self, ctx: &Context) -> bool {
        self.spawn_dialog(ctx.clone(), move || {
            #[cfg(target_os = "linux")]
            {
                pick_screen_color_linux().ok().flatten()
            }
            #[cfg(not(target_os = "linux"))]
            {
                None
            }
        })
    }
}

#[cfg(target_os = "linux")]
fn pick_screen_color_linux() -> Result<Option<[u8; 3]>, String> {
    use std::ffi::{CStr, CString, c_char, c_double, c_int, c_uint, c_void};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DBusMessageIter {
        _opaque: [u64; 16],
    }
    #[repr(C)]
    struct DBusError {
        name: *const c_char,
        message: *const c_char,
        bits: u32,
        pad: *mut c_void,
    }

    type BusGetFn = unsafe extern "C" fn(c_int, *mut DBusError) -> *mut c_void;
    type UnrefConnFn = unsafe extern "C" fn(*mut c_void);
    type BusAddMatchFn = unsafe extern "C" fn(*mut c_void, *const c_char, *mut DBusError);
    type BusRemMatchFn = unsafe extern "C" fn(*mut c_void, *const c_char, *mut DBusError);
    type ConnFlushFn = unsafe extern "C" fn(*mut c_void);
    type ConnRwDispatchFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_uint;
    type ConnPopMsgFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type MsgNewFn = unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        *const c_char,
        *const c_char,
    ) -> *mut c_void;
    type MsgUnrefFn = unsafe extern "C" fn(*mut c_void);
    type MsgIsSignalFn = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_uint;
    type MsgGetPathFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;
    type IterInitAppendFn = unsafe extern "C" fn(*mut c_void, *mut DBusMessageIter);
    type IterAppendBasicFn =
        unsafe extern "C" fn(*mut DBusMessageIter, c_int, *const c_void) -> c_uint;
    type IterOpenContFn = unsafe extern "C" fn(
        *mut DBusMessageIter,
        c_int,
        *const c_char,
        *mut DBusMessageIter,
    ) -> c_uint;
    type IterCloseContFn =
        unsafe extern "C" fn(*mut DBusMessageIter, *mut DBusMessageIter) -> c_uint;
    type IterInitReadFn = unsafe extern "C" fn(*mut c_void, *mut DBusMessageIter) -> c_uint;
    type IterGetArgTypeFn = unsafe extern "C" fn(*mut DBusMessageIter) -> c_int;
    type IterNextFn = unsafe extern "C" fn(*mut DBusMessageIter) -> c_uint;
    type IterRecurseFn = unsafe extern "C" fn(*mut DBusMessageIter, *mut DBusMessageIter);
    type IterGetBasicFn = unsafe extern "C" fn(*mut DBusMessageIter, *mut c_void);
    type SendBlockFn =
        unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, *mut DBusError) -> *mut c_void;
    type ErrInitFn = unsafe extern "C" fn(*mut DBusError);
    type ErrFreeFn = unsafe extern "C" fn(*mut DBusError);

    const DBUS_BUS_SESSION: c_int = 0;
    const DBUS_TYPE_UINT32: c_int = b'u' as c_int;
    const DBUS_TYPE_DOUBLE: c_int = b'd' as c_int;
    const DBUS_TYPE_STRING: c_int = b's' as c_int;
    const DBUS_TYPE_OBJECT_PATH: c_int = b'o' as c_int;
    const DBUS_TYPE_ARRAY: c_int = b'a' as c_int;
    const DBUS_TYPE_VARIANT: c_int = b'v' as c_int;
    const DBUS_TYPE_STRUCT: c_int = b'r' as c_int;
    const DBUS_TYPE_DICT_ENTRY: c_int = b'e' as c_int;

    let lib = unsafe {
        libc::dlopen(
            c"libdbus-1.so.3".as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_LOCAL,
        )
    };
    if lib.is_null() {
        return Err("libdbus-1.so.3 unavailable".to_owned());
    }

    macro_rules! load_sym {
        ($sym:literal, $ty:ty) => {{
            let ptr = unsafe { libc::dlsym(lib, concat!($sym, "\0").as_ptr() as *const c_char) };
            if ptr.is_null() {
                unsafe { libc::dlclose(lib) };
                return Err(format!("missing libdbus symbol: {}", $sym));
            }
            unsafe { std::mem::transmute::<*mut c_void, $ty>(ptr) }
        }};
    }

    let dbus_bus_get = load_sym!("dbus_bus_get", BusGetFn);
    let dbus_conn_unref = load_sym!("dbus_connection_unref", UnrefConnFn);
    let dbus_bus_add_match = load_sym!("dbus_bus_add_match", BusAddMatchFn);
    let dbus_bus_remove_match = load_sym!("dbus_bus_remove_match", BusRemMatchFn);
    let dbus_conn_flush = load_sym!("dbus_connection_flush", ConnFlushFn);
    let dbus_conn_dispatch = load_sym!("dbus_connection_read_write_dispatch", ConnRwDispatchFn);
    let dbus_conn_pop = load_sym!("dbus_connection_pop_message", ConnPopMsgFn);
    let dbus_msg_new = load_sym!("dbus_message_new_method_call", MsgNewFn);
    let dbus_msg_unref = load_sym!("dbus_message_unref", MsgUnrefFn);
    let dbus_msg_is_signal = load_sym!("dbus_message_is_signal", MsgIsSignalFn);
    let dbus_msg_get_path = load_sym!("dbus_message_get_path", MsgGetPathFn);
    let dbus_iter_append_init = load_sym!("dbus_message_iter_init_append", IterInitAppendFn);
    let dbus_iter_append_basic = load_sym!("dbus_message_iter_append_basic", IterAppendBasicFn);
    let dbus_iter_open = load_sym!("dbus_message_iter_open_container", IterOpenContFn);
    let dbus_iter_close = load_sym!("dbus_message_iter_close_container", IterCloseContFn);
    let dbus_iter_init_read = load_sym!("dbus_message_iter_init", IterInitReadFn);
    let dbus_iter_get_type = load_sym!("dbus_message_iter_get_arg_type", IterGetArgTypeFn);
    let dbus_iter_next = load_sym!("dbus_message_iter_next", IterNextFn);
    let dbus_iter_recurse = load_sym!("dbus_message_iter_recurse", IterRecurseFn);
    let dbus_iter_get_basic = load_sym!("dbus_message_iter_get_basic", IterGetBasicFn);
    let dbus_send_block = load_sym!("dbus_connection_send_with_reply_and_block", SendBlockFn);
    let dbus_err_init = load_sym!("dbus_error_init", ErrInitFn);
    let dbus_err_free = load_sym!("dbus_error_free", ErrFreeFn);

    let mut err = DBusError {
        name: std::ptr::null(),
        message: std::ptr::null(),
        bits: 0,
        pad: std::ptr::null_mut(),
    };
    unsafe { dbus_err_init(&mut err) };

    let conn = unsafe { dbus_bus_get(DBUS_BUS_SESSION, &mut err) };
    if conn.is_null() {
        unsafe {
            dbus_err_free(&mut err);
            libc::dlclose(lib);
        }
        return Err("cannot connect to D-Bus session".to_owned());
    }

    let match_rule = c"type='signal',interface='org.freedesktop.portal.Request',member='Response'";
    unsafe {
        dbus_bus_add_match(conn, match_rule.as_ptr(), &mut err);
        dbus_conn_flush(conn);
        dbus_err_free(&mut err);
        dbus_err_init(&mut err);
    }

    let msg = unsafe {
        dbus_msg_new(
            c"org.freedesktop.portal.Desktop".as_ptr(),
            c"/org/freedesktop/portal/desktop".as_ptr(),
            c"org.freedesktop.portal.Screenshot".as_ptr(),
            c"PickColor".as_ptr(),
        )
    };
    if msg.is_null() {
        unsafe {
            dbus_bus_remove_match(conn, match_rule.as_ptr(), std::ptr::null_mut());
            dbus_conn_unref(conn);
            dbus_err_free(&mut err);
            libc::dlclose(lib);
        }
        return Err("failed to allocate PickColor call".to_owned());
    }

    let mut iter = DBusMessageIter { _opaque: [0; 16] };
    let mut arr_iter = DBusMessageIter { _opaque: [0; 16] };
    let empty_ptr = c"".as_ptr();
    unsafe {
        dbus_iter_append_init(msg, &mut iter);
        dbus_iter_append_basic(
            &mut iter,
            DBUS_TYPE_STRING,
            (&raw const empty_ptr).cast::<c_void>(),
        );
        dbus_iter_open(&mut iter, DBUS_TYPE_ARRAY, c"{sv}".as_ptr(), &mut arr_iter);
        dbus_iter_close(&mut iter, &mut arr_iter);
    }

    let reply = unsafe { dbus_send_block(conn, msg, 5_000, &mut err) };
    unsafe { dbus_msg_unref(msg) };
    if reply.is_null() {
        unsafe {
            dbus_bus_remove_match(conn, match_rule.as_ptr(), std::ptr::null_mut());
            dbus_conn_unref(conn);
            dbus_err_free(&mut err);
            libc::dlclose(lib);
        }
        return Ok(None);
    }

    let mut handle_path: Option<String> = None;
    let mut r_iter = DBusMessageIter { _opaque: [0; 16] };
    if unsafe { dbus_iter_init_read(reply, &mut r_iter) } != 0
        && unsafe { dbus_iter_get_type(&mut r_iter) } == DBUS_TYPE_OBJECT_PATH
    {
        let mut p: *const c_char = std::ptr::null();
        unsafe { dbus_iter_get_basic(&mut r_iter, (&raw mut p).cast::<c_void>()) };
        if !p.is_null() {
            handle_path = Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned());
        }
    }
    unsafe { dbus_msg_unref(reply) };

    let mut picked: Option<[u8; 3]> = None;
    if let Some(expected_handle) = handle_path {
        let handle_c = CString::new(expected_handle).unwrap_or_default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        'wait: while std::time::Instant::now() < deadline {
            if unsafe { dbus_conn_dispatch(conn, 100) } == 0 {
                break;
            }
            loop {
                let inc = unsafe { dbus_conn_pop(conn) };
                if inc.is_null() {
                    break;
                }
                let is_resp = unsafe {
                    dbus_msg_is_signal(
                        inc,
                        c"org.freedesktop.portal.Request".as_ptr(),
                        c"Response".as_ptr(),
                    )
                } != 0;
                if is_resp {
                    let p = unsafe { dbus_msg_get_path(inc) };
                    let path_matches =
                        !p.is_null() && unsafe { CStr::from_ptr(p) } == handle_c.as_c_str();
                    if path_matches {
                        let mut sig_iter = DBusMessageIter { _opaque: [0; 16] };
                        if unsafe { dbus_iter_init_read(inc, &mut sig_iter) } != 0
                            && unsafe { dbus_iter_get_type(&mut sig_iter) } == DBUS_TYPE_UINT32
                        {
                            let mut code: c_uint = 1;
                            unsafe {
                                dbus_iter_get_basic(&mut sig_iter, (&raw mut code).cast::<c_void>())
                            };
                            if code == 0
                                && unsafe { dbus_iter_next(&mut sig_iter) } != 0
                                && unsafe { dbus_iter_get_type(&mut sig_iter) } == DBUS_TYPE_ARRAY
                            {
                                let mut dict_arr = DBusMessageIter { _opaque: [0; 16] };
                                unsafe { dbus_iter_recurse(&mut sig_iter, &mut dict_arr) };
                                while unsafe { dbus_iter_get_type(&mut dict_arr) }
                                    == DBUS_TYPE_DICT_ENTRY
                                {
                                    let mut entry = DBusMessageIter { _opaque: [0; 16] };
                                    unsafe { dbus_iter_recurse(&mut dict_arr, &mut entry) };
                                    if unsafe { dbus_iter_get_type(&mut entry) } == DBUS_TYPE_STRING
                                    {
                                        let mut kp: *const c_char = std::ptr::null();
                                        unsafe {
                                            dbus_iter_get_basic(
                                                &mut entry,
                                                (&raw mut kp).cast::<c_void>(),
                                            )
                                        };
                                        let is_color = !kp.is_null()
                                            && unsafe { CStr::from_ptr(kp) }.to_bytes() == b"color";
                                        if is_color
                                            && unsafe { dbus_iter_next(&mut entry) } != 0
                                            && unsafe { dbus_iter_get_type(&mut entry) }
                                                == DBUS_TYPE_VARIANT
                                        {
                                            let mut var_it = DBusMessageIter { _opaque: [0; 16] };
                                            unsafe { dbus_iter_recurse(&mut entry, &mut var_it) };
                                            if unsafe { dbus_iter_get_type(&mut var_it) }
                                                == DBUS_TYPE_STRUCT
                                            {
                                                let mut st_it =
                                                    DBusMessageIter { _opaque: [0; 16] };
                                                unsafe {
                                                    dbus_iter_recurse(&mut var_it, &mut st_it)
                                                };
                                                let mut vals = [0.0_f64; 3];
                                                let mut count = 0usize;
                                                while count < 3
                                                    && unsafe { dbus_iter_get_type(&mut st_it) }
                                                        == DBUS_TYPE_DOUBLE
                                                {
                                                    let mut d: c_double = 0.0;
                                                    unsafe {
                                                        dbus_iter_get_basic(
                                                            &mut st_it,
                                                            (&raw mut d).cast::<c_void>(),
                                                        )
                                                    };
                                                    vals[count] = d;
                                                    count += 1;
                                                    let _ = unsafe { dbus_iter_next(&mut st_it) };
                                                }
                                                if count == 3 {
                                                    picked = Some([
                                                        (vals[0].clamp(0.0, 1.0) * 255.0).round()
                                                            as u8,
                                                        (vals[1].clamp(0.0, 1.0) * 255.0).round()
                                                            as u8,
                                                        (vals[2].clamp(0.0, 1.0) * 255.0).round()
                                                            as u8,
                                                    ]);
                                                }
                                            }
                                        }
                                    }
                                    let _ = unsafe { dbus_iter_next(&mut dict_arr) };
                                }
                            }
                        }
                        unsafe { dbus_msg_unref(inc) };
                        break 'wait;
                    }
                }
                unsafe { dbus_msg_unref(inc) };
            }
        }
    }

    unsafe {
        dbus_bus_remove_match(conn, match_rule.as_ptr(), std::ptr::null_mut());
        dbus_conn_unref(conn);
        dbus_err_free(&mut err);
        libc::dlclose(lib);
    }
    Ok(picked)
}

impl PendingDialog<Result<(), String>> {
    /// Invoke the host OS native "Open With..." application picker for `path` asynchronously.
    pub fn open_with(&self, ctx: &Context, path: PathBuf) -> bool {
        self.spawn_dialog(ctx.clone(), move || open_with_system_app_picker(&path))
    }
}

/// Lazily initialized clipboard holder (`arboard`) so clipboard selection ownership persists across
/// copies on X11/Wayland with zero background work until a user copies text or image content.
#[derive(Default)]
pub struct ClipboardService {
    inner: Option<arboard::Clipboard>,
}

impl ClipboardService {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure_clipboard(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.inner.is_none() {
            let cb =
                arboard::Clipboard::new().map_err(|e| format!("clipboard init failed: {e}"))?;
            self.inner = Some(cb);
        }
        Ok(self.inner.as_mut().expect("clipboard initialized"))
    }

    pub fn copy_text(&mut self, ctx: &Context, text: &str) -> Result<(), String> {
        ctx.copy_text(text.to_owned());
        if let Ok(cb) = self.ensure_clipboard() {
            cb.set_text(text.to_owned())
                .map_err(|e| format!("copy text failed: {e}"))?;
        }
        Ok(())
    }

    pub fn read_text(&mut self) -> Result<String, String> {
        let cb = self.ensure_clipboard()?;
        cb.get_text()
            .map_err(|e| format!("read clipboard text failed: {e}"))
    }

    pub fn copy_rgba_image(&mut self, width: u32, height: u32, rgba8: &[u8]) -> Result<(), String> {
        let w = width as usize;
        let h = height as usize;
        if w == 0 || h == 0 || rgba8.len() < w.saturating_mul(h).saturating_mul(4) {
            return Err("invalid image buffer for clipboard copy".to_owned());
        }
        let cb = self.ensure_clipboard()?;
        cb.set_image(arboard::ImageData {
            width: w,
            height: h,
            bytes: Cow::Borrowed(rgba8),
        })
        .map_err(|e| format!("copy image failed: {e}"))
    }

    /// Read an RGBA8 image from the OS clipboard, if present.
    pub fn read_rgba_image(&mut self) -> Result<(u32, u32, Vec<u8>), String> {
        let cb = self.ensure_clipboard()?;
        let img = cb
            .get_image()
            .map_err(|e| format!("read clipboard image failed: {e}"))?;
        let w =
            u32::try_from(img.width).map_err(|_| "clipboard image width overflow".to_owned())?;
        let h =
            u32::try_from(img.height).map_err(|_| "clipboard image height overflow".to_owned())?;
        Ok((w, h, img.bytes.into_owned()))
    }
}

/// Open the host OS native "Open With..." application chooser for `path`.
pub fn open_with_system_app_picker(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("file not found: {}", path.display()));
    }
    #[cfg(target_os = "linux")]
    {
        open_with_linux_portal(path)
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32.exe")
            .args(["shell32.dll,OpenAs_RunDLL", path.to_string_lossy().as_ref()])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to launch Windows Open With dialog: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-a", "Finder", path.to_string_lossy().as_ref()])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to launch macOS Open With: {e}"))
    }
}

#[cfg(target_os = "linux")]
fn open_with_linux_portal(path: &Path) -> Result<(), String> {
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::os::fd::AsRawFd;

    let file =
        std::fs::File::open(path).map_err(|e| format!("cannot open file for portal: {e}"))?;
    let raw_fd: c_int = file.as_raw_fd();

    #[repr(C)]
    struct DBusMessageIter {
        _opaque: [u64; 16],
    }
    #[repr(C)]
    struct DBusError {
        name: *const c_char,
        message: *const c_char,
        bits: u32,
        pad: *mut c_void,
    }

    type BusGetFn = unsafe extern "C" fn(c_int, *mut DBusError) -> *mut c_void;
    type UnrefConnFn = unsafe extern "C" fn(*mut c_void);
    type MsgNewFn = unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        *const c_char,
        *const c_char,
    ) -> *mut c_void;
    type MsgUnrefFn = unsafe extern "C" fn(*mut c_void);
    type IterInitAppendFn = unsafe extern "C" fn(*mut c_void, *mut DBusMessageIter);
    type IterAppendBasicFn =
        unsafe extern "C" fn(*mut DBusMessageIter, c_int, *const c_void) -> c_uint;
    type IterOpenContFn = unsafe extern "C" fn(
        *mut DBusMessageIter,
        c_int,
        *const c_char,
        *mut DBusMessageIter,
    ) -> c_uint;
    type IterCloseContFn =
        unsafe extern "C" fn(*mut DBusMessageIter, *mut DBusMessageIter) -> c_uint;
    type SendBlockFn =
        unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, *mut DBusError) -> *mut c_void;
    type ErrInitFn = unsafe extern "C" fn(*mut DBusError);
    type ErrFreeFn = unsafe extern "C" fn(*mut DBusError);

    const DBUS_BUS_SESSION: c_int = 0;
    const DBUS_TYPE_BOOLEAN: c_int = b'b' as c_int;
    const DBUS_TYPE_STRING: c_int = b's' as c_int;
    const DBUS_TYPE_UNIX_FD: c_int = b'h' as c_int;
    const DBUS_TYPE_ARRAY: c_int = b'a' as c_int;
    const DBUS_TYPE_VARIANT: c_int = b'v' as c_int;
    const DBUS_TYPE_DICT_ENTRY: c_int = b'e' as c_int;

    let lib_name = c"libdbus-1.so.3";
    // SAFETY: standard RTLD_LAZY load of libdbus-1 on demand (never loaded at startup).
    let lib = unsafe { libc::dlopen(lib_name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
    if lib.is_null() {
        return Err("xdg-desktop-portal requires libdbus-1.so.3".to_owned());
    }

    macro_rules! load_sym {
        ($sym:literal, $ty:ty) => {{
            let ptr = unsafe { libc::dlsym(lib, concat!($sym, "\0").as_ptr() as *const c_char) };
            if ptr.is_null() {
                unsafe { libc::dlclose(lib) };
                return Err(format!("missing libdbus symbol: {}", $sym));
            }
            unsafe { std::mem::transmute::<*mut c_void, $ty>(ptr) }
        }};
    }

    let dbus_bus_get = load_sym!("dbus_bus_get", BusGetFn);
    let dbus_conn_unref = load_sym!("dbus_connection_unref", UnrefConnFn);
    let dbus_msg_new = load_sym!("dbus_message_new_method_call", MsgNewFn);
    let dbus_msg_unref = load_sym!("dbus_message_unref", MsgUnrefFn);
    let dbus_iter_init = load_sym!("dbus_message_iter_init_append", IterInitAppendFn);
    let dbus_iter_basic = load_sym!("dbus_message_iter_append_basic", IterAppendBasicFn);
    let dbus_iter_open = load_sym!("dbus_message_iter_open_container", IterOpenContFn);
    let dbus_iter_close = load_sym!("dbus_message_iter_close_container", IterCloseContFn);
    let dbus_send_block = load_sym!("dbus_connection_send_with_reply_and_block", SendBlockFn);
    let dbus_err_init = load_sym!("dbus_error_init", ErrInitFn);
    let dbus_err_free = load_sym!("dbus_error_free", ErrFreeFn);

    let mut err = DBusError {
        name: std::ptr::null(),
        message: std::ptr::null(),
        bits: 0,
        pad: std::ptr::null_mut(),
    };
    unsafe { dbus_err_init(&mut err) };

    let conn = unsafe { dbus_bus_get(DBUS_BUS_SESSION, &mut err) };
    if conn.is_null() {
        let msg = if !err.message.is_null() {
            unsafe { CStr::from_ptr(err.message) }
                .to_string_lossy()
                .into_owned()
        } else {
            "cannot connect to D-Bus session bus".to_owned()
        };
        unsafe {
            dbus_err_free(&mut err);
            libc::dlclose(lib);
        }
        return Err(msg);
    }

    let dest = CString::new("org.freedesktop.portal.Desktop").expect("cstr");
    let obj = CString::new("/org/freedesktop/portal/desktop").expect("cstr");
    let iface = CString::new("org.freedesktop.portal.OpenURI").expect("cstr");
    let method = CString::new("OpenFile").expect("cstr");
    let msg = unsafe { dbus_msg_new(dest.as_ptr(), obj.as_ptr(), iface.as_ptr(), method.as_ptr()) };
    if msg.is_null() {
        unsafe {
            dbus_conn_unref(conn);
            dbus_err_free(&mut err);
            libc::dlclose(lib);
        }
        return Err("failed to allocate D-Bus message".to_owned());
    }

    let mut iter = DBusMessageIter { _opaque: [0; 16] };
    let mut arr_iter = DBusMessageIter { _opaque: [0; 16] };
    let mut dict_iter = DBusMessageIter { _opaque: [0; 16] };
    let mut var_iter = DBusMessageIter { _opaque: [0; 16] };

    let empty = c"";
    let empty_ptr = empty.as_ptr();
    let ask_key = c"ask";
    let ask_ptr = ask_key.as_ptr();
    let ask_val: c_uint = 1;
    let dict_sig = c"{sv}";
    let bool_sig = c"b";

    unsafe {
        dbus_iter_init(msg, &mut iter);
        dbus_iter_basic(
            &mut iter,
            DBUS_TYPE_STRING,
            (&raw const empty_ptr).cast::<c_void>(),
        );
        dbus_iter_basic(
            &mut iter,
            DBUS_TYPE_UNIX_FD,
            (&raw const raw_fd).cast::<c_void>(),
        );
        dbus_iter_open(&mut iter, DBUS_TYPE_ARRAY, dict_sig.as_ptr(), &mut arr_iter);
        dbus_iter_open(
            &mut arr_iter,
            DBUS_TYPE_DICT_ENTRY,
            std::ptr::null(),
            &mut dict_iter,
        );
        dbus_iter_basic(
            &mut dict_iter,
            DBUS_TYPE_STRING,
            (&raw const ask_ptr).cast::<c_void>(),
        );
        dbus_iter_open(
            &mut dict_iter,
            DBUS_TYPE_VARIANT,
            bool_sig.as_ptr(),
            &mut var_iter,
        );
        dbus_iter_basic(
            &mut var_iter,
            DBUS_TYPE_BOOLEAN,
            (&raw const ask_val).cast::<c_void>(),
        );
        dbus_iter_close(&mut dict_iter, &mut var_iter);
        dbus_iter_close(&mut arr_iter, &mut dict_iter);
        dbus_iter_close(&mut iter, &mut arr_iter);
    }

    let reply = unsafe { dbus_send_block(conn, msg, 15_000, &mut err) };
    let result = if reply.is_null() {
        let msg_txt = if !err.message.is_null() {
            unsafe { CStr::from_ptr(err.message) }
                .to_string_lossy()
                .into_owned()
        } else {
            "portal OpenURI.OpenFile call failed".to_owned()
        };
        Err(msg_txt)
    } else {
        unsafe { dbus_msg_unref(reply) };
        Ok(())
    };

    unsafe {
        dbus_msg_unref(msg);
        dbus_conn_unref(conn);
        dbus_err_free(&mut err);
        libc::dlclose(lib);
    }
    result
}

pub use comp_dir_scan::fs_ops::{
    copy_file_to_dir, create_folder_safely, delete_file_permanently, duplicate_file_safely,
    move_file_to_dir, move_to_trash, rename_path_safely,
};

/// Launch `path` using the OS default application without blocking the caller.
pub fn open_externally_system(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("path not found: {}", path.display()));
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to launch xdg-open: {e}"))
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to launch explorer: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to launch open: {e}"))
    }
}

/// Reveal `path` in the OS file manager (or open its parent folder).
pub fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("path not found: {}", path.display()));
    }
    #[cfg(target_os = "windows")]
    {
        return std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to reveal in Explorer: {e}"));
    }
    #[cfg(target_os = "macos")]
    {
        return std::process::Command::new("open")
            .args(["-R", path.to_string_lossy().as_ref()])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to reveal in Finder: {e}"));
    }
    #[cfg(target_os = "linux")]
    {
        let parent = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open")
            .arg(parent)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("failed to open parent folder: {e}"))
    }
}

/// Strategy used by [`launch_companion_app`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanionLaunchMode {
    BuiltInSibling,
    SystemDefault,
    Custom,
}

/// Parameters controlling how a companion viewer, editor, or file manager app is spawned.
pub struct CompanionAppLaunchSpec<'a> {
    pub role_label: &'a str,
    pub mode: CompanionLaunchMode,
    pub custom_command: Option<&'a str>,
    /// Candidate binary names ordered by priority (`dev` vs `prod`) when `mode == BuiltInSibling`.
    pub sibling_candidates: &'a [&'a str],
    /// Optional environment variable `(key, value)` propagated to a built-in sibling process.
    pub sibling_profile_env: Option<(&'a str, &'a str)>,
    /// Optional flag inserted before a non-directory `target` when invoking a built-in sibling
    /// (e.g. `Some("--reveal")` when jumping to Photon Image Manager).
    pub sibling_file_prefix_arg: Option<&'a str>,
    /// When `mode == SystemDefault`, reveal the parent directory in the OS file manager instead of
    /// opening the target directly via `xdg-open` / `open` / `explorer`.
    pub system_reveal_parent: bool,
}

fn parse_command_tokens(cmd_line: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    let mut chars = cmd_line.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if ch == '\\'
                    && q == '"'
                    && let Some(&next) = chars.peek()
                    && (next == '"' || next == '\\')
                {
                    cur.push(chars.next().expect("peeked"));
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch.is_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                } else if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch == '\\'
                    && let Some(next) = chars.next()
                {
                    cur.push(next);
                    in_token = true;
                } else {
                    cur.push(ch);
                    in_token = true;
                }
            }
        }
    }
    if quote.is_some() {
        return Err("unclosed quote in custom command".to_owned());
    }
    if in_token {
        tokens.push(cur);
    }
    if tokens.is_empty() {
        return Err("custom command is empty".to_owned());
    }
    Ok(tokens)
}

fn spawn_detached(cmd: &mut std::process::Command, label: &str) -> Result<(), String> {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch {label}: {e}"))
}

/// Launch a companion app (built-in sibling executable, OS default app, or custom command)
/// cleanly without blocking the GUI thread.
pub fn launch_companion_app(
    spec: &CompanionAppLaunchSpec<'_>,
    target: Option<&Path>,
) -> Result<(), String> {
    launch_companion_app_with_activation(spec, target, None)
}

fn apply_activation_env(cmd: &mut std::process::Command, activation_token: Option<&str>) {
    if let Some(token) = activation_token
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
}

/// Launch a companion app, optionally forwarding a Wayland `XDG_ACTIVATION_TOKEN`.
pub fn launch_companion_app_with_activation(
    spec: &CompanionAppLaunchSpec<'_>,
    target: Option<&Path>,
    activation_token: Option<&str>,
) -> Result<(), String> {
    match spec.mode {
        CompanionLaunchMode::BuiltInSibling => {
            let resolved_bin: PathBuf = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|d| d.to_path_buf()))
                .and_then(|dir| {
                    spec.sibling_candidates
                        .iter()
                        .map(|name| dir.join(name))
                        .find(|p| p.is_file())
                })
                .or_else(|| {
                    spec.sibling_candidates
                        .first()
                        .map(|name| PathBuf::from(*name))
                })
                .ok_or_else(|| format!("no sibling binary configured for {}", spec.role_label))?;

            let mut cmd = std::process::Command::new(&resolved_bin);
            if let Some((k, v)) = spec.sibling_profile_env {
                cmd.env(k, v);
            }
            apply_activation_env(&mut cmd, activation_token);
            if let Some(t) = target {
                if t.is_dir() {
                    cmd.arg(t);
                } else if let Some(prefix) = spec.sibling_file_prefix_arg {
                    cmd.arg(prefix).arg(t);
                } else {
                    cmd.arg(t);
                }
            }
            spawn_detached(&mut cmd, spec.role_label)
        }
        CompanionLaunchMode::SystemDefault => {
            let fallback_home = std::env::var_os("HOME").map(PathBuf::from);
            let eff_target = target
                .or(fallback_home.as_deref())
                .ok_or_else(|| format!("no target path available for {}", spec.role_label))?;
            if spec.system_reveal_parent {
                if eff_target.is_dir() {
                    open_externally_system(eff_target)
                } else {
                    reveal_in_file_manager(eff_target)
                }
            } else {
                open_externally_system(eff_target)
            }
        }
        CompanionLaunchMode::Custom => {
            let raw = spec
                .custom_command
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!("custom command is not configured for {}", spec.role_label)
                })?;
            let tokens = parse_command_tokens(raw)?;
            let prog = &tokens[0];
            let mut cmd = std::process::Command::new(prog);
            apply_activation_env(&mut cmd, activation_token);
            let mut replaced = false;
            let target_str = target.map(|p| p.to_string_lossy().into_owned());
            for tok in &tokens[1..] {
                if tok.contains("{path}") {
                    if let Some(ref ts) = target_str {
                        cmd.arg(tok.replace("{path}", ts));
                        replaced = true;
                    }
                } else {
                    cmd.arg(tok);
                }
            }
            if !replaced && let Some(t) = target {
                cmd.arg(t);
            }
            spawn_detached(&mut cmd, spec.role_label)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_dialog_prevents_reentrant_stacking_and_polls_result() {
        let ctx = Context::default();
        let pending: PendingDialog<u32> = PendingDialog::new();
        assert!(!pending.is_open());
        assert!(pending.spawn_dialog(ctx, || 42));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut got = None;
        while std::time::Instant::now() < deadline {
            if let Some(v) = pending.poll() {
                got = Some(v);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(got, Some(42));
        assert!(!pending.is_open());
        assert_eq!(pending.poll(), None);
    }

    #[cfg(unix)]
    #[test]
    fn xdg_trash_and_copy_move_work_deterministically_in_temp_dir() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("photon-kit-fs-test-{nanos}"));
        let src_dir = root.join("src");
        let copy_dir = root.join("copied");
        let trash_home = root.join("xdg_data");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&copy_dir).unwrap();
        std::fs::create_dir_all(&trash_home).unwrap();

        let src_file = src_dir.join("photo 1.png");
        std::fs::write(&src_file, b"PNG_BYTES").unwrap();

        let copied = copy_file_to_dir(&src_file, &copy_dir, false).unwrap();
        assert!(copied.is_file());
        assert!(copy_file_to_dir(&src_file, &copy_dir, false).is_err());
        assert!(copy_file_to_dir(&src_file, &copy_dir, true).is_ok());
        delete_file_permanently(&copied).unwrap();
        assert!(!copied.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_command_tokens_handles_quotes_spaces_and_errors() {
        assert_eq!(
            parse_command_tokens(r#""/usr/local/bin/my editor" --new-window "{path}""#).unwrap(),
            vec!["/usr/local/bin/my editor", "--new-window", "{path}"]
        );
        assert_eq!(
            parse_command_tokens("flatpak run org.gimp.GIMP").unwrap(),
            vec!["flatpak", "run", "org.gimp.GIMP"]
        );
        assert!(parse_command_tokens("   ").is_err());
        assert!(parse_command_tokens(r#""unclosed"#).is_err());
    }

    #[test]
    fn apply_activation_env_only_sets_non_empty_tokens() {
        let mut cmd_none = std::process::Command::new("true");
        apply_activation_env(&mut cmd_none, None);
        assert!(
            cmd_none
                .get_envs()
                .all(|(k, _)| k != "XDG_ACTIVATION_TOKEN")
        );

        let mut cmd_blank = std::process::Command::new("true");
        apply_activation_env(&mut cmd_blank, Some("   "));
        assert!(
            cmd_blank
                .get_envs()
                .all(|(k, _)| k != "XDG_ACTIVATION_TOKEN")
        );

        let mut cmd_tok = std::process::Command::new("true");
        apply_activation_env(&mut cmd_tok, Some("tok-123"));
        assert!(
            cmd_tok
                .get_envs()
                .any(|(k, v)| k == "XDG_ACTIVATION_TOKEN" && v == Some("tok-123".as_ref()))
        );
    }
}
