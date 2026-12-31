//! Linux accessibility via AT-SPI over D-Bus.
//!
//! Hit-testing uses `org.a11y.atspi.Component.GetAccessibleAtPoint`. When a
//! toolkit does not implement that method (common with older GTK/ATK bridges),
//! the backend walks the same AT-SPI tree and picks the deepest Component whose
//! extents contain the point. That walk is still element identity, not a
//! screenshot or coordinate-only guess.

use super::AccessibilityBackend;
use crate::model::{Bounds, HitTestMethod, Point, Reliability, Target};
use crate::redact::redact_value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use x11rb::connection::Connection as XConnection;
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const REGISTRY_BUS: &str = "org.a11y.atspi.Registry";
const REGISTRY_PATH: &str = "/org/a11y/atspi/accessible/root";
const NULL_PATH: &str = "/org/a11y/atspi/null";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const TEXT: &str = "org.a11y.atspi.Text";
const VALUE: &str = "org.a11y.atspi.Value";
const HYPERLINK: &str = "org.a11y.atspi.Hyperlink";
const DOCUMENT: &str = "org.a11y.atspi.Document";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const COORD_SCREEN: u32 = 0;
const COORD_WINDOW: u32 = 1;
const MAX_DEPTH: usize = 40;

#[derive(Clone, Debug)]
struct ObjRef {
    bus: String,
    path: String,
}

pub struct LinuxAccessibility {
    session: Option<Connection>,
    a11y: Option<Connection>,
    status: String,
    display: Option<x11rb::rust_connection::RustConnection>,
    screen_num: usize,
}

impl LinuxAccessibility {
    pub fn new() -> Self {
        let mut backend = Self {
            session: None,
            a11y: None,
            status: String::new(),
            display: None,
            screen_num: 0,
        };
        backend.reconnect();
        backend.connect_x11();
        backend
    }

    fn reconnect(&mut self) {
        match connect_atspi() {
            Ok((session, a11y)) => {
                self.session = Some(session);
                self.a11y = Some(a11y);
                self.status = "AT-SPI connected".into();
            }
            Err(err) => {
                self.session = None;
                self.a11y = None;
                self.status = format!("AT-SPI unavailable: {err}");
                log::warn!("{}", self.status);
            }
        }
    }

    fn connect_x11(&mut self) {
        if std::env::var_os("DISPLAY").is_none() {
            return;
        }
        match x11rb::connect(None) {
            Ok((conn, screen)) => {
                self.display = Some(conn);
                self.screen_num = screen;
            }
            Err(err) => log::warn!("X11 connection for window lookup failed: {err}"),
        }
    }

    fn ensure(&mut self) -> Option<&Connection> {
        if self.a11y.is_none() {
            self.reconnect();
        }
        self.a11y.as_ref()
    }

    fn element_at_inner(&mut self, point: Point) -> Target {
        let window = self.window_at(point);
        let mut target = self.element_at_window(point, window.as_ref());
        target.window_bounds = window.and_then(|w| w.bounds);
        target
    }

    fn element_at_window(&mut self, point: Point, window: Option<&WindowInfo>) -> Target {
        let Some(conn) = self.ensure().cloned() else {
            return fallback_from_window(window.cloned(), point, self.status.clone());
        };
        match hit_test(&conn, point, window) {
            Ok(target) => target,
            Err(err) => {
                log::debug!("AT-SPI hit test failed: {err}");
                fallback_from_window(
                    window.cloned(),
                    point,
                    format!("AT-SPI hit test failed: {err}"),
                )
            }
        }
    }

}

impl AccessibilityBackend for LinuxAccessibility {
    fn element_at(&mut self, point: Point) -> Target {
        let started = std::time::Instant::now();
        let target = self.element_at_inner(point);
        crate::debuglog::write(format!(
            "linux hit ({},{}) {}ms process={:?} role={:?} name={:?} window={:?} bounds={:?} chromium={}",
            point.x,
            point.y,
            started.elapsed().as_millis(),
            target.process_name,
            target.role,
            target.name,
            target.window_title,
            target.bounds,
            crate::browser::is_chromium_browser(&target),
        ));
        target
    }

    fn focused_element(&mut self) -> Option<Target> {
        let pointer = self.pointer_position();
        let window = pointer.and_then(|point| self.window_at(point));
        let conn = self.ensure()?.clone();
        focused_target(&conn, window.as_ref()).ok().flatten()
    }

    fn pointer_position(&mut self) -> Option<Point> {
        let conn = self.display.as_ref()?;
        let root = conn.setup().roots.get(self.screen_num)?.root;
        let reply = x11rb::protocol::xproto::ConnectionExt::query_pointer(conn, root)
            .ok()?
            .reply()
            .ok()?;
        Some(Point {
            x: i32::from(reply.root_x),
            y: i32::from(reply.root_y),
        })
    }

    fn status(&self) -> String {
        let session = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            "Wayland"
        } else if std::env::var_os("DISPLAY").is_some() {
            "X11"
        } else {
            "no display"
        };
        format!("{} ({session})", self.status)
    }
}

fn connect_atspi() -> anyhow::Result<(Connection, Connection)> {
    let session = connect_session_bus()?;
    let reply = session.call_method(
        Some("org.a11y.Bus"),
        "/org/a11y/bus",
        Some("org.a11y.Bus"),
        "GetAddress",
        &(),
    )?;
    let address: String = reply.body().deserialize()?;
    let a11y = zbus::blocking::connection::Builder::address(address.as_str())?.build()?;
    // Chromium publishes an AT-SPI tree only after org.a11y.Status.IsEnabled is true.
    enable_accessibility_status(&session);
    // Touch the registry so a missing registryd fails here.
    let _ = list_apps(&a11y)?;
    Ok((session, a11y))
}

