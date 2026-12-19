//! Node-API 共享绑定层。
//!
//! 只实现 VMZ 原生加注实际使用的稳定 C ABI 子集；不依赖 napi-rs / napi-sys。
//! 普通 Boost crate 不引用本 crate，只有 Node 宿主加注 crate 引用它。

#![deny(missing_docs)]

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fmt::{Display, Formatter};
use std::ops::Deref;
use std::sync::Mutex;

pub mod raw;

pub use binding_node_macro::napi;

/// 绑定层错误；跨 FFI 前由回调转成 JS 异常。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// 以稳定消息构造错误（旧 `napi::Error::from_reason` 合同）。
    pub fn from_reason(message: impl Into<String>) -> Self {
        Self { message: message.into() }
    }

    /// 错误消息文本。
    pub fn reason(&self) -> &str {
        &self.message
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// 绑定层结果别名。
pub type Result<T> = std::result::Result<T, Error>;

/// 传给 JS 的二进制缓冲（`Buffer`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buffer(Vec<u8>);

impl From<Vec<u8>> for Buffer {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl From<&[u8]> for Buffer {
    fn from(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }
}

impl Deref for Buffer {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<[u8]> for Buffer {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Buffer {
    /// 取出底层字节。
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

/// `napi_env` 的轻量包装。
#[derive(Copy, Clone)]
pub struct Env(raw::napi_env);

impl Env {
    /// 从裸环境指针构造。
    pub fn from_raw(raw: raw::napi_env) -> Self {
        Self(raw)
    }

    /// 裸环境指针。
    pub fn raw(self) -> raw::napi_env {
        self.0
    }

    /// JS `undefined`。
    pub fn undefined(self) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: env 由 Node 提供，out 为有效栈地址。
        check(unsafe { raw::napi_get_undefined(self.0, &mut out) }, "get undefined")?;
        Ok(Value(out))
    }

    /// JS `null`。
    pub fn null(self) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: 同上。
        check(unsafe { raw::napi_get_null(self.0, &mut out) }, "get null")?;
        Ok(Value(out))
    }

    /// 抛出一个 JS `Error`。
    pub fn throw_error(self, message: &str) -> Result<()> {
        let msg = to_c_string(message)?;
        // SAFETY: 消息在调用期间存活；code 传空指针表示不附加错误码。
        check(unsafe { raw::napi_throw_error(self.0, std::ptr::null(), msg.as_ptr()) }, "throw error")
    }

    /// 节点支持的最高 Node-API 版本。
    pub fn version(self) -> Result<u32> {
        let mut version = 0;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_version(self.0, &mut version) }, "get version")?;
        Ok(version)
    }
}

/// JS 值句柄（在回调作用域内有效）。
#[derive(Copy, Clone)]
pub struct Value(raw::napi_value);

impl Value {
    /// 从裸指针包装。
    pub fn from_raw(raw: raw::napi_value) -> Self {
        Self(raw)
    }

    /// 裸值指针。
    pub fn raw(self) -> raw::napi_value {
        self.0
    }
}

/// `Err(Error)` 时按状态码生成稳定诊断。
pub fn check(status: raw::napi_status, action: &str) -> Result<()> {
    if status == raw::NAPI_OK {
        Ok(())
    } else {
        Err(Error::from_reason(format!("Node-API {action} failed (status {status})")))
    }
}

fn to_c_string(text: &str) -> Result<CString> {
    CString::new(text).map_err(|_| Error::from_reason("string contains interior NUL byte"))
}

/// 把 Rust 值转换成 JS 值。
pub trait ToNapi {
    /// 完成转换。
    fn to_napi(&self, env: Env) -> Result<Value>;
}

/// 把 JS 值转换成 Rust 值。
pub trait FromNapi: Sized {
    /// 完成转换。
    fn from_napi(env: Env, value: Value) -> Result<Self>;
}

impl ToNapi for Value {
    fn to_napi(&self, _env: Env) -> Result<Value> {
        Ok(*self)
    }
}

impl ToNapi for () {
    fn to_napi(&self, env: Env) -> Result<Value> {
        env.undefined()
    }
}

impl ToNapi for bool {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_boolean(env.raw(), *self, &mut out) }, "create boolean")?;
        Ok(Value(out))
    }
}

