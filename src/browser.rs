//! Chromium extension bridge.
//!
//! The recorder listens on localhost. Chrome launches `uni-recorder native-host`, which
//! connects to that socket and forwards messages to the extension. The extension
//! resolves a screen point to a DOM selector and a frame chain, including
//! cross-origin iframes.

use crate::model::{DomIdentity, DomStatus, FrameHop, Point, Target};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

const HOST_NAME: &str = "com.uni_recorder.bridge";
const EXTENSION_ID: &str = "cmpknbmpbafhkbhdkgahlmnhbbgcpdno";
const BASE_PORT: u16 = 17321;

static BRIDGE: OnceLock<Bridge> = OnceLock::new();
/// Set by command-line modes (hit-test, resolve-dom). They must not open their
/// own bridge listener: that binds the next free port and rewrites bridge.json,
/// so the extension's native host would later reconnect to a dead port, and the
/// command itself never sees the extension that is connected to the recorder
/// window. Instead they forward requests to the running recorder's bridge.
static FORWARD_TO_RECORDER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn use_running_recorder_bridge() {
    FORWARD_TO_RECORDER.store(true, Ordering::SeqCst);
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct Bridge {
    requests: Mutex<Option<Sender<Pending>>>,
}

struct Pending {
    payload: serde_json::Value,
    reply: Sender<serde_json::Value>,
    /// How long the bridge may block reading the extension reply.
    /// Must match the caller's recv_timeout so a timed-out hover query
    /// does not leave the bridge stuck for the full recorded wait.
    read_timeout: Duration,
    req_id: u64,
    is_hover: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct BridgeInfo {
    host: String,
    port: u16,
}

pub fn extension_id() -> &'static str {
    EXTENSION_ID
}

pub fn is_chromium_browser(target: &Target) -> bool {
    let name = target
        .process_name
        .as_deref()
        .or(target.application.as_deref())
        .unwrap_or("")
        .to_ascii_lowercase();
    [
        "chrome",
        "chromium",
        "msedge",
        "brave",
        "opera",
        "vivaldi",
    ]
    .iter()
    .any(|needle| name.contains(needle))
}

fn looks_like_web_accessibility(target: &Target) -> bool {
    if target.html_tag.is_some() || target.html_id.is_some() || target.page_url.is_some() {
        return true;
    }
    let role = target
        .role
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        role.as_str(),
        "document"
            | "web area"
            | "rootwebarea"
            | "paragraph"
            | "link"
            | "heading"
            | "section"
            | "article"
            | "list item"
            | "table cell"
            | "cell"
            | "entry"
            | "combo box"
            | "check box"
            | "radio button"
            | "static text"
            | "text"
    )
}

/// Decide whether extension bounds may replace the accessibility highlight.
///
/// Reject boxes that miss the pointer, and reject low-overlap boxes when
/// accessibility already named a desktop control under the cursor — that pattern
/// is the buried Chromium page under another window.
fn accept_plugin_bounds(target: &Target, point: Point, dom_bounds: crate::model::Bounds) -> bool {
    if !dom_bounds.contains(point) {
        return false;
    }
    let Some(a11y) = target.bounds else {
        return true;
    };
    if !a11y.contains(point) {
        return true;
    }
    let overlap = bounds_intersection_area(a11y, dom_bounds);
    let a11y_area = a11y.area().max(1);
    let dom_area = dom_bounds.area().max(1);
    // Correct web case: large document/section + tight DOM child → overlap ≈ DOM area.
    // Wrong buried-page case: Thunar panel + Bootstrap paragraph share a thin strip.
    if overlap * 2 < a11y_area.min(dom_area) && !looks_like_web_accessibility(target) {
        return false;
    }
    true
}

fn bounds_intersection_area(a: crate::model::Bounds, b: crate::model::Bounds) -> i64 {
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    let x2 = (a.x + a.width).min(b.x + b.width);
    let y2 = (a.y + a.height).min(b.y + b.height);
    let w = (x2 - x1).max(0);
    let h = (y2 - y1).max(0);
    i64::from(w) * i64::from(h)
}

