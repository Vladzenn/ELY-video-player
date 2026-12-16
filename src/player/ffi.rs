//! Minimal dynamic bindings to the libmpv C API.
//!
//! libmpv is loaded at runtime with `libloading` so the build does not need import
//! libraries and packaged builds can ship `libmpv-2.dll` next to the executable.
#![allow(dead_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::path::PathBuf;

use libloading::Library;

pub type MpvHandle = *mut c_void;
pub type MpvRenderContext = *mut c_void;

// mpv_format values (mpv/client.h)
pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;
pub const MPV_FORMAT_NODE: c_int = 6;
pub const MPV_FORMAT_NODE_ARRAY: c_int = 7;
pub const MPV_FORMAT_NODE_MAP: c_int = 8;

// mpv_event_id values (mpv/client.h)
pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_LOG_MESSAGE: c_int = 2;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_IDLE: c_int = 11;
pub const MPV_EVENT_TICK: c_int = 14;
pub const MPV_EVENT_CLIENT_MESSAGE: c_int = 16;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_AUDIO_RECONFIG: c_int = 18;
pub const MPV_EVENT_SEEK: c_int = 20;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;
pub const MPV_EVENT_QUEUE_OVERFLOW: c_int = 24;

// mpv_end_file_reason values (mpv/client.h)
pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_STOP: c_int = 2;
pub const MPV_END_FILE_REASON_QUIT: c_int = 3;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;
pub const MPV_END_FILE_REASON_REDIRECT: c_int = 5;