impl FromNapi for bool {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut out = false;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_value_bool(env.raw(), value.raw(), &mut out) }, "read boolean")
            .map_err(|_| Error::from_reason("expected boolean"))?;
        Ok(out)
    }
}

impl ToNapi for u32 {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_create_uint32(env.raw(), *self, &mut out) }, "create uint32")?;
        Ok(Value(out))
    }
}

impl FromNapi for u32 {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut out = 0u32;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_value_uint32(env.raw(), value.raw(), &mut out) }, "read uint32")
            .map_err(|_| Error::from_reason("expected unsigned 32-bit integer"))?;
        Ok(out)
    }
}

impl ToNapi for i32 {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_create_int32(env.raw(), *self, &mut out) }, "create int32")?;
        Ok(Value(out))
    }
}

impl FromNapi for i32 {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut out = 0i32;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_value_int32(env.raw(), value.raw(), &mut out) }, "read int32")
            .map_err(|_| Error::from_reason("expected signed 32-bit integer"))?;
        Ok(out)
    }
}

impl ToNapi for i64 {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_create_int64(env.raw(), *self, &mut out) }, "create int64")?;
        Ok(Value(out))
    }
}

impl FromNapi for i64 {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut out = 0i64;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_value_int64(env.raw(), value.raw(), &mut out) }, "read int64")
            .map_err(|_| Error::from_reason("expected signed 64-bit integer"))?;
        Ok(out)
    }
}

impl ToNapi for f64 {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_create_double(env.raw(), *self, &mut out) }, "create double")?;
        Ok(Value(out))
    }
}

impl FromNapi for f64 {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut out = 0f64;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_value_double(env.raw(), value.raw(), &mut out) }, "read double")
            .map_err(|_| Error::from_reason("expected number"))?;
        Ok(out)
    }
}

impl ToNapi for str {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        // SAFETY: 切片在调用期间存活。
        check(
            unsafe { raw::napi_create_string_utf8(env.raw(), self.as_ptr().cast(), self.len(), &mut out) },
            "create string",
        )?;
        Ok(Value(out))
    }
}

impl ToNapi for String {
    fn to_napi(&self, env: Env) -> Result<Value> {
        self.as_str().to_napi(env)
    }
}

impl FromNapi for String {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut len = 0usize;
        // SAFETY: 空缓冲查询字节长度是 Node-API 文档用法。
        check(
            unsafe {
                raw::napi_get_value_string_utf8(env.raw(), value.raw(), std::ptr::null_mut(), 0, &mut len)
            },
            "measure string",
        )
        .map_err(|_| Error::from_reason("expected string"))?;
        let mut buf = vec![0u8; len + 1];
        // SAFETY: 缓冲区长度与查询一致。
        check(
            unsafe {
                raw::napi_get_value_string_utf8(env.raw(), value.raw(), buf.as_mut_ptr().cast(), buf.len(), &mut len)
            },
            "read string",
        )?;
        buf.truncate(len);
        String::from_utf8(buf).map_err(|_| Error::from_reason("string is not valid UTF-8"))
    }
}

impl<T: ToNapi> ToNapi for Option<T> {
    fn to_napi(&self, env: Env) -> Result<Value> {
        match self {
            Some(value) => value.to_napi(env),
            None => env.null(),
        }
    }
}

impl<T: FromNapi> FromNapi for Option<T> {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut kind = 0;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_typeof(env.raw(), value.raw(), &mut kind) }, "typeof")?;
        if kind == raw::NAPI_UNDEFINED || kind == raw::NAPI_NULL {
            Ok(None)
        } else {
            T::from_napi(env, value).map(Some)
        }
    }
}

impl<T: ToNapi> ToNapi for Vec<T> {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut array = std::ptr::null_mut();
        // SAFETY: 有效栈地址。
        check(
            unsafe { raw::napi_create_array_with_length(env.raw(), self.len(), &mut array) },
            "create array",
        )?;
        for (index, item) in self.iter().enumerate() {
            let value = item.to_napi(env)?;
            // SAFETY: array 为刚创建的数组，索引在范围内。
            check(
                unsafe { raw::napi_set_element(env.raw(), array, index as u32, value.raw()) },
                "set array element",
            )?;
        }
        Ok(Value(array))
    }
}