/// Start the localhost bridge and install native-messaging manifests for this binary.
pub fn start() {
    let _ = BRIDGE.get_or_init(|| {
        if FORWARD_TO_RECORDER.load(Ordering::SeqCst) {
            let (tx, rx) = mpsc::channel();
            thread::Builder::new()
                .name("uni-recorder-bridge-forward".into())
                .spawn(move || forward_requests(rx))
                .ok();
            return Bridge {
                requests: Mutex::new(Some(tx)),
            };
        }
        if let Err(err) = install_native_manifests() {
            log::warn!("could not install Chromium native messaging manifest: {err:#}");
        }
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("uni-recorder-browser-bridge".into())
            .spawn(move || {
                if let Err(err) = serve(rx) {
                    log::warn!("browser bridge stopped: {err:#}");
                }
            })
            .ok();
        Bridge {
            requests: Mutex::new(Some(tx)),
        }
    });
}

/// Wait used by recorded clicks and annotations for the extension's DOM selector.
/// Set from config at startup and whenever the settings screen changes it.
static RECORDED_TIMEOUT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(5000);

pub fn set_recorded_timeout_ms(ms: u64) {
    let ms = ms.clamp(
        crate::config::DOM_TIMEOUT_MIN_MS,
        crate::config::DOM_TIMEOUT_MAX_MS,
    );
    RECORDED_TIMEOUT_MS.store(ms, std::sync::atomic::Ordering::SeqCst);
}

pub fn recorded_timeout_ms() -> u64 {
    RECORDED_TIMEOUT_MS.load(std::sync::atomic::Ordering::SeqCst)
}

pub fn enrich(target: &mut Target, point: Point) {
    enrich_with_timeout(
        target,
        point,
        Duration::from_millis(recorded_timeout_ms()),
        true,
    );
}

/// Hover highlighting prefers a short stall over flashing the whole page.
pub fn enrich_hover(target: &mut Target, point: Point) {
    enrich_with_timeout(target, point, Duration::from_millis(350), false);
}

fn enrich_with_timeout(target: &mut Target, point: Point, timeout: Duration, recorded: bool) {
    if !is_chromium_browser(target) {
        crate::debuglog::write(format!(
            "plugin skipped: not recognized as Chromium. process={:?} app={:?} role={:?} name={:?} window={:?}",
            target.process_name, target.application, target.role, target.name, target.window_title
        ));
        return;
    }
    crate::debuglog::write(format!(
        "plugin query start ({},{}) process={:?} role={:?} name={:?} timeout={}ms",
        point.x,
        point.y,
        target.process_name,
        target.role,
        target.name,
        timeout.as_millis()
    ));
    start();
    match hit_with_timeout(point, timeout, !recorded) {
        Ok(dom) => {
            crate::debuglog::write(format!(
                "plugin query ok selector={:?} xpath={:?} status={:?} bounds={:?}",
                dom.selector, dom.xpath, dom.status, dom.bounds
            ));
            let bounds_accepted = match dom.bounds {
                Some(bounds) => accept_plugin_bounds(target, point, bounds),
                None => true,
            };
            let buried_desktop = target.bounds.map(|b| b.contains(point)).unwrap_or(false)
                && !looks_like_web_accessibility(target)
                && !bounds_accepted;
            if buried_desktop {
                crate::debuglog::write(format!(
                    "plugin result rejected (buried page under desktop control): pointer ({},{}) a11y={:?} dom={:?}",
                    point.x, point.y, target.bounds, dom.bounds
                ));
            } else {
                if target.html_id.is_none() {
                    target.html_id = dom.html_id.clone();
                }
                if target.html_tag.is_none() {
                    target.html_tag = dom.html_tag.clone();
                }
                if target.html_class.is_none() {
                    target.html_class = dom.html_class.clone();
                }
                if let Some(bounds) = dom.bounds {
                    if bounds_accepted {
                        // DOM getBoundingClientRect mapped to physical screen pixels is
                        // usually tighter and more faithful than Chromium's UIA box.
                        target.bounds = Some(bounds);
                    } else {
                        crate::debuglog::write(format!(
                            "plugin bounds rejected: pointer ({},{}) a11y={:?} dom={:?}",
                            point.x, point.y, target.bounds, bounds
                        ));
                    }
                }
                target.dom = Some(dom);
            }
        }
        Err(err) => {
            crate::debuglog::write(format!("plugin query failed: {err:#}"));
            // Hover uses a short timeout; do not stamp Unavailable onto the
            // live hover target or a later click may cache a false failure.
            // Recorded queries always stamp the failure, even if the configured
            // wait is short; hover never does.
            if recorded && target.dom.is_none() {
                target.dom = Some(DomIdentity::unavailable(format!(
                    "Chromium extension did not return a DOM selector: {err}"
                )));
            }
        }
    }
}

