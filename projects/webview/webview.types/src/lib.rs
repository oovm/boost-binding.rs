//! WebView 宿主契约：平台无关类型、后端 trait 与泛型宿主。
//!
//! 平台实现分别在 `webview-win32` / `webview-macos` / `webview-linux`，
//! 按编译目标选定哪一个由 `webview` 门面完成，
//! 下游直接用门面导出的 `WebViewHost` 即可，不需要自己写 `cfg(target_os)`。
//! 本 crate 自身不依赖任何平台 crate，也不做运行时后端探测。

#![deny(missing_docs)]

use std::{collections::BTreeMap, fmt, sync::Arc};

/// macOS / Linux WebKit 后端的消息处理器名：页面侧为
/// `window.webkit.messageHandlers.webview`。
pub const MESSAGE_HANDLER_NAME: &str = "webview";

/// 生成宿主 → 页面的回投脚本，调用页面注册的 `window.__webviewReceive(text)`。
///
/// Windows 走 WebView2 原生通道，不使用该脚本；macOS / Linux 的 WebKit
/// 没有等价的反向通道，只能通过 `evaluateJavaScript` 调用页面函数。
pub fn page_receive_script(text: &str) -> String {
    format!("if (window.__webviewReceive) window.__webviewReceive({});", js_string_literal(text))
}

/// 把任意字符串转成可安全嵌入 JavaScript 的字符串字面量（含 U+2028/U+2029）。
///
/// 平台后端拼接回投脚本时统一走本函数，保证转义口径一致；集成测试直接断言其输出。
pub fn js_string_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 打开原生 WebView 窗口的选项。
#[derive(Debug, Clone)]
pub struct OpenOptions {
    /// 窗口标题。
    pub title: String,
    /// 初始宽度（逻辑像素 / DIP，96 DPI 基准）。
    ///
    /// 与 macOS / Linux 后端的点、GTK 逻辑像素一致；Windows 后端按窗口所在
    /// 监视器的有效 DPI 换算为物理像素。
    pub width: i32,
    /// 初始高度（逻辑像素 / DIP，96 DPI 基准）。
    pub height: i32,
    /// 映射到 `https://app.local/` 的本地内容目录（推荐，规避 `file://` 编码问题）。
    ///
    /// 非 Windows 后端没有虚拟主机映射，会退化为本地文件 URL；详见设计文档。
    pub content_dir: Option<String>,
    /// 未设置 `content_dir` 时直接导航的 URL。
    pub url: Option<String>,
    /// 接受拖放到窗口的本地文件，并把完整路径推送给页面。
    ///
    /// 消息形状固定为 `{"type":"fileDrop","paths":[...]}`，由宿主主动推送。
    /// Windows 已接线（`WM_DROPFILES`）；macOS / Linux 后端接收字段但本轮不接线，
    /// 补齐实现时不得更改消息形状。
    pub accept_file_drop: bool,
    /// 打开窗口但不显示，供自动化 harness 运行；默认显示。
    ///
    /// 后端无法隐藏窗口时必须返回 [`WebViewError::Unsupported`]
    /// （`Capability::HiddenWindow`），不得静默显示或静默空白。
    pub hidden: bool,
    /// 是否带原生标题栏与边框装饰；默认 `true`。
    ///
    /// 设为 `false` 时窗口不再有原生标题栏，页面自绘标题栏必须经
    /// [`WebViewHost::set_drag_regions`] 上报可拖拽矩形（客户区逻辑像素），
    /// 否则窗口无法拖动。平台无法去掉装饰时必须返回 [`WebViewError::Unsupported`]
    /// （`Capability::Decorations`），不得静默保留原生标题栏。
    pub decorations: bool,
}

/// 页面自绘标题栏的拖拽区域（客户区坐标，逻辑像素 / DIP）。
///
/// 落在区域内的命中测试按标题栏处理：可拖动窗口，双击最大化 / 还原。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragRect {
    /// 区域左缘（客户区逻辑像素）。
    pub x: i32,
    /// 区域上缘（客户区逻辑像素）。
    pub y: i32,
    /// 区域宽度（逻辑像素）。
    pub width: i32,
    /// 区域高度（逻辑像素）。
    pub height: i32,
}

