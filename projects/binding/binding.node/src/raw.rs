//! Node-API C ABI 最小子集。
//!
//! 与 napi-sys 的做法一致：Unix 直接声明外部符号由宿主 Node 提供；
//! Windows 从当前进程模块解析导出，不要求额外的 `node.lib`。

#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]
#![allow(dead_code)]
#![allow(missing_docs)]

use std::ffi::{c_char, c_void};

#[repr(C)]
pub struct napi_env__ {
    _private: [u8; 0],
}
pub type napi_env = *mut napi_env__;

#[repr(C)]
pub struct napi_value__ {
    _private: [u8; 0],
}
pub type napi_value = *mut napi_value__;

#[repr(C)]
pub struct napi_ref__ {
    _private: [u8; 0],
}
pub type napi_ref = *mut napi_ref__;

#[repr(C)]
pub struct napi_handle_scope__ {
    _private: [u8; 0],
}
pub type napi_handle_scope = *mut napi_handle_scope__;

#[repr(C)]
pub struct napi_callback_info__ {
    _private: [u8; 0],
}
pub type napi_callback_info = *mut napi_callback_info__;

pub type napi_status = i32;
pub const NAPI_OK: napi_status = 0;

pub type napi_valuetype = i32;
pub const NAPI_UNDEFINED: napi_valuetype = 0;
pub const NAPI_NULL: napi_valuetype = 1;
pub const NAPI_BOOLEAN: napi_valuetype = 2;
pub const NAPI_NUMBER: napi_valuetype = 3;
pub const NAPI_STRING: napi_valuetype = 4;
pub const NAPI_OBJECT: napi_valuetype = 6;
pub const NAPI_FUNCTION: napi_valuetype = 7;

pub type napi_property_attributes = i32;
pub const NAPI_DEFAULT: napi_property_attributes = 0;
pub const NAPI_WRITABLE: napi_property_attributes = 1 << 0;
pub const NAPI_ENUMERABLE: napi_property_attributes = 1 << 1;
pub const NAPI_CONFIGURABLE: napi_property_attributes = 1 << 2;
/// 属性挂在类构造器而不是实例原型上（静态方法）。
pub const NAPI_STATIC: napi_property_attributes = 1 << 10;

pub type napi_callback = Option<unsafe extern "C" fn(env: napi_env, info: napi_callback_info) -> napi_value>;
pub type napi_finalize =
    Option<unsafe extern "C" fn(env: napi_env, finalize_data: *mut c_void, finalize_hint: *mut c_void)>;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct napi_property_descriptor {
    pub utf8name: *const c_char,
    pub name: napi_value,
    pub method: napi_callback,
    pub getter: napi_callback,
    pub setter: napi_callback,
    pub value: napi_value,
    pub attributes: napi_property_attributes,
    pub data: *mut c_void,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct napi_extended_error_info {
    pub error_message: *const c_char,
    pub engine_reserved: *mut c_void,
    pub engine_error_code: u32,
    pub error_code: napi_status,
}

impl napi_property_descriptor {
    /// 方法属性描述符的零值骨架。
    pub const fn method(name: *const c_char, callback: napi_callback) -> Self {
        Self {
            utf8name: name,
            name: std::ptr::null_mut(),
            method: callback,
            getter: None,
            setter: None,
            value: std::ptr::null_mut(),
            attributes: NAPI_WRITABLE | NAPI_ENUMERABLE | NAPI_CONFIGURABLE,
            data: std::ptr::null_mut(),
        }
    }
}

#[cfg(windows)]
fn resolve_symbol(name: &'static [u8]) -> usize {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;
    }
    // SAFETY: 传入空指针是文档规定的「当前进程主模块」查询。
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    // SAFETY: 符号名以 NUL 结尾且静态存活。
    let proc = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
    if proc.is_null() {
        let display = std::str::from_utf8(&name[..name.len().saturating_sub(1)]).unwrap_or("?");
        panic!("binding-node: Node-API symbol `{display}` not found in host process");
    }
    proc as usize
}