impl<T: FromNapi> FromNapi for Vec<T> {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut is_array = false;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_is_array(env.raw(), value.raw(), &mut is_array) }, "is array")?;
        if !is_array {
            return Err(Error::from_reason("expected array"));
        }
        let mut len = 0u32;
        // SAFETY: 有效栈地址。
        check(unsafe { raw::napi_get_array_length(env.raw(), value.raw(), &mut len) }, "array length")?;
        let mut out = Vec::with_capacity(len as usize);
        for index in 0..len {
            let mut element = std::ptr::null_mut();
            // SAFETY: 有效栈地址。
            check(
                unsafe { raw::napi_get_element(env.raw(), value.raw(), index, &mut element) },
                "get array element",
            )?;
            out.push(T::from_napi(env, Value(element))?);
        }
        Ok(out)
    }
}

impl ToNapi for BTreeMap<String, String> {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut object = std::ptr::null_mut();
        check(unsafe { raw::napi_create_object(env.raw(), &mut object) }, "create object")?;
        for (key, value) in self {
            let c_key = to_c_string(key)?;
            let c_value = value.to_napi(env)?;
            check(
                unsafe { raw::napi_set_named_property(env.raw(), object, c_key.as_ptr(), c_value.raw()) },
                "set named property",
            )?;
        }
        Ok(Value(object))
    }
}

impl FromNapi for BTreeMap<String, String> {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut names = std::ptr::null_mut();
        check(
            unsafe { raw::napi_get_property_names(env.raw(), value.raw(), &mut names) },
            "get property names",
        )?;
        let keys = Vec::<String>::from_napi(env, Value(names))?;
        let mut out = BTreeMap::new();
        for key in keys {
            let mut prop = std::ptr::null_mut();
            let key_value = key.to_napi(env)?;
            check(
                unsafe { raw::napi_get_property(env.raw(), value.raw(), key_value.raw(), &mut prop) },
                "get property",
            )?;
            let text = String::from_napi(env, Value(prop)).map_err(|_| {
                Error::from_reason(format!("property `{key}` must be a string"))
            })?;
            out.insert(key, text);
        }
        Ok(out)
    }
}

impl ToNapi for Buffer {
    fn to_napi(&self, env: Env) -> Result<Value> {
        let mut out = std::ptr::null_mut();
        let mut data = std::ptr::null_mut();
        // SAFETY: 字节切片在调用期间存活，Node 复制内容。
        check(
            unsafe {
                raw::napi_create_buffer_copy(env.raw(), self.0.len(), self.0.as_ptr().cast(), &mut data, &mut out)
            },
            "create buffer",
        )?;
        Ok(Value(out))
    }
}

impl FromNapi for Buffer {
    fn from_napi(env: Env, value: Value) -> Result<Self> {
        let mut is_buffer = false;
        check(unsafe { raw::napi_is_buffer(env.raw(), value.raw(), &mut is_buffer) }, "is buffer")?;
        if !is_buffer {
            return Err(Error::from_reason("expected Buffer"));
        }
        let mut data = std::ptr::null_mut();
        let mut len = 0usize;
        check(
            unsafe { raw::napi_get_buffer_info(env.raw(), value.raw(), &mut data, &mut len) },
            "buffer info",
        )?;
        let bytes = if len == 0 {
            Vec::new()
        } else {
            // SAFETY: Node-API 保证 data 指向 len 字节的有效缓冲区。
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec()
        };
        Ok(Self(bytes))
    }
}

// ---------------------------------------------------------------------------
// 注册表与模块导出
// ---------------------------------------------------------------------------

/// 模块顶层函数描述。
#[derive(Clone, Copy)]
pub struct FunctionEntry {
    /// JS 导出名（不含结尾 NUL）。
    pub name: &'static str,
    /// 回调。
    pub callback: raw::napi_callback,
}

/// 类方法描述。
#[derive(Clone, Copy)]
pub struct MethodEntry {
    /// JS 方法名（不含结尾 NUL）。
    pub name: &'static str,
    /// 回调。
    pub callback: raw::napi_callback,
    /// 是否挂在类构造器上（静态方法）。
    pub is_static: bool,
}