impl OpenOptions {
    /// 通过本地内容目录打开。
    pub fn from_content_dir(content_dir: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            width: 1100,
            height: 720,
            content_dir: Some(content_dir.into()),
            url: None,
            accept_file_drop: false,
            hidden: false,
            decorations: true,
        }
    }

    /// 直接导航到 URL（逃生舱；优先使用 [`Self::from_content_dir`]）。
    pub fn from_url(url: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            width: 1100,
            height: 720,
            content_dir: None,
            url: Some(url.into()),
            accept_file_drop: false,
            hidden: false,
            decorations: true,
        }
    }

    /// 切换隐藏窗口运行（自动化用）。
    pub fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }
}

/// 页面向宿主发送 IPC 后的处理结果。
#[derive(Debug, Clone)]
pub enum IpcOutcome {
    /// 将文本/JSON 回传给页面。
    ReplyToPage(String),
    /// 将原始二进制回传给页面。
    ReplyBinaryToPage(Vec<u8>),
    /// 关闭宿主窗口。
    CloseWindow,
    /// 忽略该消息。
    Ignored,
}

/// 宿主 ↔ 页面之间传输的载荷：文本消息或原始二进制。
///
/// 二进制载荷不经过 Base64 或 JSON 数组，由后端按平台能力经共享缓冲区或受控
/// 二进制通道投递；平台缺少二进制能力时返回结构化 [`Capability::BinaryMessages`]
/// 失败，而不是把载荷退回文本编码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcPayload {
    /// UTF-8 文本消息（少量控制消息允许由适配器内部编码为文本）。
    Text(String),
    /// 原始二进制字节。
    Binary(Vec<u8>),
}

/// 宿主 → 页面的线程安全投递句柄。
///
/// 框架把 [`IpcHandler::on_ipc`] 放在专用 IPC worker 线程执行；处理者可以把本句柄
/// clone 进其它线程，随时投递迟到回复或进度事件。投递统一由各后端 `pump()` 在
/// 拥有窗口的线程排空，因此不违反平台线程约束（macOS 主线程 / Linux GTK 初始化线程），
/// 也不会让慢业务停在窗口消息循环里冻结标题栏。
#[derive(Clone)]
pub struct IpcSink {
    deliver: Arc<dyn (Fn(IpcPayload) -> crate::Result<()>) + Send + Sync>,
}

impl IpcSink {
    /// 由后端实现从自己的线程安全投递入口构造。
    pub fn new(deliver: impl Fn(IpcPayload) -> crate::Result<()> + Send + Sync + 'static) -> Self {
        Self { deliver: Arc::new(deliver) }
    }

    /// 向页面投递一条字符串消息；窗口已销毁时返回结构化失败。
    pub fn post(&self, json: &str) -> crate::Result<()> {
        (self.deliver)(IpcPayload::Text(json.to_string()))
    }

    /// 向页面投递一条原始二进制消息；平台不支持二进制通道时返回结构化失败。
    pub fn post_binary(&self, bytes: Vec<u8>) -> crate::Result<()> {
        (self.deliver)(IpcPayload::Binary(bytes))
    }
}

/// 处理 WebView 页面发来的消息。
pub trait IpcHandler: Send {
    /// 处理一条入站 IPC 消息。
    ///
    /// 本方法在框架的 IPC worker 线程执行，不在窗口消息循环线程：慢业务（HTTP、
    /// 磁盘）不会冻结窗口。快回复直接返回 [`IpcOutcome::ReplyToPage`]；迟到回复与
    /// 进度事件经 [`IpcSink`] 投递（句柄可 clone 到其它线程）。
    fn on_ipc(&mut self, message: &str, sink: &IpcSink) -> IpcOutcome;

    /// 处理一条入站二进制消息。
    ///
    /// 默认忽略，保持只关心文本消息的处理器无需改动；具备入站二进制通道的后端
    /// 把字节原样交给本方法。快回复用 [`IpcOutcome::ReplyBinaryToPage`]。
    fn on_ipc_binary(&mut self, _message: &[u8], _sink: &IpcSink) -> IpcOutcome {
        IpcOutcome::Ignored
    }
}

/// 二进制资源在页面侧的访问权限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceAccess {
    /// 页面只读（渲染结果、网格、音频与导出文件）。
    ReadOnly,
    /// 页面可读写（需要从页面回填的共享缓冲区）。
    ReadWrite,
}

