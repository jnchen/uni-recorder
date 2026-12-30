//! Global input on Linux.
//!
//! X11: XInput2 raw button, key, and scroll events. Pointer motion is sampled
//! only to know the hover position for annotation; motion is never recorded.
//!
//! Wayland: the compositor does not expose a portable global input hook.
//! This module then reads evdev devices when the user has permission, and the
//! engine can also bind AT-SPI mouse/keyboard events. If neither is available
//! the limitation is reported instead of inventing events.

use super::{InputEvent, InputHandle};
use crate::config::Shortcut;
use crate::model::{MouseButton, Point};
use anyhow::Context;
use crossbeam_channel::unbounded;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::thread;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _, XIEventMask};
use x11rb::protocol::Event;
use xkbcommon::xkb;

pub fn start(record: Shortcut, annotate: Shortcut) -> anyhow::Result<InputHandle> {
    let (tx, rx) = unbounded();
    if std::env::var_os("DISPLAY").is_some() {
        let tx_x = tx.clone();
        thread::Builder::new()
            .name("uni-recorder-x11-input".into())
            .spawn(move || {
                if let Err(err) = x11_loop(tx_x, record, annotate) {
                    log::error!("X11 input hook stopped: {err:#}");
                }
            })?;
        thread::Builder::new()
            .name("uni-recorder-x11-annotate-grab".into())
            .spawn(|| {
                if let Err(err) = annotation_grab_loop() {
                    log::warn!("annotation keyboard grab unavailable: {err:#}");
                }
            })?;
        return Ok(InputHandle { events: rx });
    }

    log::warn!(
        "DISPLAY is unset; trying evdev for Wayland/global input. AT-SPI hit testing still runs."
    );
    thread::Builder::new()
        .name("uni-recorder-evdev-input".into())
        .spawn(move || {
            if let Err(err) = evdev_loop(tx) {
                log::error!("evdev input hook stopped: {err:#}");
            }
        })?;
    Ok(InputHandle { events: rx })
}

fn x11_loop(
    tx: crossbeam_channel::Sender<InputEvent>,
    _record: Shortcut,
    _annotate: Shortcut,
) -> anyhow::Result<()> {
    let (conn, screen_num) = x11rb::connect(None).context("connect to X11")?;
    let root = conn.setup().roots[screen_num].root;
    conn.xinput_xi_query_version(2, 2)?.reply()?;
    // Raw motion is sampled only so the overlay can follow the pointer.
    // The engine never records motion as a step.
    let mask = XIEventMask::RAW_MOTION
        | XIEventMask::RAW_BUTTON_PRESS
        | XIEventMask::RAW_BUTTON_RELEASE
        | XIEventMask::RAW_KEY_PRESS
        | XIEventMask::RAW_KEY_RELEASE;
    let event_mask = [xinput::EventMask {
        deviceid: xinput::Device::ALL_MASTER.into(),
        mask: vec![mask],
    }];
    conn.xinput_xi_select_events(root, &event_mask)?.check()?;

    let mut keymap = Keymap::new(&conn)?;
    let mut modifiers = ModState::default();

    loop {
        let event = conn.wait_for_event()?;
        let point = query_pointer(&conn, root).unwrap_or(Point { x: 0, y: 0 });
        let _ = tx.send(InputEvent::PointerMoved { point });
        match event {
            Event::XinputRawButtonPress(ev) => {
                if let Some(scroll) = scroll_delta(ev.detail) {
                    let _ = tx.send(InputEvent::Scroll {
                        delta_x: scroll.0,
                        delta_y: scroll.1,
                        point,
                    });
                } else if let Some(button) = mouse_button(ev.detail) {
                    let _ = tx.send(InputEvent::Button {
                        button,
                        pressed: true,
                        point,
                    });
                }
            }
            Event::XinputRawButtonRelease(ev) => {
                if scroll_delta(ev.detail).is_none() {
                    if let Some(button) = mouse_button(ev.detail) {
                        let _ = tx.send(InputEvent::Button {
                            button,
                            pressed: false,
                            point,
                        });
                    }
                }
            }
            Event::XinputRawKeyPress(ev) => {
                let info = keymap.describe(ev.detail, true);
                modifiers.apply(&info.key, true);
                let _ = tx.send(InputEvent::Key {
                    key: info.key,
                    text: info.text,
                    pressed: true,
                    ctrl: modifiers.ctrl,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                    meta: modifiers.meta,
                });
            }
            Event::XinputRawKeyRelease(ev) => {
                let info = keymap.describe(ev.detail, false);
                modifiers.apply(&info.key, false);
                let _ = tx.send(InputEvent::Key {
                    key: info.key,
                    text: None,
                    pressed: false,
                    ctrl: modifiers.ctrl,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                    meta: modifiers.meta,
                });
            }
            Event::XinputRawMotion(_) => {}
            _ => {}
        }
    }
}