fn enable_accessibility_status(session: &Connection) {
    let _ = session.call_method(
        Some("org.a11y.Bus"),
        "/org/a11y/bus",
        Some(PROPS),
        "Set",
        &(
            "org.a11y.Status",
            "IsEnabled",
            zbus::zvariant::Value::from(true),
        ),
    );
}

/// zbus does not implement the legacy `autolaunch:` transport. Resolve a real
/// unix socket from the environment, dbus-launch's machine file, or the
/// well-known user bus path.
fn connect_session_bus() -> anyhow::Result<Connection> {
    let address = resolve_session_bus_address()?;
    Ok(zbus::blocking::connection::Builder::address(address.as_str())?.build()?)
}

fn resolve_session_bus_address() -> anyhow::Result<String> {
    if let Ok(address) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        if address.starts_with("unix:") || address.starts_with("tcp:") {
            return Ok(address);
        }
    }
    if let Some(address) = read_dbus_launch_address() {
        return Ok(address);
    }
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        let path = PathBuf::from(runtime).join("bus");
        if path.exists() {
            return Ok(format!("unix:path={}", path.display()));
        }
    }
    let uid_bus = PathBuf::from(format!("/run/user/{}/bus", libc_uid()));
    if uid_bus.exists() {
        return Ok(format!("unix:path={}", uid_bus.display()));
    }
    anyhow::bail!(
        "no session D-Bus address found. Start a desktop session or set DBUS_SESSION_BUS_ADDRESS to a unix: socket"
    )
}

fn read_dbus_launch_address() -> Option<String> {
    let dir = dirs::home_dir()?.join(".dbus").join("session-bus");
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let text = fs::read_to_string(entry.path()).ok()?;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("DBUS_SESSION_BUS_ADDRESS=") {
                let address = rest.trim().trim_matches('\'').trim_matches('"');
                if address.starts_with("unix:") {
                    return Some(address.to_string());
                }
            }
        }
    }
    None
}

fn libc_uid() -> u32 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(1000)
}

fn list_apps(conn: &Connection) -> anyhow::Result<Vec<ObjRef>> {
    children(conn, REGISTRY_BUS, REGISTRY_PATH)
}

fn children(conn: &Connection, bus: &str, path: &str) -> anyhow::Result<Vec<ObjRef>> {
    let reply = conn.call_method(Some(bus), path, Some(ACCESSIBLE), "GetChildren", &())?;
    let items: Vec<(String, OwnedObjectPath)> = reply.body().deserialize()?;
    Ok(items
        .into_iter()
        .filter(|(_, p)| p.as_str() != NULL_PATH)
        .map(|(child_bus, child_path)| ObjRef {
            bus: if child_bus.is_empty() {
                bus.to_string()
            } else {
                child_bus
            },
            path: child_path.as_str().to_string(),
        })
        .collect())
}

fn parent(conn: &Connection, obj: &ObjRef) -> Option<ObjRef> {
    let value = property(conn, obj, ACCESSIBLE, "Parent").ok()?;
    let (bus, path) = ref_from_value(&value)?;
    // Application roots use the same object path as the registry root, but a
    // different bus name. Only the registry itself ends the walk.
    if path == NULL_PATH || (path == REGISTRY_PATH && (bus.is_empty() || bus == REGISTRY_BUS || bus.starts_with("org.a11y"))) {
        return None;
    }
    if path == REGISTRY_PATH && bus == obj.bus {
        // Parent of an application root is the registry.
        return None;
    }
    Some(ObjRef {
        bus: if bus.is_empty() { obj.bus.clone() } else { bus },
        path,
    })
}

fn property(
    conn: &Connection,
    obj: &ObjRef,
    iface: &str,
    name: &str,
) -> anyhow::Result<OwnedValue> {
    let reply = conn.call_method(
        Some(obj.bus.as_str()),
        obj.path.as_str(),
        Some(PROPS),
        "Get",
        &(iface, name),
    )?;
    Ok(reply.body().deserialize()?)
}

fn property_string(conn: &Connection, obj: &ObjRef, iface: &str, name: &str) -> Option<String> {
    let value = property(conn, obj, iface, name).ok()?;
    string_from_value(&value)
}

fn string_from_value(value: &Value<'_>) -> Option<String> {
    match value {
        Value::Str(s) => Some(s.to_string()),
        Value::Value(inner) => string_from_value(inner),
        _ => None,
    }
}

fn ref_from_value(value: &Value<'_>) -> Option<(String, String)> {
    match value {
        Value::Structure(fields) => {
            let items = fields.fields();
            if items.len() >= 2 {
                let bus = string_from_value(&items[0]).or_else(|| match &items[0] {
                    Value::Value(inner) => string_from_value(inner),
                    _ => None,
                })?;
                let path = object_path_from_value(&items[1])?;
                return Some((bus, path));
            }
            None
        }
        Value::Value(inner) => ref_from_value(inner),
        _ => None,
    }
}

fn object_path_from_value(value: &Value<'_>) -> Option<String> {
    match value {
        Value::ObjectPath(p) => Some(p.as_str().to_string()),
        Value::Str(s) => Some(s.to_string()),
        Value::Value(inner) => object_path_from_value(inner),
        _ => None,
    }
}

fn role_name(conn: &Connection, obj: &ObjRef) -> Option<String> {
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(ACCESSIBLE),
            "GetRoleName",
            &(),
        )
        .ok()?;
    reply.body().deserialize().ok()
}