pub fn wait_for_extension(timeout: Duration) -> bool {
    start();
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        if let Ok(reply) = request(serde_json::json!({"id": id, "req_id": id, "op": "ping"})) {
            if reply.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                return true;
            }
        }
        thread::sleep(Duration::from_millis(150));
    }
    false
}

pub fn hit(point: Point) -> anyhow::Result<DomIdentity> {
    hit_with_timeout(point, Duration::from_millis(5000), false)
}

fn hit_with_timeout(
    point: Point,
    timeout: Duration,
    is_hover: bool,
) -> anyhow::Result<DomIdentity> {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    let reply = request_with_timeout(
        serde_json::json!({
            "id": id,
            "req_id": id,
            "op": "hit",
            "x": point.x,
            "y": point.y,
            "hover": is_hover,
            "timeout_ms": timeout.as_millis() as u64,
        }),
        timeout,
        is_hover,
    )?;
    if reply.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        anyhow::bail!(
            "{}",
            reply
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("extension hit test failed")
        );
    }
    let dom = reply
        .get("dom")
        .cloned()
        .context("extension reply had no dom object")?;
    Ok(serde_json::from_value(dom)?)
}

pub fn resolve(dom: &DomIdentity) -> anyhow::Result<serde_json::Value> {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    request(serde_json::json!({
        "id": id,
        "req_id": id,
        "op": "resolve",
        "frame_chain": dom.frame_chain,
        "selector": dom.selector,
        "selector_kind": dom.selector_kind,
        "shadow_path": dom.shadow_path,
        "page_url": dom.page_url,
    }))
}

fn request(payload: serde_json::Value) -> anyhow::Result<serde_json::Value> {
    request_with_timeout(payload, Duration::from_millis(5000), false)
}