impl ResourceAccess {
    /// 线上传输与诊断使用的稳定名字。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::ReadWrite => "read-write",
        }
    }
}

/// 宿主投递给页面的二进制资源描述。
///
/// 资源绑定会话与代次：页面只能读取当前代次且未释放编号的缓冲区。宿主通过
/// [`WebViewHost::post_resource`] 投递，用毕调用 [`WebViewHost::release_resource`]；
/// 页面重载、会话切换或窗口关闭时由 [`WebViewHost::invalidate_resources`] 与后端回收。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceDescriptor {
    /// 资源编号，由宿主分配，在窗口生命周期内唯一。
    pub id: u64,
    /// 资源种类（MIME 类型或应用自定义种类），原样带给页面。
    pub kind: String,
    /// 负载字节长度；页面读取前据此校验边界。
    pub length: u64,
    /// 页面侧访问权限。
    pub access: ResourceAccess,
    /// 会话代次；页面重载或会话切换后递增，旧代次引用不再有效。
    pub generation: u64,
}

/// 宿主向页面投递二进制消息时的附加数据 JSON 形状。
///
/// WebView2 经 `sharedbufferreceived` 事件的 `additionalData` 原样带给页面：
/// `{"type":"binary","length":N}`。页面用 `event.getBuffer()` 取得 `ArrayBuffer`，
/// 用毕调用 `chrome.webview.releaseBuffer(buffer)` 归还脚本侧引用。
pub fn binary_additional_data(length: u64) -> String {
    serde_json::json!({ "type": "binary", "length": length }).to_string()
}

/// 宿主向页面投递带元数据的二进制消息时的附加数据 JSON 形状。
///
/// `{"type":"binary","length":N,"metadata":<调用方 JSON>}`；元数据与字节在同一次
/// 事件里原子到达，页面据此把图像关联到会话、修订与请求。元数据不是合法 JSON
/// 时返回结构化宿主失败，不投递半份消息。
pub fn binary_additional_data_with_metadata(length: u64, metadata: &str) -> crate::Result<String> {
    let metadata: serde_json::Value = serde_json::from_str(metadata).map_err(|error| {
        WebViewError::host("invalid_metadata", "post_binary", format!("二进制消息元数据不是合法 JSON: {error}"))
    })?;
    Ok(serde_json::json!({ "type": "binary", "length": length, "metadata": metadata }).to_string())
}

/// 宿主向页面投递共享资源时的附加数据 JSON 形状。
///
/// `{"type":"resource","id":..,"kind":..,"length":..,"access":"read-only"|"read-write",
/// "generation":..}`；页面据此校验资源种类、长度、访问权限与代次。
pub fn resource_additional_data(descriptor: &ResourceDescriptor) -> String {
    serde_json::json!({
        "type": "resource",
        "id": descriptor.id,
        "kind": descriptor.kind,
        "length": descriptor.length,
        "access": descriptor.access.as_str(),
        "generation": descriptor.generation,
    })
    .to_string()
}

/// 已投递二进制资源的登记表：校验编号唯一、长度一致与访问代次，并管理会话代次。
#[derive(Debug, Clone)]
pub struct ResourceRegistry {
    generation: u64,
    live: BTreeMap<u64, ResourceDescriptor>,
}

impl Default for ResourceRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceRegistry {
    /// 新建登记表，初始代次为 1。
    pub fn new() -> Self {
        Self { generation: 1, live: BTreeMap::new() }
    }

    /// 当前会话代次；页面重载或会话切换后递增。
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// 当前仍有效的资源数量。
    pub fn len(&self) -> usize {
        self.live.len()
    }

    /// 当前是否没有任何有效资源。
    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// 按编号查看仍有效的资源描述。
    pub fn get(&self, id: u64) -> Option<&ResourceDescriptor> {
        self.live.get(&id)
    }

    /// 登记一份待投递资源。
    ///
    /// 编号必须未被占用，`descriptor.length` 必须等于实际负载长度；不一致时
    /// 返回结构化宿主失败，登记表保持不变。
    pub fn register(&mut self, descriptor: ResourceDescriptor, payload_len: usize) -> crate::Result<ResourceDescriptor> {
        if descriptor.length != payload_len as u64 {
            return Err(WebViewError::host(
                "resource_length_mismatch",
                "post_resource",
                format!("资源 {} 声明长度 {} 与实际负载 {} 不一致", descriptor.id, descriptor.length, payload_len),
            ));
        }
        if self.live.contains_key(&descriptor.id) {
            return Err(WebViewError::host(
                "resource_already_live",
                "post_resource",
                format!("资源 {} 仍在有效期内，不能重复投递", descriptor.id),
            ));
        }
        self.live.insert(descriptor.id, descriptor.clone());
        Ok(descriptor)
    }

