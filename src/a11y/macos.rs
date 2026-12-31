//! macOS accessibility hit-testing with `AXUIElementCopyElementAtPosition`.

use super::AccessibilityBackend;
use crate::model::{Bounds, HitTestMethod, Point, Reliability, Target};
use crate::redact::redact_value;
use accessibility_sys::{
    kAXErrorSuccess, AXUIElementCopyAttributeValue, AXUIElementCopyElementAtPosition,
    AXUIElementCreateSystemWide, AXUIElementGetPid, AXUIElementRef, AXValueGetValue,
    kAXBoundsForRangeParameterizedAttribute, kAXDescriptionAttribute, kAXEnabledAttribute,
    kAXFocusedAttribute, kAXFocusedUIElementAttribute, kAXHelpAttribute, kAXIdentifierAttribute,
    kAXParentAttribute, kAXPositionAttribute, kAXRoleAttribute, kAXRoleDescriptionAttribute,
    kAXSelectedAttribute, kAXSizeAttribute, kAXSubroleAttribute, kAXTitleAttribute,
    kAXValueAttribute, kAXValueTypeCGPoint, kAXValueTypeCGSize, kAXWindowsAttribute,
    AXUIElementCreateApplication, AXUIElementSetAttributeValue, AXValueRef,
};
use core_foundation::boolean::CFBoolean;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::geometry::{CGPoint, CGSize};
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowBounds, kCGWindowListExcludeDesktopElements,
    kCGWindowListOptionOnScreenOnly, kCGWindowOwnerPID,
};
use std::ffi::c_void;
use std::ptr;

pub struct MacosAccessibility {
    trusted: bool,
}

impl MacosAccessibility {
    pub fn new() -> Self {
        Self {
            trusted: is_trusted(),
        }
    }
}

impl AccessibilityBackend for MacosAccessibility {
    fn element_at(&mut self, point: Point) -> Target {
        if !self.trusted {
            self.trusted = is_trusted();
        }
        if !self.trusted {
            return Target::unavailable(
                "macOS Accessibility permission is not granted. Enable it in System Settings → Privacy & Security → Accessibility.",
                Some(point),
            );
        }
        unsafe { element_at_point(point) }
    }

    fn focused_element(&mut self) -> Option<Target> {
        unsafe { focused() }
    }

    fn pointer_position(&mut self) -> Option<Point> {
        let loc = core_graphics::event::CGEvent::new(core_graphics::event_source::CGEventSource::new(
            core_graphics::event_source::CGEventSourceStateID::CombinedSessionState,
        ).ok()?)
        .ok()?
        .location();
        Some(Point {
            x: loc.x as i32,
            y: loc.y as i32,
        })
    }

    fn status(&self) -> String {
        if self.trusted {
            "macOS Accessibility API ready".into()
        } else {
            "macOS Accessibility permission missing".into()
        }
    }
}

fn is_trusted() -> bool {
    unsafe { accessibility_sys::AXIsProcessTrusted() }
}

unsafe fn element_at_point(point: Point) -> Target {
    let system = AXUIElementCreateSystemWide();
    if system.is_null() {
        return Target::unavailable("AXUIElementCreateSystemWide failed", Some(point));
    }
    let mut element: AXUIElementRef = ptr::null_mut();
    let err = AXUIElementCopyElementAtPosition(system, point.x as f32, point.y as f32, &mut element);
    if err != kAXErrorSuccess || element.is_null() {
        return Target::window_fallback(
            None,
            None,
            None,
            None,
            None,
            format!("AXUIElementCopyElementAtPosition failed with AXError {err}"),
        );
    }
    let mut target = snapshot(element, HitTestMethod::MacosAccessibility);
    if let Some(pid) = target.process_id.filter(|pid| *pid != std::process::id()).or_else(|| {
        app_pid_under_point(point).map(|pid| pid as u32)
    }) {
        enable_app_accessibility(pid as i32);
        let app = AXUIElementCreateApplication(pid as i32);
        if !app.is_null() {
            let mut under: AXUIElementRef = ptr::null_mut();
            let under_err =
                AXUIElementCopyElementAtPosition(app, point.x as f32, point.y as f32, &mut under);
            if under_err == kAXErrorSuccess && !under.is_null() {
                let deeper = deepen_ax(under, point);
                target = snapshot(deeper, HitTestMethod::MacosAccessibility);
            }
        }
    } else {
        let deeper = deepen_ax(element, point);
        if deeper != element {
            target = snapshot(deeper, HitTestMethod::MacosAccessibility);
        }
    }
    target
}

unsafe fn enable_app_accessibility(pid: i32) {
    if pid <= 0 {
        return;
    }
    let app = AXUIElementCreateApplication(pid);
    if app.is_null() {
        return;
    }
    let yes = CFBoolean::true_value();
    for attr in ["AXManualAccessibility", "AXEnhancedUserInterface"] {
        let name = CFString::new(attr);
        let _ = AXUIElementSetAttributeValue(app, name.as_concrete_TypeRef(), yes.as_CFTypeRef());
    }
}