/// 类描述。
pub struct ClassEntry {
    /// JS 类名。
    pub name: &'static str,
    /// 构造函数回调；没有工厂时 `None`。
    pub constructor: raw::napi_callback,
    /// 实例方法与静态方法。
    pub methods: Vec<MethodEntry>,
}

impl ClassEntry {
    fn new(name: &'static str) -> Self {
        Self { name, constructor: None, methods: Vec::new() }
    }
}

#[derive(Default)]
struct Registry {
    functions: Vec<FunctionEntry>,
    classes: Vec<ClassEntry>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn with_registry<T>(visit: impl FnOnce(&mut Registry) -> T) -> T {
    let mut guard = REGISTRY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let registry = guard.get_or_insert_with(|| Registry { functions: Vec::new(), classes: Vec::new() });
    visit(registry)
}

impl Registry {
    fn class_mut(&mut self, name: &'static str) -> &mut ClassEntry {
        if let Some(index) = self.classes.iter().position(|entry| entry.name == name) {
            return &mut self.classes[index];
        }
        self.classes.push(ClassEntry::new(name));
        let last = self.classes.len() - 1;
        &mut self.classes[last]
    }
}

/// 由宏的加载构造函数调用：登记模块函数。
pub fn register_function(name: &'static str, callback: raw::napi_callback) {
    with_registry(|registry| {
        if registry.functions.iter().any(|entry| entry.name == name) {
            return;
        }
        registry.functions.push(FunctionEntry { name, callback });
    });
}

/// 由宏的加载构造函数调用：登记类与/或构造函数。
pub fn register_class(name: &'static str, constructor: raw::napi_callback) {
    with_registry(|registry| {
        let class = registry.class_mut(name);
        if constructor.is_some() {
            class.constructor = constructor;
        }
    });
}

/// 由宏的加载构造函数调用：登记类方法。
pub fn register_method(class_name: &'static str, method: MethodEntry) {
    with_registry(|registry| {
        let class = registry.class_mut(class_name);
        if class.methods.iter().any(|entry| entry.name == method.name && entry.is_static == method.is_static) {
            return;
        }
        class.methods.push(method);
    });
}

use raw::napi_property_descriptor;

/// 模块初始化入口：Node 加载加注时调用。
///
/// # Safety
///
/// `env` 与 `exports` 必须是 Node-API 传入的有效句柄。
pub unsafe fn register_module(env: raw::napi_env, exports: raw::napi_value) -> raw::napi_value {
    let env = Env::from_raw(env);
    let functions = with_registry(|registry| registry.functions.clone());
    let classes = with_registry(|registry| {
        registry
            .classes
            .iter()
            .map(|class| ClassEntry {
                name: class.name,
                constructor: class.constructor,
                methods: class.methods.clone(),
            })
            .collect::<Vec<_>>()
    });

    let mut keepalive: Vec<CString> = Vec::new();
    let mut descriptors: Vec<napi_property_descriptor> = Vec::new();
    for function in functions {
        let c_name = match to_c_string(function.name) {
            Ok(name) => name,
            Err(_) => continue,
        };
        let mut descriptor = napi_property_descriptor::method(c_name.as_ptr(), function.callback);
        descriptor.attributes |= raw::NAPI_WRITABLE | raw::NAPI_ENUMERABLE | raw::NAPI_CONFIGURABLE;
        keepalive.push(c_name);
        descriptors.push(descriptor);
    }
    if !descriptors.is_empty()
        && check(
            unsafe { raw::napi_define_properties(env.raw(), exports, descriptors.len(), descriptors.as_ptr()) },
            "define module functions",
        )
        .is_err()
    {
        return std::ptr::null_mut();
    }

    for class in classes {
        let class_name = match to_c_string(class.name) {
            Ok(name) => name,
            Err(_) => continue,
        };
        let mut class_names: Vec<CString> = Vec::new();
        let mut methods: Vec<napi_property_descriptor> = Vec::new();
        for method in class.methods {
            let c_name = match to_c_string(method.name) {
                Ok(name) => name,
                Err(_) => continue,
            };
            let mut descriptor = napi_property_descriptor::method(c_name.as_ptr(), method.callback);
            if method.is_static {
                descriptor.attributes |= raw::NAPI_STATIC;
            }
            class_names.push(c_name);
            methods.push(descriptor);
        }
        let mut constructor_value = std::ptr::null_mut();
        let ok = check(
            unsafe {
                raw::napi_define_class(
                    env.raw(),
                    class_name.as_ptr(),
                    class.name.len(),
                    class.constructor,
                    std::ptr::null_mut(),
                    methods.len(),
                    methods.as_ptr(),
                    &mut constructor_value,
                )
            },
            "define class",
        )
        .is_ok();
        if !ok {
            return std::ptr::null_mut();
        }
        if check(
            unsafe { raw::napi_set_named_property(env.raw(), exports, class_name.as_ptr(), constructor_value) },
            "export class",
        )
        .is_err()
        {
            return std::ptr::null_mut();
        }
        keepalive.push(class_name);
        keepalive.extend(class_names);
    }
    drop(keepalive);
    exports
}

/// 在加注 crate 根部调用一次，导出 Node 模块入口符号。
#[macro_export]
macro_rules! export_module {
    () => {
        #[allow(missing_docs)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn napi_register_module_v1(
            env: $crate::__private::raw::napi_env,
            exports: $crate::__private::raw::napi_value,
        ) -> $crate::__private::raw::napi_value {
            // SAFETY: Node-API 保证 env 与 exports 在模块初始化期间有效。
            unsafe { $crate::__private::register_module(env, exports) }
        }
    };
}