/// Hold the keyboard while a note is open so the characters do not also land
/// in the focused application. XInput2 raw events are still delivered to the
/// recorder, which is what fills the annotation draft.
fn annotation_grab_loop() -> anyhow::Result<()> {
    use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, GrabStatus};
    let (conn, screen_num) = x11rb::connect(None).context("connect to X11 for annotation grab")?;
    let root = conn.setup().roots[screen_num].root;
    let mut grabbed = false;
    loop {
        let want = crate::input::annotation_capture();
        if want && !grabbed {
            // owner_events = false: every key goes to the grab, not the app
            // that had focus when the note opened.
            match conn
                .grab_keyboard(
                    false,
                    root,
                    x11rb::CURRENT_TIME,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .map(|cookie| cookie.reply())
            {
                Ok(Ok(reply)) if reply.status == GrabStatus::SUCCESS => {
                    grabbed = true;
                    focus_recorder_window(&conn, root);
                    log::info!("annotation keyboard grab active");
                }
                Ok(Ok(reply)) => log::warn!("keyboard grab status {:?}", reply.status),
                Ok(Err(err)) => log::warn!("keyboard grab failed: {err}"),
                Err(err) => log::warn!("keyboard grab request failed: {err}"),
            }
        } else if !want && grabbed {
            let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
            let _ = conn.flush();
            grabbed = false;
        }
        thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn focus_recorder_window(conn: &impl Connection, root: u32) {
    use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus};
    let Some(window) = find_window_for_pid(conn, root, std::process::id()) else {
        return;
    };
    let _ = conn.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME);
    let _ = conn.flush();
}

fn find_window_for_pid(conn: &impl Connection, window: u32, pid: u32) -> Option<u32> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let atom = conn
        .intern_atom(false, b"_NET_WM_PID")
        .ok()?
        .reply()
        .ok()?
        .atom;
    if let Ok(reply) = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
    {
        if reply.value.len() >= 4 {
            let found = u32::from_ne_bytes(reply.value[..4].try_into().ok()?);
            if found == pid {
                return Some(window);
            }
        }
    }
    let tree = conn.query_tree(window).ok()?.reply().ok()?;
    for child in tree.children.into_iter().rev() {
        if let Some(found) = find_window_for_pid(conn, child, pid) {
            return Some(found);
        }
    }
    None
}

fn query_pointer(conn: &impl Connection, root: u32) -> Option<Point> {
    let reply = x11rb::protocol::xproto::ConnectionExt::query_pointer(conn, root)
        .ok()?
        .reply()
        .ok()?;
    Some(Point {
        x: i32::from(reply.root_x),
        y: i32::from(reply.root_y),
    })
}

fn mouse_button(detail: u32) -> Option<MouseButton> {
    Some(match detail {
        1 => MouseButton::Left,
        2 => MouseButton::Middle,
        3 => MouseButton::Right,
        other if other >= 8 => MouseButton::Other(other as u16),
        _ => return None,
    })
}

fn scroll_delta(detail: u32) -> Option<(i32, i32)> {
    Some(match detail {
        4 => (0, 1),
        5 => (0, -1),
        6 => (-1, 0),
        7 => (1, 0),
        _ => return None,
    })
}

#[derive(Default)]
struct ModState {
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
}

impl ModState {
    fn apply(&mut self, key: &str, pressed: bool) {
        match key.to_ascii_lowercase().as_str() {
            "control_l" | "control_r" | "ctrl" => self.ctrl = pressed,
            "shift_l" | "shift_r" | "shift" => self.shift = pressed,
            "alt_l" | "alt_r" | "alt" | "meta_l" | "meta_r" => self.alt = pressed,
            "super_l" | "super_r" | "super" => self.meta = pressed,
            _ => {}
        }
    }
}