// Render API values (mpv/render.h and mpv/render_gl.h)
pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventLogMessage {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

#[repr(C)]
pub struct MpvEventStartFile {
    pub playlist_entry_id: i64,
}

#[repr(C)]
pub struct MpvEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union MpvNodeUnion {
    pub string: *mut c_char,
    pub flag: c_int,
    pub int64: i64,
    pub double_: f64,
    pub list: *mut MpvNodeList,
    pub ba: *mut c_void,
}

#[repr(C)]
pub struct MpvNode {
    pub u: MpvNodeUnion,
    pub format: c_int,
}

#[repr(C)]
pub struct MpvNodeList {
    pub num: c_int,
    pub values: *mut MpvNode,
    pub keys: *mut *mut c_char,
}

#[repr(C)]
pub struct MpvRenderParam {
    pub rtype: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlInitParams {
    pub get_proc_address:
        Option<unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub type RenderUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);
pub type WakeupFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

type FnCreate = unsafe extern "C" fn() -> MpvHandle;
type FnInitialize = unsafe extern "C" fn(ctx: MpvHandle) -> c_int;
type FnTerminateDestroy = unsafe extern "C" fn(ctx: MpvHandle);
type FnSetOptionString =
    unsafe extern "C" fn(ctx: MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
type FnGetProperty = unsafe extern "C" fn(
    ctx: MpvHandle,
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
) -> c_int;
type FnSetProperty = unsafe extern "C" fn(
    ctx: MpvHandle,
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
) -> c_int;
type FnSetPropertyString =
    unsafe extern "C" fn(ctx: MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
type FnGetPropertyString = unsafe extern "C" fn(ctx: MpvHandle, name: *const c_char) -> *mut c_char;
type FnFree = unsafe extern "C" fn(data: *mut c_void);
type FnCommand = unsafe extern "C" fn(ctx: MpvHandle, args: *const *const c_char) -> c_int;
type FnObserveProperty = unsafe extern "C" fn(
    ctx: MpvHandle,
    reply_userdata: u64,
    name: *const c_char,
    format: c_int,
) -> c_int;
type FnSetWakeupCallback =
    unsafe extern "C" fn(ctx: MpvHandle, callback: Option<WakeupFn>, callback_ctx: *mut c_void);
type FnRequestLogMessages = unsafe extern "C" fn(ctx: MpvHandle, min_level: *const c_char) -> c_int;
type FnWaitEvent = unsafe extern "C" fn(ctx: MpvHandle, timeout: f64) -> *const MpvEvent;
type FnErrorString = unsafe extern "C" fn(error: c_int) -> *const c_char;
type FnFreeNodeContents = unsafe extern "C" fn(node: *mut MpvNode);
type FnClientApiVersion = unsafe extern "C" fn() -> c_ulong;
type FnRenderContextCreate = unsafe extern "C" fn(
    res: *mut MpvRenderContext,
    mpv: MpvHandle,
    params: *mut MpvRenderParam,
) -> c_int;
type FnRenderContextSetUpdateCallback = unsafe extern "C" fn(
    ctx: MpvRenderContext,
    callback: Option<RenderUpdateFn>,
    callback_ctx: *mut c_void,
);
type FnRenderContextUpdate = unsafe extern "C" fn(ctx: MpvRenderContext) -> u64;
type FnRenderContextRender =
    unsafe extern "C" fn(ctx: MpvRenderContext, params: *mut MpvRenderParam) -> c_int;
type FnRenderContextFree = unsafe extern "C" fn(ctx: MpvRenderContext);

/// Owned dynamic library plus resolved mpv symbols.
pub struct MpvApi {
    _library: Library,
    pub create: FnCreate,
    pub initialize: FnInitialize,
    pub terminate_destroy: FnTerminateDestroy,
    pub set_option_string: FnSetOptionString,
    pub get_property: FnGetProperty,
    pub set_property: FnSetProperty,
    pub set_property_string: FnSetPropertyString,
    pub get_property_string: FnGetPropertyString,
    pub free: FnFree,
    pub command: FnCommand,
    pub observe_property: FnObserveProperty,
    pub set_wakeup_callback: FnSetWakeupCallback,
    pub request_log_messages: FnRequestLogMessages,
    pub wait_event: FnWaitEvent,
    pub error_string: FnErrorString,
    pub free_node_contents: FnFreeNodeContents,
    pub client_api_version: FnClientApiVersion,
    pub render_context_create: FnRenderContextCreate,
    pub render_context_set_update_callback: FnRenderContextSetUpdateCallback,
    pub render_context_update: FnRenderContextUpdate,
    pub render_context_render: FnRenderContextRender,
    pub render_context_free: FnRenderContextFree,
    pub library_path: PathBuf,
}

impl MpvApi {
    pub fn load() -> Result<Self, String> {
        let path = find_libmpv().ok_or_else(|| {
            "libmpv-2.dll was not found. Run scripts\\fetch-libmpv.ps1, or place libmpv-2.dll next to ely-video-player.exe.".to_owned()
        })?;

        // SAFETY: Loading the bundled library executes its initialisers. We only try
        // explicit candidate paths rather than relying on the current directory.
        let library = unsafe { Library::new(&path) }
            .map_err(|e| format!("Could not load {}: {e}", path.display()))?;

        macro_rules! load_sym {
            ($name:literal, $ty:ty) => {{
                // SAFETY: The symbol name and signature match the mpv C API (client.h / render.h).
                let symbol: libloading::Symbol<'_, $ty> =
                    unsafe { library.get($name) }.map_err(|e| {
                        format!(
                            "{} is missing required symbol {}: {e}",
                            path.display(),
                            String::from_utf8_lossy($name)
                        )
                    })?;
                *symbol
            }};
        }

        Ok(Self {
            create: load_sym!(b"mpv_create\0", FnCreate),
            initialize: load_sym!(b"mpv_initialize\0", FnInitialize),
            terminate_destroy: load_sym!(b"mpv_terminate_destroy\0", FnTerminateDestroy),
            set_option_string: load_sym!(b"mpv_set_option_string\0", FnSetOptionString),
            get_property: load_sym!(b"mpv_get_property\0", FnGetProperty),
            set_property: load_sym!(b"mpv_set_property\0", FnSetProperty),
            set_property_string: load_sym!(b"mpv_set_property_string\0", FnSetPropertyString),
            get_property_string: load_sym!(b"mpv_get_property_string\0", FnGetPropertyString),
            free: load_sym!(b"mpv_free\0", FnFree),
            command: load_sym!(b"mpv_command\0", FnCommand),
            observe_property: load_sym!(b"mpv_observe_property\0", FnObserveProperty),
            set_wakeup_callback: load_sym!(b"mpv_set_wakeup_callback\0", FnSetWakeupCallback),
            request_log_messages: load_sym!(b"mpv_request_log_messages\0", FnRequestLogMessages),
            wait_event: load_sym!(b"mpv_wait_event\0", FnWaitEvent),
            error_string: load_sym!(b"mpv_error_string\0", FnErrorString),
            free_node_contents: load_sym!(b"mpv_free_node_contents\0", FnFreeNodeContents),
            client_api_version: load_sym!(b"mpv_client_api_version\0", FnClientApiVersion),
            render_context_create: load_sym!(b"mpv_render_context_create\0", FnRenderContextCreate),
            render_context_set_update_callback: load_sym!(
                b"mpv_render_context_set_update_callback\0",
                FnRenderContextSetUpdateCallback
            ),
            render_context_update: load_sym!(b"mpv_render_context_update\0", FnRenderContextUpdate),
            render_context_render: load_sym!(b"mpv_render_context_render\0", FnRenderContextRender),
            render_context_free: load_sym!(b"mpv_render_context_free\0", FnRenderContextFree),
            _library: library,
            library_path: path,
        })
    }

    pub fn error_string(&self, code: c_int) -> String {
        if code >= 0 {
            return "ok".to_owned();
        }
        // SAFETY: mpv_error_string always returns a valid static NUL-terminated string.
        unsafe {
            let ptr = (self.error_string)(code);
            if ptr.is_null() {
                format!("mpv error {code}")
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }
}

fn find_libmpv() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ELY_LIBMPV_PATH") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("libmpv-2.dll"));
            candidates.push(dir.join("vendor").join("libmpv").join("libmpv-2.dll"));
        }
        // Development checkouts: target/debug/ely-video-player.exe -> <repo>/vendor/libmpv
        for ancestor in exe.ancestors().skip(1).take(6) {
            candidates.push(ancestor.join("vendor").join("libmpv").join("libmpv-2.dll"));
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("vendor").join("libmpv").join("libmpv-2.dll"));
        candidates.push(cwd.join("libmpv-2.dll"));
    }

    candidates.into_iter().find(|path| path.is_file())
}

/// Converts a JSON-like mpv node tree into an owned Rust value.
#[derive(Debug, Clone, PartialEq)]
pub enum MpvValue {
    None,
    Flag(bool),
    Int(i64),
    Double(f64),
    String(String),
    Array(Vec<MpvValue>),
    Map(Vec<(String, MpvValue)>),
    Unknown,
}

impl MpvValue {
    pub fn get(&self, key: &str) -> Option<&MpvValue> {
        match self {
            MpvValue::Map(entries) => entries
                .iter()
                .find(|(entry_key, _)| entry_key == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[MpvValue]> {
        match self {
            MpvValue::Array(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            MpvValue::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            MpvValue::Flag(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            MpvValue::Int(value) => Some(*value),
            MpvValue::Double(value) => Some(*value as i64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            MpvValue::Double(value) => Some(*value),
            MpvValue::Int(value) => Some(*value as f64),
            _ => None,
        }
    }
}

/// Converts an `mpv_node` to an owned [`MpvValue`]. The node must still be alive.
///
/// # Safety
/// `node` must point to a valid mpv node (and its nested lists) for the duration of the call.
pub unsafe fn node_to_value(node: &MpvNode) -> MpvValue {
    match node.format {
        MPV_FORMAT_STRING => {
            let ptr = unsafe { node.u.string };
            if ptr.is_null() {
                MpvValue::None
            } else {
                MpvValue::String(
                    unsafe { CStr::from_ptr(ptr) }
                        .to_string_lossy()
                        .into_owned(),
                )
            }
        }
        MPV_FORMAT_FLAG => MpvValue::Flag(unsafe { node.u.flag } != 0),
        MPV_FORMAT_INT64 => MpvValue::Int(unsafe { node.u.int64 }),
        MPV_FORMAT_DOUBLE => MpvValue::Double(unsafe { node.u.double_ }),
        MPV_FORMAT_NODE_ARRAY | MPV_FORMAT_NODE_MAP => {
            let list = unsafe { node.u.list };
            if list.is_null() {
                return MpvValue::None;
            }
            let list = unsafe { &*list };
            if list.num <= 0 || list.values.is_null() {
                return if node.format == MPV_FORMAT_NODE_ARRAY {
                    MpvValue::Array(Vec::new())
                } else {
                    MpvValue::Map(Vec::new())
                };
            }
            let count = list.num as usize;
            let values = unsafe { std::slice::from_raw_parts(list.values, count) };
            if node.format == MPV_FORMAT_NODE_ARRAY {
                MpvValue::Array(
                    values
                        .iter()
                        .map(|value| unsafe { node_to_value(value) })
                        .collect(),
                )
            } else if list.keys.is_null() {
                MpvValue::Map(Vec::new())
            } else {
                let keys = unsafe { std::slice::from_raw_parts(list.keys, count) };
                let entries = keys
                    .iter()
                    .zip(values.iter())
                    .map(|(key, value)| {
                        let key = if key.is_null() {
                            String::new()
                        } else {
                            unsafe { CStr::from_ptr(*key) }
                                .to_string_lossy()
                                .into_owned()
                        };
                        (key, unsafe { node_to_value(value) })
                    })
                    .collect();
                MpvValue::Map(entries)
            }
        }
        MPV_FORMAT_NONE => MpvValue::None,
        _ => MpvValue::Unknown,
    }
}

pub fn cstring(value: &str) -> Result<CString, String> {
    CString::new(value).map_err(|_| format!("value contains a NUL byte: {value:?}"))
}
