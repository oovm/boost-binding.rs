//! `webview` 合同层的集成验收：选项默认值、后端默认能力的结构化失败、
//! 错误形状（capability / platform / code / stage / hresult / attempted）与
//! 回投脚本转义。

use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
};

use webview_types::{
    Capability, IpcHandler, IpcOutcome, IpcPayload, IpcSink, OpenOptions, Platform, ResourceAccess, ResourceDescriptor, ResourceRegistry,
    Result, WebViewBackend, WebViewError, WebViewHost, automation_codes, binary_additional_data,
    binary_additional_data_with_metadata, page_receive_script, resource_additional_data,
};

struct NoopHandler;

impl IpcHandler for NoopHandler {
    fn on_ipc(&mut self, _message: &str, _sink: &IpcSink) -> IpcOutcome {
        IpcOutcome::Ignored
    }
}

/// 未接线自动化的后端：默认方法必须给出结构化 `Unsupported`，不得伪造成功。
struct DefaultBackend {
    alive: bool,
}

impl WebViewBackend for DefaultBackend {
    const NAME: &'static str = "test";
    const PLATFORM: Platform = Platform::Linux;

    fn open(_options: OpenOptions, _handler: Box<dyn IpcHandler>) -> Result<Self> {
        Ok(Self { alive: true })
    }

    fn pump(&mut self) -> bool {
        self.alive
    }

    fn close(&mut self) -> Result<()> {
        self.alive = false;
        Ok(())
    }

    fn post_message(&self, _json: &str) -> Result<()> {
        Ok(())
    }

    fn is_alive(&self) -> bool {
        self.alive
    }

    fn focus(&mut self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn open_options_defaults_are_stable() {
    let from_dir = OpenOptions::from_content_dir("dist", "App");
    assert_eq!(from_dir.title, "App");
    assert_eq!(from_dir.width, 1100);
    assert_eq!(from_dir.height, 720);
    assert_eq!(from_dir.content_dir.as_deref(), Some("dist"));
    assert!(from_dir.url.is_none());
    assert!(!from_dir.accept_file_drop);
    assert!(!from_dir.hidden);

    let from_url = OpenOptions::from_url("https://example.com", "App");
    assert!(from_url.content_dir.is_none());
    assert_eq!(from_url.url.as_deref(), Some("https://example.com"));
    assert!(!from_url.accept_file_drop);
    assert!(from_url.with_hidden(true).hidden);
}

#[test]
fn automation_defaults_report_structured_unsupported() {
    let mut host = WebViewHost::<DefaultBackend>::open(OpenOptions::from_url("https://example.com", "App"), Box::new(NoopHandler))
        .expect("open test backend");

    let error = host.evaluate("1 + 1").expect_err("evaluate must be unsupported");
    assert_eq!(error.capability(), Some(Capability::ScriptEval));
    assert_eq!(error.platform(), Some(Platform::Linux));

    let error = host.screenshot(std::path::Path::new("shot.png")).expect_err("screenshot must be unsupported");
    assert_eq!(error.capability(), Some(Capability::Screenshot));

    assert!(host.poll_script_result(1).is_none());
    assert!(host.poll_capture_result(1).is_none());
}

#[test]
fn closed_window_rejects_new_automation_calls() {
    let mut host = WebViewHost::<DefaultBackend>::open(OpenOptions::from_url("https://example.com", "App"), Box::new(NoopHandler))
        .expect("open test backend");
    host.close().expect("close");
    let error = host.evaluate("1").expect_err("closed window must reject evaluate");
    assert_eq!(error.code(), Some(automation_codes::WINDOW_CLOSED));
}

#[test]
fn handler_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<Box<dyn IpcHandler>>();
    let _ = NoopHandler;
}

#[test]
fn page_receive_script_escapes_js_metacharacters() {
    assert_eq!(page_receive_script("a\"b"), "if (window.__webviewReceive) window.__webviewReceive(\"a\\\"b\");");
    assert_eq!(page_receive_script("line\nline"), "if (window.__webviewReceive) window.__webviewReceive(\"line\\nline\");");
    assert_eq!(page_receive_script("a\\b"), "if (window.__webviewReceive) window.__webviewReceive(\"a\\\\b\");");
    assert!(page_receive_script("\u{2028}").contains("\\u2028"));
    assert!(page_receive_script("\u{1}").contains("\\u0001"));
}

#[test]
fn unsupported_error_carries_capability_and_platform() {
    let error = WebViewError::unsupported(Capability::EventPump, Platform::Linux);
    assert_eq!(error.capability(), Some(Capability::EventPump));
    assert_eq!(error.platform(), Some(Platform::Linux));
    match &error {
        WebViewError::Unsupported { capability, platform } => {
            assert_eq!(*capability, Capability::EventPump);
            assert_eq!(*platform, Platform::Linux);
        }
        WebViewError::Host(failure) => panic!("unexpected host error: {failure:?}"),
        WebViewError::Message(message) => panic!("unexpected message error: {message}"),
    }
    assert!(error.to_string().contains("EventPump"));

    let runtime = WebViewError::Message("boom".into());
    assert_eq!(runtime.capability(), None);
    assert_eq!(runtime.platform(), None);
}

/// 记录型测试后端：真实保存资源字节、记录投递与释放，用于验证宿主登记表与生命
/// 周期语义，不依赖平台窗口系统。
#[derive(Default)]
struct RecordingState {
    resources: Vec<ResourceDescriptor>,
    payloads: Vec<Vec<u8>>,
    buffers: Vec<(u64, Vec<u8>)>,
    released: Vec<u64>,
    fail_next_post: bool,
}

thread_local! {
    static RECORDING: RefCell<Option<Arc<Mutex<RecordingState>>>> = const { RefCell::new(None) };
}

struct RecordingBackend {
    state: Arc<Mutex<RecordingState>>,
    alive: bool,
}

impl WebViewBackend for RecordingBackend {
    const NAME: &'static str = "recording";
    const PLATFORM: Platform = Platform::Linux;