struct Keymap {
    state: xkb::State,
}

impl Keymap {
    fn new(conn: &impl Connection) -> anyhow::Result<Self> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = keymap_from_x11(conn, &context).or_else(|_| {
            xkb::Keymap::new_from_names(
                &context,
                "",
                "",
                "us",
                "",
                None,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
            .context("compile fallback keymap")
        })?;
        // xkb_state_new takes its own reference on the keymap.
        let state = xkb::State::new(&keymap);
        Ok(Self { state })
    }

    fn describe(&mut self, keycode: u32, pressed: bool) -> KeyInfo {
        // X11 keycodes are evdev keycodes + 8.
        let keycode = xkb::Keycode::new(keycode);
        let keysym = self.state.key_get_one_sym(keycode);
        let key = xkb::keysym_get_name(keysym);
        let text = if pressed {
            let utf = self.state.key_get_utf8(keycode);
            if utf.is_empty() {
                None
            } else {
                Some(utf)
            }
        } else {
            None
        };
        // Keep modifier state so the next key sees Shift, AltGr, and locks.
        let direction = if pressed {
            xkb::KeyDirection::Down
        } else {
            xkb::KeyDirection::Up
        };
        self.state.update_key(keycode, direction);
        KeyInfo { key, text }
    }
}

struct KeyInfo {
    key: String,
    text: Option<String>,
}

fn keymap_from_x11(conn: &impl Connection, context: &xkb::Context) -> anyhow::Result<xkb::Keymap> {
    // Prefer the live XKB keymap when the extension is present.
    let _ = conn;
    // xkbcommon-x11 needs an XCB connection; fall back to compiling from the
    // current layout names advertised by the environment.
    let layout = std::env::var("XKB_DEFAULT_LAYOUT").unwrap_or_else(|_| "us".into());
    xkb::Keymap::new_from_names(
        context,
        "",
        "",
        &layout,
        "",
        None,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .context("compile XKB keymap")
}

fn evdev_loop(tx: crossbeam_channel::Sender<InputEvent>) -> anyhow::Result<()> {
    let devices = evdev_devices()?;
    if devices.is_empty() {
        anyhow::bail!(
            "no readable /dev/input/event* devices. On Wayland, add the user to the `input` group or run under X11."
        );
    }
    log::info!("listening on {} evdev device(s)", devices.len());
    let (inner_tx, inner_rx) = unbounded::<InputEvent>();
    for path in devices {
        let tx = inner_tx.clone();
        thread::spawn(move || {
            if let Err(err) = read_evdev(&path, tx) {
                log::warn!("evdev {} stopped: {err:#}", path.display());
            }
        });
    }
    drop(inner_tx);
    let mut point = Point { x: 0, y: 0 };
    while let Ok(event) = inner_rx.recv() {
        match event {
            InputEvent::PointerMoved { point: p } => point = p,
            InputEvent::Button { button, pressed, .. } => {
                let _ = tx.send(InputEvent::Button {
                    button,
                    pressed,
                    point,
                });
            }
            InputEvent::Scroll {
                delta_x, delta_y, ..
            } => {
                let _ = tx.send(InputEvent::Scroll {
                    delta_x,
                    delta_y,
                    point,
                });
            }
            other => {
                let _ = tx.send(other);
            }
        }
    }
    Ok(())
}

fn evdev_devices() -> anyhow::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let dir = fs::read_dir("/dev/input").context("read /dev/input")?;
    for entry in dir.flatten() {
        let path = entry.path();
        let is_event = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with("event"))
            .unwrap_or(false);
        if is_event
            && fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc_nonblock())
                .open(&path)
                .is_ok()
        {
            out.push(path);
        }
    }
    Ok(out)
}

fn libc_nonblock() -> i32 {
    0o4000
}

