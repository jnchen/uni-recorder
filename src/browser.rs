//! Chromium extension bridge.
//!
//! The recorder listens on localhost. Chrome launches `uni-recorder native-host`, which
//! connects to that socket and forwards messages to the extension. The extension
//! resolves a screen point to a DOM selector and a frame chain, including
//! cross-origin iframes.

use crate::model::{DomIdentity, DomStatus, FrameHop, Point, Target};
use anyhow::Context;
use serde::{Deserialize, Serialize};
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
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct Bridge {
    requests: Mutex<Option<Sender<Pending>>>,
}

struct Pending {
    payload: serde_json::Value,
    reply: Sender<serde_json::Value>,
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

/// Start the localhost bridge and install native-messaging manifests for this binary.
pub fn start() {
    let _ = BRIDGE.get_or_init(|| {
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

pub fn enrich(target: &mut Target, point: Point) {
    if !is_chromium_browser(target) {
        crate::debuglog::write(format!(
            "plugin skipped: not recognized as Chromium. process={:?} app={:?} role={:?} name={:?} window={:?}",
            target.process_name, target.application, target.role, target.name, target.window_title
        ));
        return;
    }
    crate::debuglog::write(format!(
        "plugin query start ({},{}) process={:?} role={:?} name={:?}",
        point.x, point.y, target.process_name, target.role, target.name
    ));
    start();
    match hit(point) {
        Ok(dom) => {
            crate::debuglog::write(format!(
                "plugin query ok selector={:?} xpath={:?} status={:?}",
                dom.selector, dom.xpath, dom.status
            ));
            if target.html_id.is_none() {
                target.html_id = dom.html_id.clone();
            }
            if target.html_tag.is_none() {
                target.html_tag = dom.html_tag.clone();
            }
            if target.html_class.is_none() {
                target.html_class = dom.html_class.clone();
            }
            target.dom = Some(dom);
        }
        Err(err) => {
            crate::debuglog::write(format!("plugin query failed: {err:#}"));
            target.dom = Some(DomIdentity::unavailable(format!(
                "Chromium extension did not return a DOM selector: {err}"
            )));
        }
    }
}

pub fn wait_for_extension(timeout: Duration) -> bool {
    start();
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        if let Ok(reply) = request(serde_json::json!({"id": id, "op": "ping"})) {
            if reply.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                return true;
            }
        }
        thread::sleep(Duration::from_millis(150));
    }
    false
}

pub fn hit(point: Point) -> anyhow::Result<DomIdentity> {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    let reply = request(serde_json::json!({
        "id": id,
        "op": "hit",
        "x": point.x,
        "y": point.y,
    }))?;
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
        "op": "resolve",
        "frame_chain": dom.frame_chain,
        "selector": dom.selector,
        "selector_kind": dom.selector_kind,
        "shadow_path": dom.shadow_path,
        "page_url": dom.page_url,
    }))
}

fn request(payload: serde_json::Value) -> anyhow::Result<serde_json::Value> {
    let bridge = BRIDGE.get().context("browser bridge is not started")?;
    let tx = bridge
        .requests
        .lock()
        .unwrap()
        .clone()
        .context("browser bridge is not accepting requests")?;
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(Pending {
        payload,
        reply: reply_tx,
    })
    .context("browser bridge thread stopped")?;
    reply_rx
        .recv_timeout(Duration::from_millis(5000))
        .context("Chromium extension did not answer")
}

fn serve(rx: Receiver<Pending>) -> anyhow::Result<()> {
    let (listener, port) = bind_listener()?;
    write_bridge_info(port)?;
    log::info!("browser bridge listening on 127.0.0.1:{port}");
    listener.set_nonblocking(true)?;
    let mut client: Option<(BufReader<TcpStream>, TcpStream)> = None;
    loop {
        // A reconnecting native host must replace a stale connection. Chrome starts
        // a new host each time the extension calls connectNative.
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                let writer = stream.try_clone()?;
                client = Some((BufReader::new(stream), writer));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(err) => return Err(err.into()),
        }
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(pending) => {
                let Some((reader, writer)) = client.as_mut() else {
                    let _ = pending.reply.send(serde_json::json!({
                        "ok": false,
                        "error": "Chromium extension is not connected"
                    }));
                    continue;
                };
                if let Err(err) = write_line(writer, &pending.payload) {
                    log::warn!("browser bridge write failed: {err}");
                    client = None;
                    let _ = pending.reply.send(serde_json::json!({
                        "ok": false,
                        "error": "Chromium extension connection dropped"
                    }));
                    continue;
                }
                match read_line(reader) {
                    Ok(value) => {
                        let _ = pending.reply.send(value);
                    }
                    Err(err) => {
                        log::warn!("browser bridge read failed: {err}");
                        client = None;
                        let _ = pending.reply.send(serde_json::json!({
                            "ok": false,
                            "error": "Chromium extension connection dropped"
                        }));
                    }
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

fn read_line(reader: &mut BufReader<TcpStream>) -> anyhow::Result<serde_json::Value> {
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(5000)))?;
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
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