unsafe fn deepen_ax(start: AXUIElementRef, point: Point) -> AXUIElementRef {
    let mut current = start;
    for _ in 0..24 {
        let Some(children) = copy_attr(current, "AXChildren") else {
            break;
        };
        let array = core_foundation::array::CFArray::wrap_under_create_rule(children as _);
        let mut best: Option<(i64, AXUIElementRef)> = None;
        for item in array.iter() {
            let child = *item as AXUIElementRef;
            if child.is_null() {
                continue;
            }
            let Some(bounds) = element_bounds(child) else {
                continue;
            };
            if bounds.contains(point) {
                let area = bounds.area();
                if best.as_ref().is_none_or(|(best_area, _)| area > 0 && area < *best_area) {
                    best = Some((area, child));
                }
            }
        }
        match best {
            Some((_, next)) if next != current => current = next,
            _ => break,
        }
    }
    current
}

unsafe fn app_pid_under_point(point: Point) -> Option<i32> {
    let windows = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    let self_pid = std::process::id() as i32;
    for item in windows.iter() {
        let dict = CFDictionary::<CFString, CFType>::wrap_under_get_rule(
            *item as CFDictionaryRef,
        );
        let Some(pid_value) = dict.find(CFString::wrap_under_get_rule(kCGWindowOwnerPID)) else {
            continue;
        };
        let Some(pid) = pid_value.downcast::<CFNumber>().and_then(|n| n.to_i32()) else {
            continue;
        };
        if pid == self_pid || pid <= 0 {
            continue;
        }
        let Some(bounds_value) = dict.find(CFString::wrap_under_get_rule(kCGWindowBounds)) else {
            continue;
        };
        let Some(bounds) = bounds_value.downcast::<CFDictionary>() else {
            continue;
        };
        let bounds = bounds.to_untyped();
        let read = |key: &str| -> Option<f64> {
            let value = bounds.find(CFString::new(key))?;
            value.downcast::<CFNumber>().and_then(|n| n.to_f64())
        };
        let (Some(x), Some(y), Some(w), Some(h)) = (read("X"), read("Y"), read("Width"), read("Height"))
        else {
            continue;
        };
        if (point.x as f64) >= x
            && (point.y as f64) >= y
            && (point.x as f64) < x + w
            && (point.y as f64) < y + h
        {
            return Some(pid);
        }
    }
    None
}

unsafe fn focused() -> Option<Target> {
    let system = AXUIElementCreateSystemWide();
    let value = copy_attr(system, kAXFocusedUIElementAttribute)?;
    let element = value as AXUIElementRef;
    if element.is_null() {
        return None;
    }
    Some(snapshot(element, HitTestMethod::MacosAccessibility))
}

unsafe fn snapshot(element: AXUIElementRef, method: HitTestMethod) -> Target {
    let role = attr_string(element, kAXRoleAttribute);
    let subrole = attr_string(element, kAXSubroleAttribute);
    let role_description = attr_string(element, kAXRoleDescriptionAttribute);
    let name = attr_string(element, kAXTitleAttribute)
        .or_else(|| attr_string(element, kAXDescriptionAttribute))
        .or_else(|| attr_string(element, "AXLabel"))
        .or_else(|| attr_string(element, "AXPlaceholderValue"));
    let description = attr_string(element, kAXDescriptionAttribute)
        .or_else(|| attr_string(element, kAXHelpAttribute));
    let automation_id = attr_string(element, kAXIdentifierAttribute);
    // AXDOMIdentifier is the HTML id. AXIdentifier is a different accessibility id.
    let html_id = attr_string(element, "AXDOMIdentifier");
    let html_class = attr_string_list(element, "AXDOMClassList");
    let html_tag = attr_string(element, "AXDOMTagName");
    let url = attr_string(element, "AXURL");
    let secure = role
        .as_deref()
        .map(|r| r == "AXSecureTextField")
        .unwrap_or(false)
        || subrole.as_deref() == Some("AXSecureTextField");
    let value = if secure {
        None
    } else {
        attr_string(element, kAXValueAttribute)
    };
    let selected_text = if secure {
        None
    } else {
        attr_string(element, "AXSelectedText")
    };
    let bounds = element_bounds(element);
    let mut pid: i32 = 0;
    AXUIElementGetPid(element, &mut pid);
    let tree_path = tree_path(element);
    let window_title = window_title(element);
    let process_name = process_name(pid as u32);
    let (page_title, page_url) = document_info(element);
    let mut target = Target {
        application: process_name.clone(),
        process_id: if pid > 0 { Some(pid as u32) } else { None },
        process_name,
        window_title,
        role: role.clone(),
        name,
        description,
        role_description,
        automation_id,
        tree_path,
        bounds,
        value: None,
        selected_text,
        url,
        page_title,
        page_url,
        states: ax_states(element),
        hit_test: method,
        reliability: Reliability::High,
        limitation: None,
        secure,
        html_id,
        html_tag: html_tag.or(subrole),
        html_class,
        dom: None,
        window_bounds: None,
    };
    target.value = redact_value(&target, value);
    target
}