    /// 移除并返回一份资源；编号未知或已释放时返回 `resource_not_found`。
    pub fn release(&mut self, id: u64) -> crate::Result<ResourceDescriptor> {
        self.live.remove(&id).ok_or_else(|| {
            WebViewError::host("resource_not_found", "release_resource", format!("资源 {id} 不存在或已释放"))
        })
    }

    /// 递增会话代次并清空登记表，按编号升序返回被回收的资源编号。
    pub fn invalidate(&mut self) -> Vec<u64> {
        self.generation = self.generation.wrapping_add(1).max(1);
        let ids: Vec<u64> = self.live.keys().copied().collect();
        self.live.clear();
        ids
    }
}

/// WebView 能力面；用于结构化表达「某平台缺少某项能力」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    /// 创建/显示原生窗口。
    Window,
    /// `content_dir` 或 `url` 内容加载。
    ContentLoad,
    /// 宿主 ↔ 页面消息通道。
    MessageChannel,
    /// 宿主 ↔ 页面二进制消息通道（不经过文本编码）。
    BinaryMessages,
    /// 共享二进制资源引用（按描述读取、可显式释放）。
    SharedBuffer,
    /// 外部驱动的非阻塞事件泵。
    EventPump,
    /// 关闭窗口。
    Close,
    /// 恢复并前置已打开的窗口（单实例二次启动唤醒）。
    Focus,
    /// 接收拖放到窗口的本地文件并把完整路径推送给页面。
    FileDrop,
    /// 在页面执行脚本并回收 JSON 结果（自动化 harness）。
    ScriptEval,
    /// 把当前 WebView 可见内容截成 PNG 文件（自动化 harness）。
    Screenshot,
    /// 打开窗口但不显示（自动化 harness）。
    HiddenWindow,
    /// 最小化窗口（自绘标题栏用）。
    Minimize,
    /// 在最大化与还原之间切换（自绘标题栏用）。
    ToggleMaximize,
    /// 去掉原生标题栏与边框装饰（frameless 窗口）。
    Decorations,
    /// 设置页面自绘标题栏的拖拽区域（frameless 窗口用）。
    DragRegions,
}

/// 编译目标平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    /// Windows。
    Windows,
    /// macOS。
    Macos,
    /// Linux。
    Linux,
}

/// 宿主层失败的结构化原因。
///
/// 每个失败必须能回答三件事：稳定错误码、失败阶段、底层错误码（HRESULT 或
/// Win32 错误码）；必要时附带已经尝试过的路径，供本地化与排障使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFailure {
    /// 稳定错误码，例如 `webview2_runtime_missing`。
    pub code: &'static str,
    /// 失败阶段，例如 `resolve_runtime` / `create_window`。
    pub stage: &'static str,
    /// 底层 HRESULT 或 Win32 错误码。
    pub hresult: Option<i32>,
    /// 说明文本。
    pub message: String,
    /// 已经尝试过的路径或探测位置。
    pub attempted: Vec<String>,
}

/// 打开或驱动 WebView 宿主时的失败。
///
/// 平台缺少能力时必须用 [`WebViewError::Unsupported`]（携带 [`Capability`] 与
/// [`Platform`]），由调用方按结构化字段判别与本地化；不得用字符串表达平台不支持。
/// 宿主层运行时失败用 [`WebViewError::Host`]，禁止只回传一句无阶段、无错误码的文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebViewError {
    /// 当前平台不具备该能力。
    Unsupported {
        /// 缺少的能力。
        capability: Capability,
        /// 编译目标平台。
        platform: Platform,
    },
    /// 宿主层运行时失败（窗口、WebView2 运行时、环境、controller、导航等）。
    Host(HostFailure),
    /// 带说明文本的运行时失败（历史入口，新代码应使用 [`WebViewError::Host`]）。
    Message(String),
}