/// 宏展开与运行时的内部接口；不属于稳定公共 API。
pub mod __private {
    pub use crate::raw;
    pub use crate::{Env, Error, FromNapi, Result, ToNapi, Value};
    use crate::check;
    pub use std::collections::BTreeMap;
    pub use std::panic::{AssertUnwindSafe, catch_unwind};
    pub use std::sync::atomic::{AtomicUsize, Ordering};

    pub use crate::{register_class, register_function, register_method, register_module, FunctionEntry, MethodEntry};

    /// 宏生成的注册函数引用此段符号，保证加载时执行。
    #[macro_export]
    macro_rules! __binding_node_ctor {
        ($name:ident = $func:ident) => {
            #[used]
            #[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
            #[cfg_attr(target_os = "windows", unsafe(link_section = ".CRT$XCU"))]
            #[cfg_attr(
                not(any(target_os = "macos", target_os = "windows")),
                unsafe(link_section = ".init_array")
            )]
            static $name: unsafe extern "C" fn() = $func;
        };
    }

    /// 把 Rust 结果转成回调返回值；错误转 JS 异常并返回空指针。
    pub unsafe fn finish<T: ToNapi>(env: Env, result: Result<T>) -> raw::napi_value {
        match result {
            Ok(value) => match value.to_napi(env) {
                Ok(value) => value.raw(),
                Err(error) => {
                    let _ = env.throw_error(&error.to_string());
                    std::ptr::null_mut()
                }
            },
            Err(error) => {
                let _ = env.throw_error(&error.to_string());
                std::ptr::null_mut()
            }
        }
    }

    /// 构造调用参数数组；不足的参数补 `undefined`。
    pub unsafe fn callback_args(
        env: Env,
        info: raw::napi_callback_info,
        expected: usize,
    ) -> Result<(Vec<Value>, Value)> {
        let capacity = expected + 1;
        let mut argv: Vec<raw::napi_value> = vec![std::ptr::null_mut(); capacity];
        let mut argc = capacity;
        let mut this = std::ptr::null_mut();
        let status = unsafe {
            raw::napi_get_cb_info(
                env.raw(),
                info,
                &mut argc,
                if capacity == 0 { std::ptr::null_mut() } else { argv.as_mut_ptr() },
                &mut this,
                std::ptr::null_mut(),
            )
        };
        check(status, "get callback info")?;
        let undefined = env.undefined()?;
        let mut out = Vec::with_capacity(expected);
        for index in 0..expected {
            let value = if index < argc && index < capacity && !argv[index].is_null() {
                Value(argv[index])
            } else {
                undefined
            };
            out.push(value);
        }
        Ok((out, Value(this)))
    }

    /// 取出原生对象指针。
    pub unsafe fn unwrap_native<T>(env: Env, this: Value) -> Result<*mut T> {
        let mut ptr = std::ptr::null_mut();
        check(unsafe { raw::napi_unwrap(env.raw(), this.raw(), &mut ptr) }, "unwrap native")?;
        if ptr.is_null() {
            return Err(Error::from_reason("native object is detached"));
        }
        Ok(ptr.cast())
    }

    /// 给 JS 对象挂上原生指针与析构函数。
    pub unsafe fn wrap_native<T>(env: Env, object: Value, native: Box<T>) -> Result<()> {
        unsafe extern "C" fn finalize<T>(_env: raw::napi_env, data: *mut std::ffi::c_void, _hint: *mut std::ffi::c_void) {
            if !data.is_null() {
                // SAFETY: 指针由 Box::into_raw 创建且只在此释放。
                drop(unsafe { Box::from_raw(data.cast::<T>()) });
            }
        }
        let ptr = Box::into_raw(native).cast::<std::ffi::c_void>();
        let status = unsafe {
            raw::napi_wrap(env.raw(), object.raw(), ptr, Some(finalize::<T>), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if status != raw::NAPI_OK {
            // 包装失败时回收指针，避免泄漏。
            drop(unsafe { Box::from_raw(ptr.cast::<T>()) });
            return Err(Error::from_reason(format!("Node-API wrap failed (status {status})")));
        }
        Ok(())
    }

    /// 以当前 `this` 作为构造器新建实例（工厂静态方法使用）。
    pub unsafe fn construct_with_this(env: Env, this: Value, args: &[Value]) -> Result<Value> {
        let mut result = std::ptr::null_mut();
        let argv: Vec<raw::napi_value> = args.iter().map(|value| value.raw()).collect();
        check(
            unsafe { raw::napi_new_instance(env.raw(), this.raw(), argv.len(), argv.as_ptr(), &mut result) },
            "new instance",
        )?;
        Ok(Value(result))
    }

    /// 创建空 JS 对象。
    pub fn new_object(env: Env) -> Result<Value> {
        let mut object = std::ptr::null_mut();
        check(unsafe { raw::napi_create_object(env.raw(), &mut object) }, "create object")?;
        Ok(Value(object))
    }

    /// 读取对象命名属性。
    pub fn get_named_property(env: Env, object: Value, name: &str) -> Result<Value> {
        let c_name = crate::to_c_string(name)?;
        let mut out = std::ptr::null_mut();
        check(
            unsafe { raw::napi_get_named_property(env.raw(), object.raw(), c_name.as_ptr(), &mut out) },
            "get named property",
        )?;
        Ok(Value(out))
    }

    /// 写入对象命名属性。
    pub fn set_named_property(env: Env, object: Value, name: &str, value: Value) -> Result<()> {
        let c_name = crate::to_c_string(name)?;
        check(
            unsafe { raw::napi_set_named_property(env.raw(), object.raw(), c_name.as_ptr(), value.raw()) },
            "set named property",
        )
    }
}

/// 消费 crate 的 `build.rs` 可调用的链接配置。
pub mod build {
    /// 为加注 cdylib 输出平台链接参数。
    pub fn setup() {
        let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
        let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        match target_os.as_str() {
            "macos" => {
                println!("cargo:rustc-cdylib-link-arg=-Wl");
                println!("cargo:rustc-cdylib-link-arg=-undefined");
                println!("cargo:rustc-cdylib-link-arg=dynamic_lookup");
            }
            "linux" | "freebsd" | "openbsd" | "netbsd" => {
                if target_env == "gnu" || target_os != "linux" {
                    println!("cargo:rustc-link-arg=-Wl,-z,nodelete");
                }
            }
            _ => {}
        }
    }
}

/// 模块导出宏需要用户先引入本 crate 的名称；供宏生成的路径解析使用。
pub use export_module as export_node_module;

/// 供宏生成 `use` 路径时定位本 crate 的别名模块。
pub mod bindgen_prelude {
    pub use crate::{Buffer, Env, Error, FromNapi, Result, ToNapi, Value};
}