    fn open(_options: OpenOptions, _handler: Box<dyn IpcHandler>) -> Result<Self> {
        let state = Arc::new(Mutex::new(RecordingState::default()));
        RECORDING.with(|slot| *slot.borrow_mut() = Some(state.clone()));
        Ok(Self { state, alive: true })
    }

    fn pump(&mut self) -> bool {
        self.alive
    }

    fn close(&mut self) -> Result<()> {
        self.alive = false;
        Ok(())
    }

    fn post_message(&self, json: &str) -> Result<()> {
        self.state.lock().expect("recording lock").payloads.push(json.as_bytes().to_vec());
        Ok(())
    }

    fn post_binary(&self, bytes: &[u8]) -> Result<()> {
        self.state.lock().expect("recording lock").payloads.push(bytes.to_vec());
        Ok(())
    }

    fn post_resource(&self, descriptor: &ResourceDescriptor, bytes: &[u8]) -> Result<()> {
        let mut state = self.state.lock().expect("recording lock");
        if state.fail_next_post {
            state.fail_next_post = false;
            return Err(WebViewError::host("post_failed", "post_resource", "模拟后端投递失败"));
        }
        state.resources.push(descriptor.clone());
        state.buffers.push((descriptor.id, bytes.to_vec()));
        Ok(())
    }

    fn read_resource(&self, id: u64) -> Result<Vec<u8>> {
        let state = self.state.lock().expect("recording lock");
        state
            .buffers
            .iter()
            .find(|(entry, _)| *entry == id)
            .map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| WebViewError::host("resource_not_found", "read_resource", "missing"))
    }

    fn release_resource(&self, id: u64) -> Result<()> {
        let mut state = self.state.lock().expect("recording lock");
        state.released.push(id);
        state.buffers.retain(|(entry, _)| *entry != id);
        Ok(())
    }

    fn is_alive(&self) -> bool {
        self.alive
    }

    fn focus(&mut self) -> Result<()> {
        Ok(())
    }
}

fn recording_state() -> Arc<Mutex<RecordingState>> {
    RECORDING.with(|slot| slot.borrow().clone().expect("recording backend opened"))
}