impl WebViewError {
    /// 构造结构化的「平台缺少能力」错误。
    pub fn unsupported(capability: Capability, platform: Platform) -> Self {
        Self::Unsupported { capability, platform }
    }

    /// 构造结构化的宿主层失败。
    pub fn host(code: &'static str, stage: &'static str, message: impl Into<String>) -> Self {
        Self::Host(HostFailure { code, stage, hresult: None, message: message.into(), attempted: Vec::new() })
    }

    /// 记录底层 HRESULT / Win32 错误码。
    pub fn with_hresult(mut self, hresult: i32) -> Self {
        if let Self::Host(failure) = &mut self {
            failure.hresult = Some(hresult);
        }
        self
    }

    /// 记录已经尝试过的路径或探测位置。
    pub fn with_attempted(mut self, attempted: impl IntoIterator<Item = impl Into<String>>) -> Self {
        if let Self::Host(failure) = &mut self {
            failure.attempted = attempted.into_iter().map(Into::into).collect();
        }
        self
    }

    /// 失败错误码；仅 [`WebViewError::Host`] 有。
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Host(failure) => Some(failure.code),
            _ => None,
        }
    }

    /// 失败阶段；仅 [`WebViewError::Host`] 有。
    pub fn stage(&self) -> Option<&'static str> {
        match self {
            Self::Host(failure) => Some(failure.stage),
            _ => None,
        }
    }

    /// 底层 HRESULT / Win32 错误码；仅 [`WebViewError::Host`] 且已知时有。
    pub fn hresult(&self) -> Option<i32> {
        match self {
            Self::Host(failure) => failure.hresult,
            _ => None,
        }
    }

    /// 若为 [`WebViewError::Unsupported`]，返回缺少的能力。
    pub fn capability(&self) -> Option<Capability> {
        match self {
            Self::Unsupported { capability, .. } => Some(*capability),
            Self::Host(_) | Self::Message(_) => None,
        }
    }

    /// 若为 [`WebViewError::Unsupported`]，返回对应平台。
    pub fn platform(&self) -> Option<Platform> {
        match self {
            Self::Unsupported { platform, .. } => Some(*platform),
            Self::Host(_) | Self::Message(_) => None,
        }
    }
}

impl fmt::Display for WebViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported { capability, platform } => {
                write!(f, "capability {capability:?} is not supported on platform {platform:?}")
            }
            Self::Host(failure) => {
                write!(f, "{} (stage {}): {}", failure.code, failure.stage, failure.message)?;
                if let Some(hresult) = failure.hresult {
                    write!(f, " [hresult=0x{hresult:08X}]")?;
                }
                if !failure.attempted.is_empty() {
                    write!(f, " [tried: {}]", failure.attempted.join(", "))?;
                }
                Ok(())
            }
            Self::Message(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for WebViewError {}

/// WebView 辅助函数的结果别名。
pub type Result<T> = std::result::Result<T, WebViewError>;

/// 自动化任务编号；由宿主分配，后端只负责回传。
pub type AutomationId = u64;

/// 自动化失败码（稳定字符串，供 harness 与 CLI 判别）。
pub mod automation_codes {
    /// 平台没有脚本执行能力。
    pub const SCRIPT_EVAL_UNSUPPORTED: &str = "script_eval_unsupported";
    /// 平台没有截图能力。
    pub const SCREENSHOT_UNSUPPORTED: &str = "screenshot_unsupported";
    /// 平台无法隐藏窗口。
    pub const HIDDEN_WINDOW_UNSUPPORTED: &str = "hidden_window_unsupported";
    /// 窗口已销毁，排队中的任务被取消。
    pub const WINDOW_CLOSED: &str = "window_closed";
    /// 页面脚本抛出异常。
    pub const SCRIPT_ERROR: &str = "script_error";
    /// 截图失败（流创建、编码或回调错误）。
    pub const CAPTURE_FAILED: &str = "capture_failed";
}

/// 自动化任务的稳定失败分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomationError {
    /// 稳定失败码，见 [`automation_codes`]。
    pub code: &'static str,
    /// 可读说明；不得包含凭证或页面外的宿主路径。
    pub message: String,
}