fn role_id(conn: &Connection, obj: &ObjRef) -> Option<u32> {
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(ACCESSIBLE),
            "GetRole",
            &(),
        )
        .ok()?;
    reply.body().deserialize().ok()
}

fn state_bits(conn: &Connection, obj: &ObjRef) -> Vec<u32> {
    let Ok(reply) = conn.call_method(
        Some(obj.bus.as_str()),
        obj.path.as_str(),
        Some(ACCESSIBLE),
        "GetState",
        &(),
    ) else {
        return Vec::new();
    };
    let words: Vec<u32> = reply.body().deserialize().unwrap_or_default();
    let mut states = Vec::new();
    for (word_index, word) in words.iter().enumerate() {
        for bit in 0..32 {
            if word & (1 << bit) != 0 {
                states.push((word_index as u32) * 32 + bit);
            }
        }
    }
    states
}

fn extents(conn: &Connection, obj: &ObjRef) -> Option<Bounds> {
    extents_in(conn, obj, COORD_SCREEN).or_else(|| extents_in(conn, obj, COORD_WINDOW))
}

fn extents_in(conn: &Connection, obj: &ObjRef, coord: u32) -> Option<Bounds> {
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(COMPONENT),
            "GetExtents",
            &(coord,),
        )
        .ok()?;
    let (x, y, w, h): (i32, i32, i32, i32) = reply.body().deserialize().ok()?;
    // GTK uses i32::MIN and negative sizes for unrealized widgets.
    if w <= 0 || h <= 0 || x < -10_000 || y < -10_000 {
        return None;
    }
    Some(Bounds {
        x,
        y,
        width: w,
        height: h,
    })
}

fn accessible_at_point(conn: &Connection, obj: &ObjRef, point: Point) -> Option<ObjRef> {
    // Ask with window coordinates, using a point relative to the
    // window origin. Screen coordinates stay as the second try because some
    // toolkits only implement one of the two.
    if let Some(local) = window_point(conn, obj, point) {
        if let Some(hit) = accessible_at_point_in(conn, obj, local, COORD_WINDOW) {
            return Some(hit);
        }
    }
    accessible_at_point_in(conn, obj, point, COORD_SCREEN)
}

fn window_point(conn: &Connection, obj: &ObjRef, point: Point) -> Option<Point> {
    let screen = extents_in(conn, obj, COORD_SCREEN)?;
    let window = extents_in(conn, obj, COORD_WINDOW)?;
    Some(Point {
        x: point.x - (screen.x - window.x),
        y: point.y - (screen.y - window.y),
    })
}

fn accessible_at_point_in(
    conn: &Connection,
    obj: &ObjRef,
    point: Point,
    coord: u32,
) -> Option<ObjRef> {
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(COMPONENT),
            "GetAccessibleAtPoint",
            &(point.x, point.y, coord),
        )
        .ok()?;
    let body = reply.body();
    let (bus, path): (String, ObjectPath<'_>) = body.deserialize().ok()?;
    if path.as_str() == NULL_PATH || path.as_str() == "/" {
        return None;
    }
    Some(ObjRef {
        bus: if bus.is_empty() {
            obj.bus.clone()
        } else {
            bus
        },
        path: path.as_str().to_string(),
    })
}

fn wake(conn: &Connection, obj: &ObjRef) {
    let _ = conn.call_method(
        Some(obj.bus.as_str()),
        obj.path.as_str(),
        Some(ACCESSIBLE),
        "GetAttributes",
        &(),
    );
}

fn deepest_via_get_accessible_at_point(
    conn: &Connection,
    start: &ObjRef,
    point: Point,
) -> Option<ObjRef> {
    let mut current = accessible_at_point(conn, start, point)?;
    for _ in 0..MAX_DEPTH {
        match accessible_at_point(conn, &current, point) {
            Some(next) if next.path != current.path || next.bus != current.bus => current = next,
            _ => break,
        }
    }
    Some(current)
}

fn hit_contains_point(conn: &Connection, obj: &ObjRef, point: Point) -> bool {
    match extents(conn, obj) {
        Some(bounds) if bounds.width > 0 && bounds.height > 0 => bounds.contains(point),
        _ => true,
    }
}

/// If GetAccessibleAtPoint stops on a container, keep walking children whose
/// extents contain the point so the recorded target is the control, not the frame.
fn deepen_hit(conn: &Connection, hit: ObjRef, point: Point) -> ObjRef {
    deepen_recursive(conn, hit, point, 0)
}

fn deepen_recursive(conn: &Connection, current: ObjRef, point: Point, depth: usize) -> ObjRef {
    if depth > MAX_DEPTH {
        return current;
    }
    if let Some(next) = accessible_at_point(conn, &current, point) {
        if (next.path != current.path || next.bus != current.bus)
            && hit_contains_point(conn, &next, point)
        {
            return deepen_recursive(conn, next, point, depth + 1);
        }
    }
    let mut best = current.clone();
    let mut best_area = extents(conn, &current).map(|b| b.area()).unwrap_or(i64::MAX);
    for kid in children(conn, &current.bus, &current.path).unwrap_or_default() {
        let kid_bounds = extents(conn, &kid);
        let descend = match kid_bounds {
            Some(bounds) => bounds.contains(point),
            None => true, // unrealized container; children may still be on screen
        };
        if !descend {
            continue;
        }
        let candidate = deepen_recursive(conn, kid, point, depth + 1);
        if !hit_contains_point(conn, &candidate, point) {
            continue;
        }
        let area = extents(conn, &candidate).map(|b| b.area()).unwrap_or(i64::MAX);
        if area > 0 && area <= best_area {
            best = candidate;
            best_area = area;
        }
    }
    best
}