#[test]
fn binary_defaults_report_structured_unsupported() {
    let mut host = WebViewHost::<DefaultBackend>::open(OpenOptions::from_url("https://example.com", "App"), Box::new(NoopHandler))
        .expect("open test backend");
    let error = host.post_binary(b"frame").expect_err("binary must be unsupported");
    assert_eq!(error.capability(), Some(Capability::BinaryMessages));
    assert_eq!(error.platform(), Some(Platform::Linux));
    let error = host.post_binary_with_metadata(b"frame", "{\"id\":1}").expect_err("metadata binary must be unsupported");
    assert_eq!(error.capability(), Some(Capability::BinaryMessages));

    let error = host.post_resource(1, "image/png", ResourceAccess::ReadOnly, b"png").expect_err("shared buffer must be unsupported");
    assert_eq!(error.capability(), Some(Capability::SharedBuffer));
    assert_eq!(error.platform(), Some(Platform::Linux));
    // 失败投递回滚登记，不留下失效编号。
    assert!(host.resource(1).is_none());

    let backend = <DefaultBackend as WebViewBackend>::open(OpenOptions::from_url("https://example.com", "App"), Box::new(NoopHandler))
        .expect("open test backend");
    let descriptor =
        ResourceDescriptor { id: 1, kind: "image/png".into(), length: 3, access: ResourceAccess::ReadOnly, generation: 1 };
    assert_eq!(backend.post_resource(&descriptor, b"png").unwrap_err().capability(), Some(Capability::SharedBuffer));
    assert_eq!(backend.read_resource(1).unwrap_err().capability(), Some(Capability::SharedBuffer));
    assert_eq!(backend.release_resource(1).unwrap_err().capability(), Some(Capability::SharedBuffer));
}

#[test]
fn resource_lifecycle_is_registered_validated_and_reclaimed() {
    let mut host = WebViewHost::<RecordingBackend>::open(OpenOptions::from_url("https://example.com", "App"), Box::new(NoopHandler))
        .expect("open recording backend");
    let descriptor = host.post_resource(7, "mesh/positions", ResourceAccess::ReadOnly, b"abc").expect("post resource");
    assert_eq!(
        descriptor,
        ResourceDescriptor {
            id: 7,
            kind: "mesh/positions".into(),
            length: 3,
            access: ResourceAccess::ReadOnly,
            generation: 1,
        }
    );
    assert_eq!(host.resource_generation(), 1);
    assert_eq!(host.resource(7), Some(&descriptor));

    let error = host.post_resource(7, "mesh/positions", ResourceAccess::ReadOnly, b"xyz").expect_err("duplicate id");
    assert_eq!(error.code(), Some("resource_already_live"));

    assert_eq!(host.read_resource(7).expect("read resource"), b"abc");
    let state = recording_state();
    state.lock().expect("recording lock").buffers[0].1 = b"xyz".to_vec();
    assert_eq!(host.read_resource(7).expect("read written resource"), b"xyz");
    assert_eq!(host.read_resource(99).unwrap_err().code(), Some("resource_not_found"));

    host.release_resource(7).expect("release resource");
    assert_eq!(host.read_resource(7).unwrap_err().code(), Some("resource_not_found"));
    assert_eq!(host.release_resource(7).unwrap_err().code(), Some("resource_not_found"));
    assert_eq!(state.lock().expect("recording lock").released, vec![7]);

    let second = host.post_resource(7, "image/png", ResourceAccess::ReadWrite, b"12").expect("repost resource");
    assert_eq!(second.generation, 1);
    let third = host.post_resource(8, "mesh/indices", ResourceAccess::ReadOnly, b"456").expect("post second resource");
    assert_eq!(third.generation, 1);
    assert_eq!(host.invalidate_resources(), vec![7, 8]);
    assert_eq!(host.resource_generation(), 2);
    assert!(host.resource(7).is_none());
    assert!(host.resource(8).is_none());
    assert_eq!(state.lock().expect("recording lock").released, vec![7, 7, 8]);

    let next = host.post_resource(7, "image/png", ResourceAccess::ReadOnly, b"9").expect("post next generation");
    assert_eq!(next.generation, 2);
}