unsafe fn ax_states(element: AXUIElementRef) -> Vec<String> {
    let mut states = Vec::new();
    if attr_bool(element, kAXEnabledAttribute) == Some(true) {
        states.push("enabled".into());
    }
    if attr_bool(element, kAXFocusedAttribute) == Some(true) {
        states.push("focused".into());
    }
    if attr_bool(element, kAXSelectedAttribute) == Some(true) {
        states.push("selected".into());
    }
    states
}

unsafe fn attr_bool(element: AXUIElementRef, attr: &str) -> Option<bool> {
    let value = copy_attr(element, attr)?;
    let cf = CFType::wrap_under_create_rule(value);
    cf.downcast::<CFBoolean>().map(|flag| flag == CFBoolean::true_value())
}

unsafe fn document_info(element: AXUIElementRef) -> (Option<String>, Option<String>) {
    let mut current = element;
    for _ in 0..40 {
        let role = attr_string(current, kAXRoleAttribute).unwrap_or_default();
        if role == "AXWebArea" || role == "AXDocument" {
            let title = attr_string(current, kAXTitleAttribute);
            let url = attr_string(current, "AXURL").or_else(|| attr_string(current, "AXDocument"));
            return (title, url);
        }
        match copy_attr(current, kAXParentAttribute) {
            Some(parent) if !parent.is_null() => current = parent as AXUIElementRef,
            _ => break,
        }
    }
    (None, None)
}

unsafe fn tree_path(element: AXUIElementRef) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = element;
    for _ in 0..40 {
        let role = attr_string(current, kAXRoleAttribute).unwrap_or_else(|| "AXUnknown".into());
        let name = attr_string(current, kAXTitleAttribute).unwrap_or_default();
        if name.is_empty() {
            path.push(role);
        } else {
            path.push(format!("{role}:{name}"));
        }
        match copy_attr(current, kAXParentAttribute) {
            Some(parent) if !parent.is_null() => current = parent as AXUIElementRef,
            _ => break,
        }
    }
    path.reverse();
    path
}

unsafe fn window_title(element: AXUIElementRef) -> Option<String> {
    let mut current = element;
    for _ in 0..40 {
        let role = attr_string(current, kAXRoleAttribute).unwrap_or_default();
        if role == "AXWindow" {
            return attr_string(current, kAXTitleAttribute);
        }
        match copy_attr(current, kAXParentAttribute) {
            Some(parent) if !parent.is_null() => current = parent as AXUIElementRef,
            _ => break,
        }
    }
    None
}

unsafe fn element_bounds(element: AXUIElementRef) -> Option<Bounds> {
    let pos_ref = copy_attr(element, kAXPositionAttribute)? as AXValueRef;
    let size_ref = copy_attr(element, kAXSizeAttribute)? as AXValueRef;
    let mut point = CGPoint::new(0.0, 0.0);
    let mut size = CGSize::new(0.0, 0.0);
    if !AXValueGetValue(pos_ref, kAXValueTypeCGPoint, &mut point as *mut _ as *mut c_void) {
        return None;
    }
    if !AXValueGetValue(size_ref, kAXValueTypeCGSize, &mut size as *mut _ as *mut c_void) {
        return None;
    }
    Some(Bounds {
        x: point.x as i32,
        y: point.y as i32,
        width: size.width as i32,
        height: size.height as i32,
    })
}

unsafe fn attr_string(element: AXUIElementRef, attr: &str) -> Option<String> {
    let value = copy_attr(element, attr)?;
    let cf = CFType::wrap_under_create_rule(value);
    cf.downcast::<CFString>().map(|s| s.to_string()).filter(|s| !s.is_empty())
}

unsafe fn attr_string_list(element: AXUIElementRef, attr: &str) -> Option<String> {
    let value = copy_attr(element, attr)?;
    let cf = CFType::wrap_under_create_rule(value);
    if let Some(text) = cf.downcast::<CFString>() {
        let text = text.to_string();
        return if text.is_empty() { None } else { Some(text) };
    }
    let array = cf.downcast::<core_foundation::array::CFArray>()?;
    let mut parts = Vec::new();
    for item in array.iter() {
        let item = CFType::wrap_under_get_rule(*item);
        if let Some(text) = item.downcast::<CFString>() {
            let text = text.to_string();
            if !text.is_empty() {
                parts.push(text);
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

unsafe fn copy_attr(element: AXUIElementRef, attr: &str) -> Option<CFTypeRef> {
    let name = CFString::new(attr);
    let mut value: CFTypeRef = ptr::null();
    let err = AXUIElementCopyAttributeValue(element, name.as_concrete_TypeRef(), &mut value);
    if err == kAXErrorSuccess && !value.is_null() {
        Some(value)
    } else {
        None
    }
}

fn process_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let output = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

#[allow(dead_code)]
fn unused_constants() {
    let _ = (
        kAXBoundsForRangeParameterizedAttribute,
        kAXWindowsAttribute,
        std::mem::size_of::<CFStringRef>(),
    );
}