fn deepest_via_extents(conn: &Connection, start: &ObjRef, point: Point) -> Option<ObjRef> {
    let mut best = start.clone();
    let mut best_area = extents(conn, start).map(|b| b.area()).unwrap_or(i64::MAX);
    let mut stack = vec![(start.clone(), 0usize)];
    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            continue;
        }
        let kids = children(conn, &node.bus, &node.path).unwrap_or_default();
        for kid in kids {
            let Some(bounds) = extents(conn, &kid) else {
                stack.push((kid, depth + 1));
                continue;
            };
            if bounds.contains(point) {
                let area = bounds.area();
                if area <= best_area {
                    best = kid.clone();
                    best_area = area;
                }
                stack.push((kid, depth + 1));
            }
        }
    }
    Some(best)
}

fn near_fullscreen_bounds(bounds: Bounds) -> bool {
    // Used to discard hosted fullscreen shells (e.g. "External browser") when a
    // real desktop control also claims the point.
    bounds.width >= 16
        && bounds.height >= 16
        && bounds.area() >= 1920 * 1080 * 8 / 10
}

fn hit_test(conn: &Connection, point: Point, window: Option<&WindowInfo>) -> anyhow::Result<Target> {
    let apps = list_apps(conn)?;
    if apps.is_empty() {
        anyhow::bail!("AT-SPI registry has no applications");
    }

    let pid_by_bus = app_pids(conn, &apps);
    let self_pid = std::process::id();
    let mut ordered: Vec<ObjRef> = apps
        .into_iter()
        .filter(|app| {
            let Some(&pid) = pid_by_bus.get(&app.bus) else {
                return true;
            };
            if pid == self_pid {
                return false;
            }
            // Another recorder process (GUI vs hit-test CLI) must not steal hits
            // with its overlay chip.
            !process_name(pid)
                .map(|name| name.eq_ignore_ascii_case("uni-recorder"))
                .unwrap_or(false)
        })
        .collect();
    if ordered.is_empty() {
        anyhow::bail!("AT-SPI registry has no applications besides the recorder");
    }
    if let Some(window) = window {
        ordered.sort_by_key(|app| {
            if pid_by_bus.get(&app.bus) == Some(&window.pid) {
                0
            } else {
                1
            }
        });
    }

    let mut used_extents_walk = false;
    let mut found: Option<ObjRef> = None;

    for app in &ordered {
        wake(conn, app);
        let frames = children(conn, &app.bus, &app.path).unwrap_or_default();
        let mut roots = frames;
        roots.insert(0, app.clone());
        for root in roots {
            wake(conn, &root);
            if let Some(bounds) = extents(conn, &root) {
                if bounds.width > 0 && bounds.height > 0 && !bounds.contains(point) {
                    continue;
                }
            }
            if let Some(hit) = deepest_via_get_accessible_at_point(conn, &root, point) {
                if hit_contains_point(conn, &hit, point) {
                    found = Some(deepen_hit(conn, hit, point));
                    break;
                }
            }
        }
        if found.is_some() {
            break;
        }
    }

    if found.is_none() {
        used_extents_walk = true;
        for app in &ordered {
            if let Some(window) = window {
                if pid_by_bus.get(&app.bus).copied().unwrap_or(0) != window.pid
                    && window.pid != 0
                    && pid_by_bus.contains_key(&app.bus)
                {
                    continue;
                }
            }
            if let Some(hit) = deepest_via_extents(conn, app, point) {
                if hit_contains_point(conn, &hit, point) {
                    found = Some(hit);
                    break;
                }
            }
        }
    }

    if let Some(ref obj) = found.clone() {
        if extents(conn, obj).is_some_and(near_fullscreen_bounds) {
            let mut replacement: Option<ObjRef> = None;
            for app in &ordered {
                wake(conn, app);
                let frames = children(conn, &app.bus, &app.path).unwrap_or_default();
                let mut roots = frames;
                roots.insert(0, app.clone());
                for root in roots {
                    wake(conn, &root);
                    if let Some(bounds) = extents(conn, &root) {
                        if bounds.width > 0
                            && bounds.height > 0
                            && !bounds.contains(point)
                        {
                            continue;
                        }
                        if near_fullscreen_bounds(bounds) {
                            continue;
                        }
                    }
                    if let Some(hit) = deepest_via_get_accessible_at_point(conn, &root, point) {
                        if hit_contains_point(conn, &hit, point) {
                            let deepened = deepen_hit(conn, hit, point);
                            if hit_contains_point(conn, &deepened, point)
                                && extents(conn, &deepened)
                                    .is_some_and(|b| !near_fullscreen_bounds(b))
                            {
                                replacement = Some(deepened);
                                break;
                            }
                        }
                    }
                }
                if replacement.is_some() {
                    break;
                }
            }
            if let Some(hit) = replacement {
                found = Some(hit);
            }
        }
    }

    let Some(obj) = found else {
        anyhow::bail!("no AT-SPI element at {},{}", point.x, point.y);
    };

    Ok(snapshot(
        conn,
        &obj,
        window,
        if used_extents_walk {
            HitTestMethod::AtspiExtentsWalk
        } else {
            HitTestMethod::AtspiGetAccessibleAtPoint
        },
        if used_extents_walk {
            Reliability::Medium
        } else {
            Reliability::High
        },
        if used_extents_walk {
            Some(
                "Toolkit did not implement GetAccessibleAtPoint; element chosen by AT-SPI extents"
                    .into(),
            )
        } else {
            None
        },
    ))
}