#[test]
fn failed_resource_post_rolls_back_registration() {
    let mut host = WebViewHost::<RecordingBackend>::open(OpenOptions::from_url("https://example.com", "App"), Box::new(NoopHandler))
        .expect("open recording backend");
    let state = recording_state();
    state.lock().expect("recording lock").fail_next_post = true;
    let error = host.post_resource(3, "audio/wav", ResourceAccess::ReadOnly, b"riff").expect_err("backend failure");
    assert_eq!(error.code(), Some("post_failed"));
    assert!(host.resource(3).is_none());
    let retried = host.post_resource(3, "audio/wav", ResourceAccess::ReadOnly, b"riff").expect("retry after rollback");
    assert_eq!(retried.id, 3);
    assert_eq!(host.read_resource(3).expect("read resource"), b"riff");
}

#[test]
fn resource_registry_rejects_length_mismatch_without_registering() {
    let mut registry = ResourceRegistry::new();
    let descriptor = ResourceDescriptor { id: 1, kind: "k".into(), length: 9, access: ResourceAccess::ReadOnly, generation: 1 };
    let error = registry.register(descriptor, 3).expect_err("length mismatch");
    assert_eq!(error.code(), Some("resource_length_mismatch"));
    assert!(registry.is_empty());
    assert_eq!(registry.len(), 0);
}

#[test]
fn ipc_sink_delivers_text_and_binary_payloads() {
    let delivered = Arc::new(Mutex::new(Vec::<IpcPayload>::new()));
    let sink = IpcSink::new({
        let delivered = delivered.clone();
        move |payload| {
            delivered.lock().expect("delivered lock").push(payload);
            Ok(())
        }
    });
    sink.post("{\"type\":\"ping\"}").expect("post text");
    sink.post_binary(vec![0, 1, 255]).expect("post binary");
    assert_eq!(
        delivered.lock().expect("delivered lock").as_slice(),
        &[IpcPayload::Text("{\"type\":\"ping\"}".into()), IpcPayload::Binary(vec![0, 1, 255])]
    );
    let mut handler = NoopHandler;
    assert!(matches!(handler.on_ipc_binary(b"raw", &sink), IpcOutcome::Ignored));
}

#[test]
fn additional_data_wire_shapes_are_stable() {
    let binary: serde_json::Value = serde_json::from_str(&binary_additional_data(5)).expect("binary json");
    assert_eq!(binary, serde_json::json!({ "type": "binary", "length": 5 }));

    let with_metadata: serde_json::Value =
        serde_json::from_str(&binary_additional_data_with_metadata(5, "{\"id\":4,\"revision\":2}").expect("metadata json"))
            .expect("binary metadata json");
    assert_eq!(
        with_metadata,
        serde_json::json!({ "type": "binary", "length": 5, "metadata": { "id": 4, "revision": 2 } })
    );
    let invalid = binary_additional_data_with_metadata(5, "not-json").expect_err("invalid metadata");
    assert_eq!(invalid.code(), Some("invalid_metadata"));

    let descriptor =
        ResourceDescriptor { id: 9, kind: "image/png".into(), length: 120, access: ResourceAccess::ReadWrite, generation: 3 };
    let resource: serde_json::Value = serde_json::from_str(&resource_additional_data(&descriptor)).expect("resource json");
    assert_eq!(
        resource,
        serde_json::json!({
            "type": "resource",
            "id": 9,
            "kind": "image/png",
            "length": 120,
            "access": "read-write",
            "generation": 3,
        })
    );
}

#[test]
fn host_error_carries_code_stage_hresult_and_attempted() {
    let error = WebViewError::host("webview2_runtime_missing", "resolve_runtime", "missing runtime")
        .with_hresult(0x8000_4005u32 as i32)
        .with_attempted(["HKLM\\EdgeUpdate", "HKCU\\EdgeUpdate"]);
    assert_eq!(error.code(), Some("webview2_runtime_missing"));
    assert_eq!(error.stage(), Some("resolve_runtime"));
    assert_eq!(error.hresult(), Some(0x8000_4005u32 as i32));
    assert_eq!(error.capability(), None);
    assert_eq!(error.platform(), None);
    let text = error.to_string();
    assert!(text.contains("webview2_runtime_missing (stage resolve_runtime): missing runtime"));
    assert!(text.contains("hresult=0x80004005"));
    assert!(text.contains("tried: HKLM\\EdgeUpdate, HKCU\\EdgeUpdate"));
}
