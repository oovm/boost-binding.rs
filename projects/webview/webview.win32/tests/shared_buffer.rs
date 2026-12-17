//! 真实 WebView2 共享缓冲区验收：二进制消息、可写资源回填与释放。
//!
//! 需要本机 WebView2 Runtime 与可创建窗口的桌面会话；默认忽略，显式
//! `cargo test -p webview-win32 --test shared_buffer -- --ignored` 运行。

#![cfg(windows)]

use std::{
    fs,
    sync::{Arc, Mutex},
    thread::sleep,
    time::{Duration, Instant},
};

use webview_types::{Capability, IpcHandler, IpcOutcome, IpcSink, OpenOptions, ResourceAccess, WebViewHost};
use webview_win32::Win32Backend;

struct Collect(Arc<Mutex<Vec<String>>>);

impl IpcHandler for Collect {
    fn on_ipc(&mut self, message: &str, _sink: &IpcSink) -> IpcOutcome {
        self.0.lock().expect("messages lock").push(message.to_owned());
        IpcOutcome::Ignored
    }
}

fn pump_until(host: &mut WebViewHost<Win32Backend>, messages: &Arc<Mutex<Vec<String>>>, needle: &str, timeout: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if !host.pump() {
            return false;
        }
        if messages.lock().expect("messages lock").iter().any(|message| message.contains(needle)) {
            return true;
        }
        sleep(Duration::from_millis(5));
    }
    false
}

fn message_with(messages: &Arc<Mutex<Vec<String>>>, needle: &str) -> Option<serde_json::Value> {
    let messages = messages.lock().expect("messages lock");
    messages
        .iter()
        .filter(|message| message.contains(needle))
        .filter_map(|message| serde_json::from_str::<serde_json::Value>(message).ok())
        .next()
}

#[test]
#[ignore = "needs a real WebView2 Runtime and desktop window station"]
fn shared_buffers_carry_binary_messages_and_writable_resources() {
    let page_dir = std::env::temp_dir().join(format!("webview-shared-buffer-{}", std::process::id()));
    let _ = fs::remove_dir_all(&page_dir);
    fs::create_dir_all(&page_dir).expect("create page dir");
    fs::write(
        page_dir.join("index.html"),
        r#"<!doctype html><meta charset="utf-8"><body><script>
const webview = window.chrome && window.chrome.webview;
if (webview) {
  webview.addEventListener("sharedbufferreceived", (event) => {
    const additional = event.additionalData || {};
    if (additional.type === "binary") {
      const buffer = event.getBuffer();
      const bytes = Array.from(new Uint8Array(buffer));
      webview.postMessage(JSON.stringify({ event: "binary", additional, bytes }));
      webview.releaseBuffer(buffer);
      return;
    }
    if (additional.type === "resource") {
      const buffer = event.getBuffer();
      const bytes = Array.from(new Uint8Array(buffer));
      webview.postMessage(JSON.stringify({ event: "resource", additional, bytes }));
      if (additional.access === "read-write") {
        const view = new Uint8Array(buffer);
        for (let index = 0; index < view.length; index += 1) {
          view[index] = 0x41 + (index % 26);
        }
        webview.postMessage(JSON.stringify({ event: "resource-written", id: additional.id }));
      }
      webview.releaseBuffer(buffer);
    }
  });
  webview.postMessage(JSON.stringify({ event: "ready" }));
}
</script></body>"#,
    )
    .expect("write index");

    let messages = Arc::new(Mutex::new(Vec::new()));
    let options = OpenOptions::from_content_dir(page_dir.to_string_lossy().to_string(), "shared buffer probe").with_hidden(true);
    let mut host = WebViewHost::<Win32Backend>::open(options, Box::new(Collect(messages.clone()))).expect("open hidden window");
    assert!(pump_until(&mut host, &messages, "\"ready\"", Duration::from_secs(20)), "page never reported ready: {:?}", messages);
    // 页面就绪后 WebView2 可能仍在挂载共享缓冲区接口；失败时重试到超时。
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match host.post_binary_with_metadata(b"\x00\x01hello", "{\"kind\":\"ping\"}") {
            Ok(()) => break,
            Err(error) if Instant::now() < deadline => {
                assert_ne!(error.capability(), Some(Capability::BinaryMessages), "win32 must not report missing binary capability");
                sleep(Duration::from_millis(25));
            }
            Err(error) => panic!("post binary failed: {error}"),
        }
    }
    assert!(pump_until(&mut host, &messages, "\"event\":\"binary\"", Duration::from_secs(10)), "page never received the binary message");
    let binary = message_with(&messages, "\"event\":\"binary\"").expect("binary message json");
    assert_eq!(binary["additional"]["type"], "binary");
    assert_eq!(binary["additional"]["length"], 7);
    assert_eq!(binary["additional"]["metadata"]["kind"], "ping");
    assert_eq!(binary["bytes"], serde_json::json!([0, 1, 104, 101, 108, 108, 111]));

    let descriptor = host.post_resource(7, "image/png", ResourceAccess::ReadWrite, b"abc").expect("post writable resource");
    assert_eq!(descriptor.generation, 1);
    assert!(pump_until(&mut host, &messages, "\"event\":\"resource-written\"", Duration::from_secs(10)), "page never wrote the resource");
    let resource = message_with(&messages, "\"event\":\"resource\"").expect("resource message json");
    assert_eq!(resource["additional"]["access"], "read-write");
    assert_eq!(resource["additional"]["generation"], 1);
    assert_eq!(resource["bytes"], serde_json::json!([97, 98, 99]));
    let written = host.read_resource(7).expect("read written resource");
    assert_eq!(written, vec![b'A', b'B', b'C']);
    host.release_resource(7).expect("release resource");
    assert_eq!(host.read_resource(7).unwrap_err().code(), Some("resource_not_found"));

    let unsupported = host.post_binary_with_metadata(b"x", "not-json").expect_err("invalid metadata");
    assert_eq!(unsupported.code(), Some("invalid_metadata"));
    assert_eq!(unsupported.capability(), None);

    host.close().expect("close window");
    let _ = fs::remove_dir_all(&page_dir);
}