fn snapshot(
    conn: &Connection,
    obj: &ObjRef,
    window: Option<&WindowInfo>,
    hit_test: HitTestMethod,
    reliability: Reliability,
    limitation: Option<String>,
) -> Target {
    let name = property_string(conn, obj, ACCESSIBLE, "Name")
        .filter(|s| !s.is_empty())
        .or_else(|| {
            property_string(conn, obj, ACCESSIBLE, "Description").filter(|s| !s.is_empty())
        });
    let description = property_string(conn, obj, ACCESSIBLE, "Description").filter(|s| !s.is_empty());
    let automation_id = property_string(conn, obj, ACCESSIBLE, "AccessibleId")
        .filter(|s| !s.is_empty())
        .or_else(|| attribute(conn, obj, "id"));
    let role = role_name(conn, obj);
    let role_num = role_id(conn, obj);
    let bounds = extents(conn, obj);
    let states_raw = state_bits(conn, obj);
    let states = states_raw
        .iter()
        .filter_map(|s| atspi_state_name(*s).map(str::to_string))
        .collect::<Vec<_>>();
    let secure = role_num == Some(40)
        || role
            .as_deref()
            .map(|r| r.eq_ignore_ascii_case("password text"))
            .unwrap_or(false);
    let value = if secure {
        None
    } else {
        text_value(conn, obj).or_else(|| numeric_value(conn, obj))
    };
    let selected_text = if secure {
        None
    } else {
        selected_text(conn, obj)
    };
    let url = link_uri(conn, obj);
    let (page_title, page_url) = document_info(conn, obj);
    let (tree_path, window_title, application, process_id) = ancestry(conn, obj, window);
    let process_name = process_id.and_then(process_name);
    // X11 stacking can name a buried Chromium window while AT-SPI hit a desktop
    // app on top. Never let that mismatched window pid mark the target as a
    // browser (which would run the extension hit-test against the wrong page).
    let window_pid = window.map(|w| w.pid).filter(|p| *p != 0);
    let window_process_matches = match (process_id, window_pid) {
        (Some(a11y_pid), Some(x11_pid)) => a11y_pid == x11_pid,
        // No a11y pid: only trust the X11 window when we also lack an a11y
        // application name, or that name agrees with the window process.
        (None, Some(_)) => {
            let app = application.as_deref().unwrap_or("").to_ascii_lowercase();
            let win = window
                .and_then(|w| w.process_name.as_deref())
                .unwrap_or("")
                .to_ascii_lowercase();
            app.is_empty()
                || win.is_empty()
                || app.contains(&win)
                || win.contains(&app)
        }
        _ => false,
    };
    let mut target = Target {
        application: application
            .or_else(|| process_name.clone())
            .or_else(|| {
                if window_process_matches {
                    window.and_then(|w| w.process_name.clone())
                } else {
                    None
                }
            }),
        process_id: process_id.or_else(|| {
            if window_process_matches {
                window_pid
            } else {
                None
            }
        }),
        process_name: process_name.or_else(|| {
            if window_process_matches {
                window.and_then(|w| w.process_name.clone())
            } else {
                None
            }
        }),
        window_title: window_title.or_else(|| window.and_then(|w| w.title.clone())),
        role,
        name,
        description,
        role_description: None,
        automation_id,
        tree_path,
        bounds,
        value: None,
        selected_text,
        url,
        page_title,
        page_url,
        states,
        hit_test,
        reliability,
        limitation,
        secure,
        html_id: attribute(conn, obj, "id"),
        html_tag: attribute(conn, obj, "tag"),
        html_class: attribute(conn, obj, "class"),
        dom: None,
        window_bounds: None,
    };
    target.value = redact_value(&target, value);
    target
}

fn ancestry(
    conn: &Connection,
    obj: &ObjRef,
    window: Option<&WindowInfo>,
) -> (Vec<String>, Option<String>, Option<String>, Option<u32>) {
    let mut path = Vec::new();
    let mut window_title = None;
    let mut application = None;
    // Process identity must come from the accessible application that owns the
    // hit element. The hit object's bus name is that application — use it even
    // when the parent walk never surfaces role=application (some toolkits omit
    // it). Seeding from the X11 window is wrong when stacking picks a maximized
    // Chromium window under/over another app.
    let mut process_id = pid_for_bus(conn, &obj.bus);
    let mut current = Some(obj.clone());
    let mut guard = 0;
    while let Some(node) = current {
        guard += 1;
        if guard > MAX_DEPTH {
            break;
        }
        let role = role_name(conn, &node).unwrap_or_else(|| "unknown".into());
        let name = property_string(conn, &node, ACCESSIBLE, "Name").unwrap_or_default();
        if (role == "frame" || role == "window" || role == "dialog" || role == "file chooser")
            && window_title.is_none()
            && !name.is_empty()
        {
            window_title = Some(name.clone());
        }
        if role == "application" {
            if !name.is_empty() {
                application = Some(name.clone());
            }
            if process_id.is_none() {
                process_id = pid_for_bus(conn, &node.bus);
            }
        }
        if name.is_empty() {
            path.push(role);
        } else {
            path.push(format!("{role}:{name}"));
        }
        current = parent(conn, &node);
        if let Some(ref p) = current {
            if p.path == REGISTRY_PATH {
                break;
            }
        }
    }
    path.reverse();
    if window_title.is_none() {
        window_title = window.and_then(|w| w.title.clone());
    }
    (path, window_title, application, process_id)
}

fn attribute(conn: &Connection, obj: &ObjRef, key: &str) -> Option<String> {
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(ACCESSIBLE),
            "GetAttributes",
            &(),
        )
        .ok()?;
    let attrs: HashMap<String, String> = reply.body().deserialize().ok()?;
    attrs.get(key).cloned().filter(|s| !s.is_empty())
}