impl AutomationError {
    /// 构造一条失败记录。
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

/// 脚本执行结果；`value` 与 `error` 恰好一个非空。
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptOutcome {
    /// 任务编号。
    pub id: AutomationId,
    /// 页面返回的 JSON 值（`undefined` 视为 `null`）。
    pub value: Option<serde_json::Value>,
    /// 执行失败。
    pub error: Option<AutomationError>,
}

impl ScriptOutcome {
    /// 成功结果。
    pub fn success(id: AutomationId, value: serde_json::Value) -> Self {
        Self { id, value: Some(value), error: None }
    }

    /// 失败结果。
    pub fn failure(id: AutomationId, error: AutomationError) -> Self {
        Self { id, value: None, error: Some(error) }
    }
}

/// 截图结果；`path` 与 `error` 恰好一个非空。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureOutcome {
    /// 任务编号。
    pub id: AutomationId,
    /// 实际写入的 PNG 路径。
    pub path: Option<std::path::PathBuf>,
    /// 截图失败。
    pub error: Option<AutomationError>,
}

/// 单个平台的 WebView 后端实现（窗口、加载、消息通道、关闭、事件泵、自动化）。
pub trait WebViewBackend: Sized {
    /// 后端名，用于诊断与验证。
    const NAME: &'static str;

    /// 编译目标平台，用于结构化「能力缺失」错误。
    const PLATFORM: Platform;

    /// 创建并显示 WebView 窗口。
    fn open(options: OpenOptions, handler: Box<dyn IpcHandler>) -> Result<Self>;

    /// 处理挂起的平台消息；窗口已关闭时返回 `false`。
    fn pump(&mut self) -> bool;

    /// 请求关闭宿主窗口。
    fn close(&mut self) -> Result<()>;

    /// 向页面投递一条字符串消息。
    fn post_message(&self, json: &str) -> Result<()>;

    /// 向页面投递一条二进制消息。
    ///
    /// 默认实现返回结构化 [`Capability::BinaryMessages`] 失败，未接线平台不得
    /// 把二进制载荷改走文本编码伪造成功。
    fn post_binary(&self, _bytes: &[u8]) -> Result<()> {
        Err(WebViewError::unsupported(Capability::BinaryMessages, Self::PLATFORM))
    }

    /// 向页面投递一条带 JSON 元数据的二进制消息。
    ///
    /// 元数据放进附加数据的 `metadata` 字段，与字节在同一事件里到达；默认实现
    /// 返回结构化 [`Capability::BinaryMessages`] 失败。
    fn post_binary_with_metadata(&self, _bytes: &[u8], _metadata: &str) -> Result<()> {
        Err(WebViewError::unsupported(Capability::BinaryMessages, Self::PLATFORM))
    }

    /// 投递一份共享二进制资源；资源保持有效直到 [`Self::release_resource`] 或窗口关闭。
    ///
    /// 默认实现返回结构化 [`Capability::SharedBuffer`] 失败。
    fn post_resource(&self, _descriptor: &ResourceDescriptor, _bytes: &[u8]) -> Result<()> {
        Err(WebViewError::unsupported(Capability::SharedBuffer, Self::PLATFORM))
    }

    /// 读回一份共享资源的当前内容（页面以可写权限回填后由宿主取走）。
    ///
    /// 默认实现返回结构化 [`Capability::SharedBuffer`] 失败。
    fn read_resource(&self, _id: u64) -> Result<Vec<u8>> {
        Err(WebViewError::unsupported(Capability::SharedBuffer, Self::PLATFORM))
    }

    /// 释放一份共享资源；编号未知时返回结构化宿主失败。
    ///
    /// 默认实现返回结构化 [`Capability::SharedBuffer`] 失败。
    fn release_resource(&self, _id: u64) -> Result<()> {
        Err(WebViewError::unsupported(Capability::SharedBuffer, Self::PLATFORM))
    }

    /// 窗口是否仍处于打开状态。
    fn is_alive(&self) -> bool;

    /// 恢复并前置已打开的窗口。
    ///
    /// 单实例二次启动按 `window.secondLaunch: 'focus'` 调用本方法。平台缺少该能力
    /// 时必须返回 [`WebViewError::Unsupported`]（`Capability::Focus`），不得静默成功。
    fn focus(&mut self) -> Result<()>;