fn read_evdev(path: &PathBuf, tx: crossbeam_channel::Sender<InputEvent>) -> anyhow::Result<()> {
    use std::io::Read;
    let mut file = fs::OpenOptions::new().read(true).open(path)?;
    // struct input_event on 64-bit: timeval (16) + type u16 + code u16 + value i32 = 24
    let mut buf = [0u8; 24];
    let mut modifiers = ModState::default();
    loop {
        file.read_exact(&mut buf)?;
        let etype = u16::from_ne_bytes([buf[16], buf[17]]);
        let code = u16::from_ne_bytes([buf[18], buf[19]]);
        let value = i32::from_ne_bytes([buf[20], buf[21], buf[22], buf[23]]);
        const EV_KEY: u16 = 1;
        const EV_REL: u16 = 2;
        if etype == EV_REL {
            // Relative motion is used only to keep a pointer estimate; never recorded.
            continue;
        }
        if etype != EV_KEY {
            continue;
        }
        let pressed = value != 0;
        if let Some(button) = evdev_button(code) {
            let _ = tx.send(InputEvent::Button {
                button,
                pressed,
                point: Point { x: 0, y: 0 },
            });
            continue;
        }
        let key = evdev_key_name(code);
        modifiers.apply(&key, pressed);
        let text = if pressed {
            evdev_text(code, modifiers.shift)
        } else {
            None
        };
        let _ = tx.send(InputEvent::Key {
            key,
            text,
            pressed,
            ctrl: modifiers.ctrl,
            shift: modifiers.shift,
            alt: modifiers.alt,
            meta: modifiers.meta,
        });
    }
}

fn evdev_button(code: u16) -> Option<MouseButton> {
    Some(match code {
        0x110 => MouseButton::Left,
        0x111 => MouseButton::Right,
        0x112 => MouseButton::Middle,
        _ => return None,
    })
}

fn evdev_key_name(code: u16) -> String {
    if let Some((plain, _)) = evdev_ansi(code) {
        return plain.to_string();
    }
    match code {
        1 => "Escape".into(),
        14 => "BackSpace".into(),
        15 => "Tab".into(),
        28 => "Return".into(),
        29 => "Control_L".into(),
        42 => "Shift_L".into(),
        54 => "Shift_R".into(),
        56 => "Alt_L".into(),
        57 => "space".into(),
        97 => "Control_R".into(),
        100 => "Alt_R".into(),
        125 => "Super_L".into(),
        59 => "F1".into(),
        60 => "F2".into(),
        61 => "F3".into(),
        62 => "F4".into(),
        63 => "F5".into(),
        64 => "F6".into(),
        65 => "F7".into(),
        66 => "F8".into(),
        67 => "F9".into(),
        68 => "F10".into(),
        87 => "F11".into(),
        88 => "F12".into(),
        other => format!("code_{other}"),
    }
}

fn evdev_text(code: u16, shift: bool) -> Option<String> {
    let (plain, shifted) = evdev_ansi(code)?;
    let ch = if shift { shifted } else { plain };
    Some(ch.to_string())
}

/// US layout fallback used only when Wayland has no X11 display and evdev is readable.
fn evdev_ansi(code: u16) -> Option<(char, char)> {
    Some(match code {
        2 => ('1', '!'),
        3 => ('2', '@'),
        4 => ('3', '#'),
        5 => ('4', '$'),
        6 => ('5', '%'),
        7 => ('6', '^'),
        8 => ('7', '&'),
        9 => ('8', '*'),
        10 => ('9', '('),
        11 => ('0', ')'),
        12 => ('-', '_'),
        13 => ('=', '+'),
        16 => ('q', 'Q'),
        17 => ('w', 'W'),
        18 => ('e', 'E'),
        19 => ('r', 'R'),
        20 => ('t', 'T'),
        21 => ('y', 'Y'),
        22 => ('u', 'U'),
        23 => ('i', 'I'),
        24 => ('o', 'O'),
        25 => ('p', 'P'),
        26 => ('[', '{'),
        27 => (']', '}'),
        30 => ('a', 'A'),
        31 => ('s', 'S'),
        32 => ('d', 'D'),
        33 => ('f', 'F'),
        34 => ('g', 'G'),
        35 => ('h', 'H'),
        36 => ('j', 'J'),
        37 => ('k', 'K'),
        38 => ('l', 'L'),
        39 => (';', ':'),
        40 => ('\'', '"'),
        41 => ('`', '~'),
        43 => ('\\', '|'),
        44 => ('z', 'Z'),
        45 => ('x', 'X'),
        46 => ('c', 'C'),
        47 => ('v', 'V'),
        48 => ('b', 'B'),
        49 => ('n', 'N'),
        50 => ('m', 'M'),
        51 => (',', '<'),
        52 => ('.', '>'),
        53 => ('/', '?'),
        57 => (' ', ' '),
        _ => return None,
    })
}