fn text_value(conn: &Connection, obj: &ObjRef) -> Option<String> {
    let count_reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(TEXT),
            "GetCharacterCount",
            &(),
        )
        .ok();
    let count: i32 = if let Some(reply) = count_reply {
        reply.body().deserialize().unwrap_or(0)
    } else {
        property(conn, obj, TEXT, "CharacterCount")
            .ok()
            .and_then(|v| match &*v {
                Value::I32(n) => Some(*n),
                Value::U32(n) => Some(*n as i32),
                _ => None,
            })
            .unwrap_or(0)
    };
    if count <= 0 {
        return None;
    }
    let end = count.min(500);
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(TEXT),
            "GetText",
            &(0i32, end),
        )
        .ok()?;
    let text: String = reply.body().deserialize().ok()?;
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn selected_text(conn: &Connection, obj: &ObjRef) -> Option<String> {
    let count_reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(TEXT),
            "GetNSelections",
            &(),
        )
        .ok()?;
    let count: i32 = count_reply.body().deserialize().ok()?;
    if count < 1 {
        return None;
    }
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(TEXT),
            "GetSelection",
            &(0i32,),
        )
        .ok()?;
    let (start, end): (i32, i32) = reply.body().deserialize().ok()?;
    if end <= start {
        return None;
    }
    let text_reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(TEXT),
            "GetText",
            &(start, end.min(start + 500)),
        )
        .ok()?;
    let text: String = text_reply.body().deserialize().ok()?;
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn link_uri(conn: &Connection, obj: &ObjRef) -> Option<String> {
    let reply = conn
        .call_method(
            Some(obj.bus.as_str()),
            obj.path.as_str(),
            Some(HYPERLINK),
            "GetURI",
            &(0i32,),
        )
        .ok()?;
    let uri: String = reply.body().deserialize().ok()?;
    if uri.is_empty() {
        None
    } else {
        Some(uri)
    }
}

fn document_info(conn: &Connection, obj: &ObjRef) -> (Option<String>, Option<String>) {
    let mut current = Some(obj.clone());
    for _ in 0..MAX_DEPTH {
        let Some(node) = current else {
            break;
        };
        let role = role_name(conn, &node).unwrap_or_default();
        if role == "document web" || role == "document frame" || role == "document" {
            let attrs = document_attributes(conn, &node);
            let title = attrs
                .get("Title")
                .cloned()
                .or_else(|| property_string(conn, &node, ACCESSIBLE, "Name"));
            let url = attrs
                .get("URI")
                .cloned()
                .or_else(|| attrs.get("DocURL").cloned());
            return (title.filter(|s| !s.is_empty()), url.filter(|s| !s.is_empty()));
        }
        current = parent(conn, &node);
    }
    (None, None)
}

fn document_attributes(conn: &Connection, obj: &ObjRef) -> HashMap<String, String> {
    let Ok(reply) = conn.call_method(
        Some(obj.bus.as_str()),
        obj.path.as_str(),
        Some(DOCUMENT),
        "GetAttributes",
        &(),
    ) else {
        return HashMap::new();
    };
    reply.body().deserialize().unwrap_or_default()
}