    /// 设置页面自绘标题栏的拖拽矩形（frameless 窗口用）。
    ///
    /// 默认实现返回结构化「平台缺少能力」，未接线平台不得伪造成功。
    fn set_drag_regions(&mut self, _rects: &[DragRect]) -> Result<()> {
        Err(WebViewError::unsupported(Capability::DragRegions, Self::PLATFORM))
    }

    /// 发起一次页面脚本执行；结果经 [`Self::take_script_result`] 回收。
    ///
    /// 默认实现返回结构化「平台缺少能力」，未接线平台不得伪造成功。
    fn evaluate(&mut self, _id: AutomationId, _script: &str) -> Result<()> {
        Err(WebViewError::unsupported(Capability::ScriptEval, Self::PLATFORM))
    }

    /// 取走指定脚本任务的结果；尚未完成时返回 `None`。
    fn take_script_result(&mut self, _id: AutomationId) -> Option<ScriptOutcome> {
        None
    }

    /// 发起一次截图写入 `path`；结果经 [`Self::take_capture_result`] 回收。
    fn screenshot(&mut self, _id: AutomationId, _path: &std::path::Path) -> Result<()> {
        Err(WebViewError::unsupported(Capability::Screenshot, Self::PLATFORM))
    }

    /// 取走指定截图任务的结果；尚未完成时返回 `None`。
    fn take_capture_result(&mut self, _id: AutomationId) -> Option<CaptureOutcome> {
        None
    }

    /// 最小化窗口；平台缺少该能力时返回结构化 `Unsupported`。
    fn minimize(&mut self) -> Result<()> {
        Err(WebViewError::unsupported(Capability::Minimize, Self::PLATFORM))
    }

    /// 在最大化与还原之间切换；平台缺少该能力时返回结构化 `Unsupported`。
    fn toggle_maximize(&mut self) -> Result<()> {
        Err(WebViewError::unsupported(Capability::ToggleMaximize, Self::PLATFORM))
    }
}

/// 由外部驱动的 WebView 宿主；`B` 由门面按目标平台选定。
pub struct WebViewHost<B: WebViewBackend> {
    backend: B,
    next_automation_id: AutomationId,
    resources: ResourceRegistry,
}

impl<B: WebViewBackend> WebViewHost<B> {
    /// 创建并显示 WebView 窗口。
    pub fn open(options: OpenOptions, handler: Box<dyn IpcHandler>) -> Result<Self> {
        Ok(Self { backend: B::open(options, handler)?, next_automation_id: 1, resources: ResourceRegistry::new() })
    }

    /// 处理挂起的平台消息；窗口已关闭时返回 `false`。
    pub fn pump(&mut self) -> bool {
        self.backend.pump()
    }

    /// 请求关闭宿主窗口。
    pub fn close(&mut self) -> Result<()> {
        self.backend.close()
    }

    /// 向页面投递一条字符串消息。
    pub fn post_message(&self, json: &str) -> Result<()> {
        self.backend.post_message(json)
    }

    /// 向页面投递一条二进制消息；平台不支持时返回结构化 [`Capability::BinaryMessages`]。
    pub fn post_binary(&self, bytes: &[u8]) -> Result<()> {
        self.backend.post_binary(bytes)
    }

    /// 向页面投递一条带 JSON 元数据的二进制消息，元数据与字节原子到达。
    pub fn post_binary_with_metadata(&self, bytes: &[u8], metadata: &str) -> Result<()> {
        self.backend.post_binary_with_metadata(bytes, metadata)
    }

    /// 投递一份共享二进制资源，返回带当前会话代次的描述。
    ///
    /// 编号重复或长度不一致在登记阶段被拒绝；后端投递失败时登记自动回滚，
    /// 同一编号可以立即重试。
    pub fn post_resource(&mut self, id: u64, kind: &str, access: ResourceAccess, bytes: &[u8]) -> Result<ResourceDescriptor> {
        self.ensure_alive("post_resource")?;
        let descriptor = ResourceDescriptor {
            id,
            kind: kind.to_owned(),
            length: bytes.len() as u64,
            access,
            generation: self.resources.generation(),
        };
        let descriptor = self.resources.register(descriptor, bytes.len())?;
        if let Err(error) = self.backend.post_resource(&descriptor, bytes) {
            let _ = self.resources.release(id);
            return Err(error);
        }
        Ok(descriptor)
    }