fn extract_req_id(value: &serde_json::Value) -> u64 {
    value
        .get("req_id")
        .or_else(|| value.get("id"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
}

fn request_with_timeout(
    payload: serde_json::Value,
    timeout: Duration,
    is_hover: bool,
) -> anyhow::Result<serde_json::Value> {
    let bridge = BRIDGE.get().context("browser bridge is not started")?;
    let tx = bridge
        .requests
        .lock()
        .unwrap()
        .clone()
        .context("browser bridge is not accepting requests")?;
    let req_id = extract_req_id(&payload);
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(Pending {
        payload,
        reply: reply_tx,
        read_timeout: timeout,
        req_id,
        is_hover,
    })
    .context("browser bridge thread stopped")?;
    reply_rx
        .recv_timeout(timeout)
        .context("Chromium extension did not answer")
}

fn forward_requests(rx: Receiver<Pending>) {
    while let Ok(pending) = rx.recv() {
        let reply = forward_one(&pending.payload, pending.read_timeout).unwrap_or_else(|err| {
            serde_json::json!({
                "ok": false,
                "error": format!("could not reach the running recorder's Chromium bridge: {err:#}"),
            })
        });
        let _ = pending.reply.send(reply);
    }
}

/// Ports that may belong to a recorder bridge: the port in bridge.json first,
/// then the fixed range. bridge.json can be stale, so it is only a hint.
fn candidate_bridge_ports() -> Vec<u16> {
    let mut ports = Vec::new();
    if let Ok(info) = read_bridge_info() {
        ports.push(info.port);
    }
    for offset in 0..8 {
        let port = BASE_PORT + offset;
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    ports
}

fn forward_one(payload: &serde_json::Value, timeout: Duration) -> anyhow::Result<serde_json::Value> {
    let mut last = None;
    for port in candidate_bridge_ports() {
        let Ok(stream) = TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(300),
        ) else {
            continue;
        };
        match forward_on(stream, payload, timeout) {
            Ok(Some(reply)) => return Ok(reply),
            // Not a recorder bridge, or a recorder without an extension.
            Ok(None) => continue,
            Err(err) => last = Some(err),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no recorder bridge is listening")))
}

/// Returns Ok(None) when the peer closed without answering, which means it is
/// not a bridge that accepted this diagnostic connection.
fn forward_on(
    mut stream: TcpStream,
    payload: &serde_json::Value,
    timeout: Duration,
) -> anyhow::Result<Option<serde_json::Value>> {
    let mut hello = serde_json::to_string(&serde_json::json!({"uni_recorder_diag": true}))?;
    hello.push('\n');
    stream.write_all(hello.as_bytes())?;
    let mut line = serde_json::to_string(payload)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    match read_line(&mut reader, timeout + Duration::from_secs(2)) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.to_string().contains("bridge connection closed") => Ok(None),
        Err(err) => Err(err),
    }
}

type BridgeClient = (BufReader<TcpStream>, TcpStream);

/// Send one request to the extension through the native host and read its reply,
/// discarding any late replies whose `req_id` / `id` belongs to an earlier request.
fn exchange(
    client: &mut Option<BridgeClient>,
    payload: &serde_json::Value,
    req_id: u64,
    read_timeout: Duration,
) -> serde_json::Value {
    let Some((reader, writer)) = client.as_mut() else {
        return serde_json::json!({
            "ok": false,
            "error": "Chromium extension is not connected"
        });
    };
    if let Err(err) = write_line(writer, payload) {
        log::warn!("browser bridge write failed: {err}");
        *client = None;
        return serde_json::json!({
            "ok": false,
            "error": "Chromium extension connection dropped"
        });
    }
    let deadline = std::time::Instant::now() + read_timeout;
    loop {
        let now = std::time::Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        if remaining.is_zero() {
            return serde_json::json!({
                "ok": false,
                "error": "Chromium extension did not answer"
            });
        }
        match read_line(reader, remaining) {
            Ok(value) => {
                let reply_id = extract_req_id(&value);
                if req_id == 0 || reply_id == req_id {
                    return value;
                }
                crate::debuglog::write(format!(
                    "plugin discarding stale reply req_id={} expected={}",
                    reply_id, req_id
                ));
            }
            Err(err) => {
                log::warn!("browser bridge read failed: {err}");
                // Timed-out hover queries must free the bridge. Only drop
                // the client when the socket itself looks dead.
                let timed_out = err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| {
                        matches!(
                            io.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        )
                    })
                    || err.to_string().contains("timed out")
                    || err.to_string().contains("TimedOut");
                if !timed_out {
                    *client = None;
                }
                return serde_json::json!({
                    "ok": false,
                    "error": if timed_out {
                        "Chromium extension did not answer"
                    } else {
                        "Chromium extension connection dropped"
                    }
                });
            }
        }
    }
}

/// Queue a pending bridge request while dropping stale hover queries and
/// prioritizing recorded (non-hover) queries ahead of hover queries.
fn enqueue_pending(queue: &mut VecDeque<Pending>, pending: Pending) {
    if pending.is_hover {
        // Drop any older queued hover query so only the latest pointer sample runs.
        queue.retain(|item| !item.is_hover);
        queue.push_back(pending);
    } else {
        // Insert recorded queries before any waiting hover query.
        if let Some(pos) = queue.iter().position(|item| item.is_hover) {
            queue.insert(pos, pending);
        } else {
            queue.push_back(pending);
        }
    }
}

fn handle_pending(pending: Pending, client: &mut Option<BridgeClient>) {
    let reply = exchange(client, &pending.payload, pending.req_id, pending.read_timeout);
    let _ = pending.reply.send(reply);
}

/// A command-line hit-test or resolve-dom asks through the running recorder.
/// The first line is the hello, the second is the request.
fn serve_diagnostic(stream: TcpStream, client: &mut Option<BridgeClient>) {
    let mut reader = BufReader::new(stream);
    let mut hello = String::new();
    if reader.read_line(&mut hello).is_err() {
        return;
    }
    let mut request = String::new();
    let _ = reader.get_ref().set_read_timeout(Some(Duration::from_secs(3)));
    if reader.read_line(&mut request).unwrap_or(0) == 0 {
        return;
    }
    let reply = match serde_json::from_str::<serde_json::Value>(request.trim()) {
        Ok(payload) => {
            let timeout = Duration::from_millis(recorded_timeout_ms().max(5000));
            let req_id = extract_req_id(&payload);
            exchange(client, &payload, req_id, timeout)
        }
        Err(err) => serde_json::json!({"ok": false, "error": format!("bad diagnostic request: {err}")}),
    };
    let mut writer = reader.into_inner();
    let _ = write_line(&mut writer, &reply);
}

fn serve(rx: Receiver<Pending>) -> anyhow::Result<()> {
    let (listener, port) = bind_listener()?;
    write_bridge_info(port)?;
    log::info!("browser bridge listening on 127.0.0.1:{port}");
    listener.set_nonblocking(true)?;
    let mut client: Option<(BufReader<TcpStream>, TcpStream)> = None;
    // Connections that have not yet identified themselves. The native host is
    // silent until the recorder sends it a request; a command-line diagnostic
    // sends a hello line right away.
    let mut fresh: Vec<(TcpStream, std::time::Instant)> = Vec::new();
    let mut queue: VecDeque<Pending> = VecDeque::new();
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(true)?;
                fresh.push((stream, std::time::Instant::now()));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(err) => return Err(err.into()),
        }
        let mut index = 0;
        while index < fresh.len() {
            let mut buf = [0u8; 512];
            let peeked = fresh[index].0.peek(&mut buf);
            let waited = fresh[index].1.elapsed();
            match peeked {
                Ok(0) => {
                    fresh.remove(index);
                }
                Ok(n) => {
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if text.contains('\n') {
                        let (stream, _) = fresh.remove(index);
                        stream.set_nonblocking(false)?;
                        if text.trim_start().starts_with("{\"uni_recorder_diag\"") {
                            serve_diagnostic(stream, &mut client);
                        } else {
                            let writer = stream.try_clone()?;
                            client = Some((BufReader::new(stream), writer));
                        }
                    } else if waited > Duration::from_millis(1500) {
                        let (stream, _) = fresh.remove(index);
                        stream.set_nonblocking(false)?;
                        let writer = stream.try_clone()?;
                        client = Some((BufReader::new(stream), writer));
                    } else {
                        index += 1;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if waited > Duration::from_millis(150) {
                        // Silent connection: the native host.
                        let (stream, _) = fresh.remove(index);
                        stream.set_nonblocking(false)?;
                        let writer = stream.try_clone()?;
                        client = Some((BufReader::new(stream), writer));
                    } else {
                        index += 1;
                    }
                }
                Err(_) => {
                    fresh.remove(index);
                }
            }
        }
        if !fresh.is_empty() {
            thread::sleep(Duration::from_millis(10));
        }
        while let Ok(pending) = rx.try_recv() {
            enqueue_pending(&mut queue, pending);
        }
        if let Some(pending) = queue.pop_front() {
            handle_pending(pending, &mut client);
            continue;
        }
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(pending) => {
                enqueue_pending(&mut queue, pending);
                while let Ok(more) = rx.try_recv() {
                    enqueue_pending(&mut queue, more);
                }
                if let Some(next) = queue.pop_front() {
                    handle_pending(next, &mut client);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

fn bind_listener() -> anyhow::Result<(TcpListener, u16)> {
    for offset in 0..8 {
        let port = BASE_PORT + offset;
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => return Ok((listener, port)),
            Err(_) => continue,
        }
    }
    anyhow::bail!("no free localhost port for the Chromium bridge")
}

fn write_bridge_info(port: u16) -> anyhow::Result<()> {
    let path = bridge_info_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let info = BridgeInfo {
        host: "127.0.0.1".into(),
        port,
    };
    std::fs::write(path, serde_json::to_string_pretty(&info)?)?;
    Ok(())
}

pub fn bridge_info_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("uni-recorder")
        .join("bridge.json")
}

fn write_line(stream: &mut TcpStream, value: &serde_json::Value) -> anyhow::Result<()> {
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn read_line(
    reader: &mut BufReader<TcpStream>,
    timeout: Duration,
) -> anyhow::Result<serde_json::Value> {
    reader
        .get_ref()
        .set_read_timeout(Some(timeout.max(Duration::from_millis(50))))?;
    let mut line = String::new();
    let n = reader.read_line(&mut line).map_err(|err| {
        if matches!(
            err.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            anyhow::anyhow!("Chromium extension read timed out")
        } else {
            err.into()
        }
    })?;
    if n == 0 {
        anyhow::bail!("bridge connection closed");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// Chrome native-messaging host. Speaks length-prefixed JSON on stdio and
/// forwards each recorder request to the extension.
pub fn run_native_host() -> anyhow::Result<()> {
    let info = read_bridge_info_retry()?;
    let stream = connect_bridge(&info)?;
    let mut socket_reader = BufReader::new(stream.try_clone()?);
    let mut socket_writer = stream;
    // The host can be blocked reading the browser's stdin. If the recorder
    // window exits, the bridge socket closes and this process must exit too,
    // otherwise the executable stays locked.
    if let Ok(mut watch) = socket_writer.try_clone() {
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                match watch.peek(&mut buf) {
                    Ok(0) => std::process::exit(0),
                    Ok(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock
                        || err.kind() == std::io::ErrorKind::TimedOut
                        || err.kind() == std::io::ErrorKind::Interrupted =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                    Err(_) => std::process::exit(0),
                }
            }
        });
    }
    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    loop {
        let mut line = String::new();
        let n = socket_reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let request: serde_json::Value = serde_json::from_str(line.trim())?;
        write_native(&mut stdout, &request)?;
        let reply = read_native(&mut stdin)?;
        write_line(&mut socket_writer, &reply)?;
    }
    Ok(())
}

fn connect_bridge(info: &BridgeInfo) -> anyhow::Result<TcpStream> {
    let mut last = None;
    for _ in 0..40 {
        match TcpStream::connect((info.host.as_str(), info.port)) {
            Ok(stream) => return Ok(stream),
            Err(err) => {
                last = Some(err);
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Err(last.unwrap()).context(format!(
        "connect to recorder bridge on {}:{}",
        info.host, info.port
    ))
}

fn read_bridge_info() -> anyhow::Result<BridgeInfo> {
    let path = bridge_info_path();
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("read {}", path.display()))?;
    Ok(serde_json::from_str(&text)?)
}

fn read_bridge_info_retry() -> anyhow::Result<BridgeInfo> {
    let mut last = None;
    for _ in 0..40 {
        match read_bridge_info() {
            Ok(info) => return Ok(info),
            Err(err) => {
                last = Some(err);
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Err(last.unwrap())
}

fn write_native(stdout: &mut impl Write, value: &serde_json::Value) -> anyhow::Result<()> {
    let body = serde_json::to_vec(value)?;
    let len = (body.len() as u32).to_le_bytes();
    stdout.write_all(&len)?;
    stdout.write_all(&body)?;
    stdout.flush()?;
    Ok(())
}

fn read_native(stdin: &mut impl std::io::Read) -> anyhow::Result<serde_json::Value> {
    let mut len_buf = [0u8; 4];
    stdin.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    let mut body = vec![0u8; len];
    stdin.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

pub fn install_native_manifests() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let manifest = serde_json::json!({
        "name": HOST_NAME,
        "description": "Uni-Recorder bridge",
        "path": exe,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{EXTENSION_ID}/")]
    });
    let body = serde_json::to_string_pretty(&manifest)?;
    for dir in native_manifest_dirs() {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("{HOST_NAME}.json")), &body)?;
    }
    #[cfg(windows)]
    install_windows_registry(&exe)?;
    Ok(())
}

pub fn native_manifest_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "linux")]
    if let Some(config) = dirs::config_dir() {
        for name in [
            "google-chrome",
            "chromium",
            "microsoft-edge",
            "BraveSoftware/Brave-Browser",
            "opera",
            "vivaldi",
        ] {
            dirs.push(config.join(name).join("NativeMessagingHosts"));
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = dirs::home_dir() {
        let base = home.join("Library/Application Support");
        for name in [
            "Google/Chrome",
            "Chromium",
            "Microsoft Edge",
            "BraveSoftware/Brave-Browser",
            "com.operasoftware.Opera",
            "Vivaldi",
        ] {
            dirs.push(base.join(name).join("NativeMessagingHosts"));
        }
    }
    #[cfg(windows)]
    if let Some(local) = dirs::data_local_dir() {
        dirs.push(local.join("uni-recorder"));
    }
    dirs
}

#[cfg(windows)]
fn install_windows_registry(exe: &std::path::Path) -> anyhow::Result<()> {
    let manifest = dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("uni-recorder")
        .join(format!("{HOST_NAME}.json"));
    let _ = exe;
    for key in windows_native_messaging_keys() {
        let mut command = std::process::Command::new("reg");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let status = command
            .args([
                "add",
                key,
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                &manifest.to_string_lossy(),
                "/f",
            ])
            .status();
        if let Err(err) = status {
            log::warn!("native messaging registry update failed: {err}");
        }
    }
    Ok(())
}

/// Windows registry keys Chromium-family browsers consult for native hosts.
/// Chrome reads the Google key. Edge reads its own key, then Chromium and Chrome.
/// Chromium, Brave, Opera, and Vivaldi builds commonly read Chromium and Chrome
/// keys; the browser-specific keys are written as well so a missing Chrome
/// install does not hide the host.
#[cfg(windows)]
fn windows_native_messaging_keys() -> &'static [&'static str] {
    &[
        r"HKCU\Software\Google\Chrome\NativeMessagingHosts\com.uni_recorder.bridge",
        r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.uni_recorder.bridge",
        r"HKCU\Software\Chromium\NativeMessagingHosts\com.uni_recorder.bridge",
        r"HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.uni_recorder.bridge",
        r"HKCU\Software\Vivaldi\NativeMessagingHosts\com.uni_recorder.bridge",
        r"HKCU\Software\Opera Software\NativeMessagingHosts\com.uni_recorder.bridge",
    ]
}

/// Used by the readable export and tests.
pub fn frame_chain_label(chain: &[FrameHop]) -> String {
    chain
        .iter()
        .enumerate()
        .map(|(index, hop)| {
            if index == 0 {
                "top".to_string()
            } else if let Some(selector) = &hop.iframe_selector {
                match &hop.iframe_xpath {
                    Some(xpath) => format!("iframe {selector} xpath={xpath}"),
                    None => format!(
                        "iframe {selector} xpath= unavailable ({})",
                        hop.iframe_xpath_limitation
                            .as_deref()
                            .unwrap_or("absolute XPath could not be built")
                    ),
                }
            } else {
                "iframe".to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" > ")
}

pub fn status_label(status: DomStatus) -> &'static str {
    match status {
        DomStatus::Resolved => "resolved",
        DomStatus::Partial => "partial",
        DomStatus::Unavailable => "unavailable",
    }
}

#[cfg(test)]
mod bridge_queue_tests {
    use super::*;

    #[test]
    fn enqueue_drops_stale_hover_and_prioritizes_recorded() {
        let mut queue = VecDeque::new();
        let (tx1, rx1) = mpsc::channel();
        let (tx2, _rx2) = mpsc::channel();
        let (tx3, _rx3) = mpsc::channel();
        enqueue_pending(
            &mut queue,
            Pending {
                payload: serde_json::json!({"id": 1, "req_id": 1}),
                reply: tx1,
                read_timeout: Duration::from_millis(350),
                req_id: 1,
                is_hover: true,
            },
        );
        enqueue_pending(
            &mut queue,
            Pending {
                payload: serde_json::json!({"id": 2, "req_id": 2}),
                reply: tx2,
                read_timeout: Duration::from_millis(350),
                req_id: 2,
                is_hover: true,
            },
        );
        // First hover request was dropped immediately.
        assert!(rx1.try_recv().is_err());
        enqueue_pending(
            &mut queue,
            Pending {
                payload: serde_json::json!({"id": 3, "req_id": 3}),
                reply: tx3,
                read_timeout: Duration::from_millis(5000),
                req_id: 3,
                is_hover: false,
            },
        );
        assert_eq!(queue.len(), 2);
        assert_eq!(queue[0].req_id, 3);
        assert_eq!(queue[1].req_id, 2);
    }

    #[test]
    fn exchange_discards_stale_req_id_reply() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            // Send a late reply for an old req_id first, then the matching reply.
            write_line(&mut writer, &serde_json::json!({"id": 10, "req_id": 10, "ok": true, "stale": true})).unwrap();
            write_line(&mut writer, &serde_json::json!({"id": 11, "req_id": 11, "ok": true, "fresh": true})).unwrap();
        });
        let stream = TcpStream::connect(addr).unwrap();
        let writer = stream.try_clone().unwrap();
        let mut client = Some((BufReader::new(stream), writer));
        let reply = exchange(
            &mut client,
            &serde_json::json!({"id": 11, "req_id": 11, "op": "ping"}),
            11,
            Duration::from_secs(2),
        );
        assert_eq!(reply.get("fresh").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(extract_req_id(&reply), 11);
        server.join().unwrap();
    }
}