fn numeric_value(conn: &Connection, obj: &ObjRef) -> Option<String> {
    let value = property(conn, obj, VALUE, "CurrentValue").ok()?;
    match &*value {
        Value::F64(n) => Some(n.to_string()),
        Value::Value(inner) => match inner.as_ref() {
            Value::F64(n) => Some(n.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn app_pids(conn: &Connection, apps: &[ObjRef]) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    for app in apps {
        if let Some(pid) = pid_for_bus(conn, &app.bus) {
            map.insert(app.bus.clone(), pid);
        }
    }
    map
}

fn pid_for_bus(conn: &Connection, bus: &str) -> Option<u32> {
    let reply = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetConnectionUnixProcessID",
            &(bus,),
        )
        .ok()?;
    reply.body().deserialize().ok()
}

fn focused_target(conn: &Connection, window: Option<&WindowInfo>) -> anyhow::Result<Option<Target>> {
    let apps = list_apps(conn)?;
    let pids = app_pids(conn, &apps);
    let mut ordered = apps;
    if let Some(window) = window {
        ordered.sort_by_key(|app| {
            if pids.get(&app.bus) == Some(&window.pid) {
                0
            } else {
                1
            }
        });
    }
    let mut fallback = None;
    for app in ordered {
        let name = property_string(conn, &app, ACCESSIBLE, "Name").unwrap_or_default();
        if matches!(name.as_str(), "xfwm4" | "mutter" | "kwin" | "xfce4-session") {
            continue;
        }
        if let Some(found) = find_focused(conn, &app, 0) {
            let role = role_name(conn, &found).unwrap_or_default();
            let states = state_bits(conn, &found);
            let editable = states.contains(&7)
                || matches!(role.as_str(), "text" | "entry" | "password text" | "editbar" | "terminal");
            let target = snapshot(
                conn,
                &found,
                window,
                HitTestMethod::AtspiGetAccessibleAtPoint,
                Reliability::High,
                None,
            );
            if editable {
                return Ok(Some(target));
            }
            if fallback.is_none() {
                fallback = Some(target);
            }
        }
    }
    Ok(fallback)
}

fn find_focused(conn: &Connection, obj: &ObjRef, depth: usize) -> Option<ObjRef> {
    if depth > 25 {
        return None;
    }
    let states = state_bits(conn, obj);
    // ATSPI_STATE_FOCUSED = 12
    if states.contains(&12) {
        return Some(obj.clone());
    }
    for kid in children(conn, &obj.bus, &obj.path).unwrap_or_default() {
        if let Some(found) = find_focused(conn, &kid, depth + 1) {
            return Some(found);
        }
    }
    None
}

fn atspi_state_name(state: u32) -> Option<&'static str> {
    Some(match state {
        1 => "active",
        4 => "checked",
        7 => "editable",
        8 => "enabled",
        12 => "focused",
        24 => "sensitive",
        25 => "showing",
        30 => "visible",
        _ => return None,
    })
}

#[derive(Clone, Debug)]
struct WindowInfo {
    pid: u32,
    title: Option<String>,
    process_name: Option<String>,
    bounds: Option<Bounds>,
}

impl LinuxAccessibility {
    fn window_at(&self, point: Point) -> Option<WindowInfo> {
        let conn = self.display.as_ref()?;
        let root = conn.setup().roots.get(self.screen_num)?.root;
        // Live hover passes the current pointer. Trust X query_pointer then —
        // EWMH stacking can put a hosted fullscreen "External browser" above
        // the real interactive client.
        let pointer_matches =
            match x11rb::protocol::xproto::ConnectionExt::query_pointer(conn, root) {
                Ok(cookie) => match cookie.reply() {
                    Ok(reply) => {
                        (i32::from(reply.root_x) - point.x).abs() <= 1
                            && (i32::from(reply.root_y) - point.y).abs() <= 1
                    }
                    Err(_) => false,
                },
                Err(_) => false,
            };
        if pointer_matches {
            if let Some(info) = window_from_pointer_query(conn, root, point) {
                return Some(info);
            }
        }
        // GTK and Qt publish tiny helper windows at 10,10. For arbitrary
        // coordinates (CLI hit-test), prefer the EWMH stacking list and skip
        // unrealistically small windows.
        if let Some(info) = window_from_stacking(conn, root, point) {
            return Some(info);
        }
        window_from_pointer_query(conn, root, point)
    }
}

fn window_from_pointer_query(
    conn: &x11rb::rust_connection::RustConnection,
    root: u32,
    point: Point,
) -> Option<WindowInfo> {
    let mut window = root;
    loop {
        let reply = x11rb::protocol::xproto::ConnectionExt::query_pointer(conn, window)
            .ok()?
            .reply()
            .ok()?;
        if reply.child == x11rb::NONE {
            break;
        }
        window = reply.child;
    }
    let client = find_client_window(conn, window).unwrap_or(window);
    window_info(conn, client).filter(|info| {
        info.pid != std::process::id()
            && !info
                .process_name
                .as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case("uni-recorder"))
            && info
                .bounds
                .map(|b| b.width >= 16 && b.height >= 16 && b.contains(point))
                .unwrap_or(false)
    })
}

fn window_from_stacking(
    conn: &x11rb::rust_connection::RustConnection,
    root: u32,
    point: Point,
) -> Option<WindowInfo> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let atom = conn
        .intern_atom(false, b"_NET_CLIENT_LIST_STACKING")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let reply = conn
        .get_property(false, root, atom, AtomEnum::WINDOW, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    let mut windows: Vec<u32> = reply.value32()?.collect();
    windows.reverse(); // topmost first
    let self_pid = std::process::id();
    for window in windows {
        // _NET_CLIENT_LIST_STACKING keeps withdrawn windows. A fullscreen
        // window that is unmapped, or minimized (_NET_WM_STATE_HIDDEN), is
        // still listed and can sit last, so it would otherwise win every hit.
        if !window_is_visible_for_hit(conn, window) {
            continue;
        }
        let Some(info) = window_info(conn, window) else {
            continue;
        };
        // The recording overlay is a fullscreen window of this process. Skip it
        // so hit-testing still lands on the app underneath.
        if info.pid == self_pid
            || info
                .process_name
                .as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case("uni-recorder"))
        {
            continue;
        }
        let Some(bounds) = info.bounds else {
            continue;
        };
        if bounds.width >= 16 && bounds.height >= 16 && bounds.contains(point) {
            return Some(info);
        }
    }
    None
}

/// True when the window is mapped and viewable and not marked hidden.
fn window_is_visible_for_hit(conn: &x11rb::rust_connection::RustConnection, window: u32) -> bool {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState};
    match conn.get_window_attributes(window).map(|c| c.reply()) {
        Ok(Ok(attrs)) => {
            if attrs.map_state != MapState::VIEWABLE {
                return false;
            }
        }
        // The window disappeared between listing and querying.
        _ => return false,
    }
    let Ok(Ok(hidden)) = conn
        .intern_atom(true, b"_NET_WM_STATE_HIDDEN")
        .map(|c| c.reply())
    else {
        return true;
    };
    if hidden.atom == x11rb::NONE {
        return true;
    }
    let Ok(Ok(state_atom)) = conn.intern_atom(true, b"_NET_WM_STATE").map(|c| c.reply()) else {
        return true;
    };
    if state_atom.atom == x11rb::NONE {
        return true;
    }
    if let Ok(cookie) = conn.get_property(false, window, state_atom.atom, AtomEnum::ATOM, 0, 64) {
        if let Ok(reply) = cookie.reply() {
            if let Some(states) = reply.value32() {
                if states.into_iter().any(|atom| atom == hidden.atom) {
                    return false;
                }
            }
        }
    }
    true
}

fn window_info(conn: &x11rb::rust_connection::RustConnection, window: u32) -> Option<WindowInfo> {
    let pid = window_pid(conn, window).unwrap_or(0);
    let title = window_title(conn, window);
    let process_name = if pid != 0 { process_name(pid) } else { None };
    let bounds = window_bounds(conn, window);
    Some(WindowInfo {
        pid,
        title,
        process_name,
        bounds,
    })
}