    /// 读回一份共享资源的当前内容；编号未知时返回 `resource_not_found`。
    ///
    /// 长度与描述不一致时拒绝交回，避免页面越界或截断后宿主拿到半份数据。
    pub fn read_resource(&self, id: u64) -> Result<Vec<u8>> {
        let Some(descriptor) = self.resources.get(id) else {
            return Err(WebViewError::host("resource_not_found", "read_resource", format!("资源 {id} 不存在或已释放")));
        };
        let bytes = self.backend.read_resource(id)?;
        if bytes.len() as u64 != descriptor.length {
            return Err(WebViewError::host(
                "resource_length_mismatch",
                "read_resource",
                format!("资源 {id} 声明长度 {} 与实际内容 {} 不一致", descriptor.length, bytes.len()),
            ));
        }
        Ok(bytes)
    }

    /// 释放一份共享资源；编号未知时返回 `resource_not_found`。
    pub fn release_resource(&mut self, id: u64) -> Result<()> {
        if self.resources.get(id).is_none() {
            return Err(WebViewError::host("resource_not_found", "release_resource", format!("资源 {id} 不存在或已释放")));
        }
        self.backend.release_resource(id)?;
        self.resources.release(id)?;
        Ok(())
    }

    /// 页面重载或会话切换：递增代次并释放全部旧资源，按编号升序返回被回收的编号。
    pub fn invalidate_resources(&mut self) -> Vec<u64> {
        let ids = self.resources.invalidate();
        for id in &ids {
            let _ = self.backend.release_resource(*id);
        }
        ids
    }

    /// 按编号查看仍有效的资源描述。
    pub fn resource(&self, id: u64) -> Option<&ResourceDescriptor> {
        self.resources.get(id)
    }

    /// 当前会话代次。
    pub fn resource_generation(&self) -> u64 {
        self.resources.generation()
    }

    /// 窗口是否仍处于打开状态。
    pub fn is_alive(&self) -> bool {
        self.backend.is_alive()
    }

    /// 恢复并前置已打开的窗口；窗口已关闭时返回结构化失败。
    pub fn focus(&mut self) -> Result<()> {
        self.backend.focus()
    }

    /// 发起页面脚本执行并返回任务编号；窗口已销毁时返回 `window_closed`。
    pub fn evaluate(&mut self, script: &str) -> Result<AutomationId> {
        self.ensure_alive("evaluate")?;
        let id = self.next_automation_id;
        self.next_automation_id += 1;
        self.backend.evaluate(id, script)?;
        Ok(id)
    }

    /// 取走脚本结果；未完成返回 `None`。
    pub fn poll_script_result(&mut self, id: AutomationId) -> Option<ScriptOutcome> {
        self.backend.take_script_result(id)
    }

    /// 发起截图并返回任务编号。
    pub fn screenshot(&mut self, path: &std::path::Path) -> Result<AutomationId> {
        self.ensure_alive("screenshot")?;
        let id = self.next_automation_id;
        self.next_automation_id += 1;
        self.backend.screenshot(id, path)?;
        Ok(id)
    }

    /// 取走截图结果；未完成返回 `None`。
    pub fn poll_capture_result(&mut self, id: AutomationId) -> Option<CaptureOutcome> {
        self.backend.take_capture_result(id)
    }

    /// 自动化调用前的窗口存活检查：销毁后以稳定码 `window_closed` 拒绝。
    fn ensure_alive(&self, stage: &'static str) -> Result<()> {
        if self.backend.is_alive() {
            return Ok(());
        }
        Err(WebViewError::host(automation_codes::WINDOW_CLOSED, stage, "窗口已销毁，自动化调用被拒绝"))
    }

    /// 最小化窗口。
    pub fn minimize(&mut self) -> Result<()> {
        self.backend.minimize()
    }

    /// 在最大化与还原之间切换。
    pub fn toggle_maximize(&mut self) -> Result<()> {
        self.backend.toggle_maximize()
    }

    /// 设置页面自绘标题栏的拖拽矩形（客户区逻辑像素）；frameless 窗口拖动的前提。
    pub fn set_drag_regions(&mut self, rects: &[DragRect]) -> Result<()> {
        self.ensure_alive("set_drag_regions")?;
        self.backend.set_drag_regions(rects)
    }

    /// 当前后端名（例如 `win32` / `macos` / `linux`）。
    pub fn backend_name(&self) -> &'static str {
        B::NAME
    }
}