macro_rules! napi_fn {
    (fn $name:ident($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty;) => {
        #[cfg(not(windows))]
        unsafe extern "C" {
            pub fn $name($($arg: $ty),*) -> $ret;
        }

        #[cfg(windows)]
        pub unsafe fn $name($($arg: $ty),*) -> $ret {
            type FnPtr = unsafe extern "C" fn($($ty),*) -> $ret;
            static ADDR: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            let addr = *ADDR.get_or_init(|| {
                resolve_symbol(concat!(stringify!($name), "\0").as_bytes())
            });
            // SAFETY: 地址由 Node 宿主按同名 C 符号导出。
            let func: FnPtr = unsafe { std::mem::transmute(addr) };
            // SAFETY: 调用方保证参数满足 Node-API 合同。
            unsafe { func($($arg),*) }
        }
    };
}

napi_fn!(fn napi_get_undefined(env: napi_env, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_get_null(env: napi_env, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_get_global(env: napi_env, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_get_boolean(env: napi_env, value: bool, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_object(env: napi_env, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_array(env: napi_env, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_array_with_length(env: napi_env, length: usize, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_double(env: napi_env, value: f64, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_int32(env: napi_env, value: i32, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_uint32(env: napi_env, value: u32, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_int64(env: napi_env, value: i64, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_string_utf8(env: napi_env, str_: *const c_char, length: usize, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_create_string_latin1(env: napi_env, str_: *const c_char, length: usize, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_typeof(env: napi_env, value: napi_value, result: *mut napi_valuetype) -> napi_status;);
napi_fn!(fn napi_get_value_double(env: napi_env, value: napi_value, result: *mut f64) -> napi_status;);
napi_fn!(fn napi_get_value_int32(env: napi_env, value: napi_value, result: *mut i32) -> napi_status;);
napi_fn!(fn napi_get_value_uint32(env: napi_env, value: napi_value, result: *mut u32) -> napi_status;);
napi_fn!(fn napi_get_value_int64(env: napi_env, value: napi_value, result: *mut i64) -> napi_status;);
napi_fn!(fn napi_get_value_bool(env: napi_env, value: napi_value, result: *mut bool) -> napi_status;);
napi_fn!(fn napi_get_value_string_utf8(env: napi_env, value: napi_value, buf: *mut c_char, bufsize: usize, result: *mut usize) -> napi_status;);
napi_fn!(fn napi_coerce_to_string(env: napi_env, value: napi_value, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_is_array(env: napi_env, value: napi_value, result: *mut bool) -> napi_status;);
napi_fn!(fn napi_get_array_length(env: napi_env, value: napi_value, result: *mut u32) -> napi_status;);
napi_fn!(fn napi_get_element(env: napi_env, object: napi_value, index: u32, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_set_element(env: napi_env, object: napi_value, index: u32, value: napi_value) -> napi_status;);
napi_fn!(fn napi_get_property_names(env: napi_env, object: napi_value, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_get_property(env: napi_env, object: napi_value, key: napi_value, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_set_named_property(env: napi_env, object: napi_value, utf8name: *const c_char, value: napi_value) -> napi_status;);
napi_fn!(fn napi_has_named_property(env: napi_env, object: napi_value, utf8name: *const c_char, result: *mut bool) -> napi_status;);
napi_fn!(fn napi_get_named_property(env: napi_env, object: napi_value, utf8name: *const c_char, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_is_buffer(env: napi_env, value: napi_value, result: *mut bool) -> napi_status;);
napi_fn!(fn napi_create_buffer_copy(env: napi_env, length: usize, data: *const c_void, result_data: *mut *mut c_void, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_get_buffer_info(env: napi_env, value: napi_value, data: *mut *mut c_void, length: *mut usize) -> napi_status;);
napi_fn!(fn napi_define_class(env: napi_env, utf8name: *const c_char, length: usize, constructor: napi_callback, data: *mut c_void, property_count: usize, properties: *const napi_property_descriptor, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_define_properties(env: napi_env, object: napi_value, property_count: usize, properties: *const napi_property_descriptor) -> napi_status;);
napi_fn!(fn napi_get_cb_info(env: napi_env, cbinfo: napi_callback_info, argc: *mut usize, argv: *mut napi_value, this_arg: *mut napi_value, data: *mut *mut c_void) -> napi_status;);
napi_fn!(fn napi_get_new_target(env: napi_env, cbinfo: napi_callback_info, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_new_instance(env: napi_env, constructor: napi_value, argc: usize, argv: *const napi_value, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_wrap(env: napi_env, js_object: napi_value, native_object: *mut c_void, finalize_cb: napi_finalize, finalize_hint: *mut c_void, result: *mut napi_ref) -> napi_status;);
napi_fn!(fn napi_unwrap(env: napi_env, js_object: napi_value, result: *mut *mut c_void) -> napi_status;);
napi_fn!(fn napi_create_reference(env: napi_env, value: napi_value, initial_refcount: u32, result: *mut napi_ref) -> napi_status;);
napi_fn!(fn napi_get_reference_value(env: napi_env, reference: napi_ref, result: *mut napi_value) -> napi_status;);
napi_fn!(fn napi_delete_reference(env: napi_env, reference: napi_ref) -> napi_status;);
napi_fn!(fn napi_add_finalizer(env: napi_env, js_object: napi_value, native_object: *mut c_void, finalize_cb: napi_finalize, finalize_hint: *mut c_void, result: *mut napi_ref) -> napi_status;);
napi_fn!(fn napi_throw(env: napi_env, error: napi_value) -> napi_status;);
napi_fn!(fn napi_throw_error(env: napi_env, code: *const c_char, msg: *const c_char) -> napi_status;);
napi_fn!(fn napi_throw_type_error(env: napi_env, code: *const c_char, msg: *const c_char) -> napi_status;);
napi_fn!(fn napi_is_exception_pending(env: napi_env, result: *mut bool) -> napi_status;);
napi_fn!(fn napi_open_handle_scope(env: napi_env, result: *mut napi_handle_scope) -> napi_status;);
napi_fn!(fn napi_close_handle_scope(env: napi_env, scope: napi_handle_scope) -> napi_status;);
napi_fn!(fn napi_get_version(env: napi_env, result: *mut u32) -> napi_status;);
napi_fn!(fn napi_get_last_error_info(env: napi_env, result: *mut *const napi_extended_error_info) -> napi_status;);
