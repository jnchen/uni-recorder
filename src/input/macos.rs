//! Global keyboard and mouse capture with a CGEvent tap.
//! Requires Accessibility / Input Monitoring permission.

use super::{InputEvent, InputHandle};
use crate::config::Shortcut;
use crate::model::{MouseButton, Point};
use core_graphics::event::{
    CGEvent, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
    EventField,
};
use crossbeam_channel::unbounded;
use std::thread;

pub fn start(_record: Shortcut, _annotate: Shortcut) -> anyhow::Result<InputHandle> {
    let (tx, rx) = unbounded();
    thread::Builder::new()
        .name("uni-recorder-mac-input".into())
        .spawn(move || {
            let tap = CGEventTap::new(
                CGEventTapLocation::HID,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                vec![
                    CGEventType::LeftMouseDown,
                    CGEventType::LeftMouseUp,
                    CGEventType::RightMouseDown,
                    CGEventType::RightMouseUp,
                    CGEventType::OtherMouseDown,
                    CGEventType::OtherMouseUp,
                    CGEventType::ScrollWheel,
                    CGEventType::KeyDown,
                    CGEventType::KeyUp,
                    CGEventType::MouseMoved,
                ],
                {
                    let tx = tx.clone();
                    move |_proxy, etype, event: &CGEvent| {
                        let loc = event.location();
                        let point = Point {
                            x: loc.x as i32,
                            y: loc.y as i32,
                        };
                        match etype {
                            CGEventType::MouseMoved => {
                                let _ = tx.send(InputEvent::PointerMoved { point });
                            }
                            CGEventType::LeftMouseDown => {
                                let _ = tx.send(InputEvent::Button {
                                    button: MouseButton::Left,
                                    pressed: true,
                                    point,
                                });
                            }
                            CGEventType::LeftMouseUp => {
                                let _ = tx.send(InputEvent::Button {
                                    button: MouseButton::Left,
                                    pressed: false,
                                    point,
                                });
                            }
                            CGEventType::RightMouseDown => {
                                let _ = tx.send(InputEvent::Button {
                                    button: MouseButton::Right,
                                    pressed: true,
                                    point,
                                });
                            }
                            CGEventType::RightMouseUp => {
                                let _ = tx.send(InputEvent::Button {
                                    button: MouseButton::Right,
                                    pressed: false,
                                    point,
                                });
                            }
                            CGEventType::OtherMouseDown | CGEventType::OtherMouseUp => {
                                let _ = tx.send(InputEvent::Button {
                                    button: MouseButton::Middle,
                                    pressed: matches!(etype, CGEventType::OtherMouseDown),
                                    point,
                                });
                            }
                            CGEventType::ScrollWheel => {
                                let dy = event
                                    .get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1)
                                    as i32;
                                let dx = event
                                    .get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2)
                                    as i32;
                                let _ = tx.send(InputEvent::Scroll {
                                    delta_x: dx,
                                    delta_y: dy,
                                    point,
                                });
                            }
                            CGEventType::KeyDown | CGEventType::KeyUp => {
                                let keycode = event
                                    .get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE)
                                    as u16;
                                let flags = event.get_flags();
                                let ctrl = flags.contains(core_graphics::event::CGEventFlags::CGEventFlagControl);
                                let shift = flags.contains(core_graphics::event::CGEventFlags::CGEventFlagShift);
                                let alt = flags.contains(core_graphics::event::CGEventFlags::CGEventFlagAlternate);
                                let meta = flags.contains(core_graphics::event::CGEventFlags::CGEventFlagCommand);
                                let key = mac_key_name(keycode);
                                let text = if matches!(etype, CGEventType::KeyDown) && !ctrl && !alt && !meta
                                {
                                    mac_text(keycode, shift)
                                } else {
                                    None
                                };
                                let _ = tx.send(InputEvent::Key {
                                    key,
                                    text,
                                    pressed: matches!(etype, CGEventType::KeyDown),
                                    ctrl,
                                    shift,
                                    alt,
                                    meta,
                                });
                            }
                            _ => {}
                        }
                        let key_event = matches!(etype, CGEventType::KeyDown | CGEventType::KeyUp);
                        if key_event && crate::input::annotation_capture() {
                            None
                        } else {
                            Some(event.clone())
                        }
                    }
                },
            );
            match tap {
                Ok(tap) => {
                    tap.enable();
                    core_foundation::runloop::CFRunLoop::run_current();
                }
                Err(_) => {
                    log::error!(
                        "CGEventTap failed. Grant Accessibility and Input Monitoring permission."
                    );
                }
            }
        })?;
    Ok(InputHandle { events: rx })
}

fn mac_key_name(code: u16) -> String {
    if let Some((plain, _)) = mac_ansi(code) {
        return plain.to_string();
    }
    match code {
        0x24 => "Return",
        0x30 => "Tab",
        0x31 => "space",
        0x33 => "BackSpace",
        0x35 => "Escape",
        0x38 => "Shift",
        0x3B => "Control",
        0x3A => "Alt",
        0x37 => "Meta",
        0x7A => "F1",
        0x78 => "F2",
        0x63 => "F3",
        0x76 => "F4",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x64 => "F8",
        0x65 => "F9",
        0x6D => "F10",
        0x67 => "F11",
        0x6F => "F12",
        other => return format!("mac_{other:02X}"),
    }
    .into()
}

fn mac_text(code: u16, shift: bool) -> Option<String> {
    let (plain, shifted) = mac_ansi(code)?;
    let ch = if shift { shifted } else { plain };
    Some(ch.to_string())
}

/// US ANSI virtual key codes. Other layouts still record the key name; the
/// committed character follows this table when the event tap does not supply one.
fn mac_ansi(code: u16) -> Option<(char, char)> {
    Some(match code {
        0x00 => ('a', 'A'),
        0x01 => ('s', 'S'),
        0x02 => ('d', 'D'),
        0x03 => ('f', 'F'),
        0x04 => ('h', 'H'),
        0x05 => ('g', 'G'),
        0x06 => ('z', 'Z'),
        0x07 => ('x', 'X'),
        0x08 => ('c', 'C'),
        0x09 => ('v', 'V'),
        0x0B => ('b', 'B'),
        0x0C => ('q', 'Q'),
        0x0D => ('w', 'W'),
        0x0E => ('e', 'E'),
        0x0F => ('r', 'R'),
        0x10 => ('y', 'Y'),
        0x11 => ('t', 'T'),
        0x12 => ('1', '!'),
        0x13 => ('2', '@'),
        0x14 => ('3', '#'),
        0x15 => ('4', '$'),
        0x16 => ('6', '^'),
        0x17 => ('5', '%'),
        0x18 => ('=', '+'),
        0x19 => ('9', '('),
        0x1A => ('7', '&'),
        0x1B => ('-', '_'),
        0x1C => ('8', '*'),
        0x1D => ('0', ')'),
        0x1E => (']', '}'),
        0x1F => ('o', 'O'),
        0x20 => ('u', 'U'),
        0x21 => ('[', '{'),
        0x22 => ('i', 'I'),
        0x23 => ('p', 'P'),
        0x25 => ('l', 'L'),
        0x26 => ('j', 'J'),
        0x27 => ('\'', '"'),
        0x28 => ('k', 'K'),
        0x29 => (';', ':'),
        0x2A => ('\\', '|'),
        0x2B => (',', '<'),
        0x2C => ('/', '?'),
        0x2D => ('n', 'N'),
        0x2E => ('m', 'M'),
        0x2F => ('.', '>'),
        0x31 => (' ', ' '),
        0x32 => ('`', '~'),
        _ => return None,
    })
}