fn find_client_window(
    conn: &x11rb::rust_connection::RustConnection,
    mut window: u32,
) -> Option<u32> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let wm_state = conn
        .intern_atom(false, b"WM_STATE")
        .ok()?
        .reply()
        .ok()?
        .atom;
    for _ in 0..16 {
        if let Ok(cookie) = conn.get_property(false, window, wm_state, AtomEnum::ANY, 0, 0) {
            if let Ok(reply) = cookie.reply() {
                if reply.type_ != 0 {
                    return Some(window);
                }
            }
        }
        let tree = conn.query_tree(window).ok()?.reply().ok()?;
        if tree.parent == x11rb::NONE || tree.parent == tree.root {
            return Some(window);
        }
        window = tree.parent;
    }
    Some(window)
}

fn window_pid(conn: &x11rb::rust_connection::RustConnection, window: u32) -> Option<u32> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let atom = conn
        .intern_atom(false, b"_NET_WM_PID")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let reply = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let pid = reply.value32()?.next();
    pid
}

fn window_title(conn: &x11rb::rust_connection::RustConnection, window: u32) -> Option<String> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let utf8 = conn
        .intern_atom(false, b"UTF8_STRING")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let net_name = conn
        .intern_atom(false, b"_NET_WM_NAME")
        .ok()?
        .reply()
        .ok()?
        .atom;
    if let Ok(cookie) = conn.get_property(false, window, net_name, utf8, 0, 1024) {
        if let Ok(reply) = cookie.reply() {
            if !reply.value.is_empty() {
                return String::from_utf8(reply.value).ok();
            }
        }
    }
    let reply = conn
        .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    String::from_utf8(reply.value).ok()
}

fn window_bounds(conn: &x11rb::rust_connection::RustConnection, window: u32) -> Option<Bounds> {
    use x11rb::protocol::xproto::ConnectionExt;
    let geom = conn.get_geometry(window).ok()?.reply().ok()?;
    let root = conn.setup().roots.first()?.root;
    let trans = conn
        .translate_coordinates(window, root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    let raw = Bounds {
        x: i32::from(trans.dst_x),
        y: i32::from(trans.dst_y),
        width: i32::from(geom.width),
        height: i32::from(geom.height),
    };
    Some(match gtk_frame_extents(conn, window) {
        Some(extents) => subtract_frame_extents(raw, extents),
        None => raw,
    })
}

fn gtk_frame_extents(
    conn: &x11rb::rust_connection::RustConnection,
    window: u32,
) -> Option<[u32; 4]> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let atom = conn
        .intern_atom(true, b"_GTK_FRAME_EXTENTS")
        .ok()?
        .reply()
        .ok()?
        .atom;
    if atom == 0 {
        return None;
    }
    let reply = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 4)
        .ok()?
        .reply()
        .ok()?;
    let values: Vec<u32> = reply.value32()?.take(4).collect();
    if values.len() == 4 {
        Some([values[0], values[1], values[2], values[3]])
    } else {
        None
    }
}

/// Subtract `_GTK_FRAME_EXTENTS` (left, right, top, bottom invisible CSD shadow)
/// from a raw X11 window rectangle, clamping width and height safely.
fn subtract_frame_extents(bounds: Bounds, [left, right, top, bottom]: [u32; 4]) -> Bounds {
    let left = i32::try_from(left).unwrap_or(0).max(0);
    let right = i32::try_from(right).unwrap_or(0).max(0);
    let top = i32::try_from(top).unwrap_or(0).max(0);
    let bottom = i32::try_from(bottom).unwrap_or(0).max(0);
    let horiz = left.saturating_add(right);
    let vert = top.saturating_add(bottom);
    if horiz >= bounds.width || vert >= bounds.height {
        return bounds;
    }
    Bounds {
        x: bounds.x.saturating_add(left),
        y: bounds.y.saturating_add(top),
        width: (bounds.width - horiz).max(0),
        height: (bounds.height - vert).max(0),
    }
}

fn process_name(pid: u32) -> Option<String> {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn fallback_from_window(window: Option<WindowInfo>, point: Point, reason: String) -> Target {
    if let Some(window) = window {
        Target::window_fallback(
            window.process_name.clone(),
            if window.pid == 0 {
                None
            } else {
                Some(window.pid)
            },
            window.process_name,
            window.title,
            window.bounds.or(Some(Bounds {
                x: point.x,
                y: point.y,
                width: 0,
                height: 0,
            })),
            format!("{reason}. Recorded window identity and coordinates because the application exposed no usable accessibility tree."),
        )
    } else {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            && std::env::var_os("DISPLAY").is_none();
        let extra = if wayland {
            " Wayland does not give this process a global window list; AT-SPI is the supported path."
        } else {
            ""
        };
        Target::unavailable(format!("{reason}.{extra}"), Some(point))
    }
}


#[cfg(test)]
mod frame_extents_tests {
    use super::*;

    #[test]
    fn subtracts_gtk_frame_extents_and_clamps_safely() {
        let raw = Bounds { x: 100, y: 50, width: 1032, height: 842 };
        let trimmed = subtract_frame_extents(raw, [16, 16, 10, 32]);
        assert_eq!(trimmed, Bounds { x: 116, y: 60, width: 1000, height: 800 });

        // Unreasonable extents larger than the window leave raw bounds intact.
        let tiny = Bounds { x: 0, y: 0, width: 20, height: 20 };
        assert_eq!(subtract_frame_extents(tiny, [16, 16, 10, 32]), tiny);
    }
}
