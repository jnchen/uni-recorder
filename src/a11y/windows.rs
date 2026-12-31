//! Windows accessibility: UI Automation (`CUIAutomation8` / `IUIAutomation2`)
//! plus MSAA `IAccessible` as a supplement. Hit-testing uses
//! `IUIAutomation::ElementFromPoint`, `AccessibleObjectFromWindow`, and
//! `AccessibleObjectFromPoint`. IAccessible2 attributes stay available for
//! HTML id, tag, and class.

use super::AccessibilityBackend;
use crate::model::{Bounds, HitTestMethod, Point, Reliability, Target};
use crate::redact::redact_value;
use std::collections::HashMap;
use windows::core::{Interface, BSTR, GUID};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    AccessibleObjectFromPoint, AccessibleObjectFromWindow, CUIAutomation8, IAccessible,
    IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationLegacyIAccessiblePattern, IUIAutomationTreeWalker, IUIAutomationValuePattern,
    UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId, UIA_LegacyIAccessiblePatternId,
    UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId, UIA_ProcessIdPropertyId,
    UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetTopWindow,
    GetWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    WindowFromPoint, GA_ROOT, GUITHREADINFO, GW_HWNDNEXT, OBJID_CLIENT,
};

const CHILDID_SELF: i32 = 0;
const UIA_TIMEOUT_MS: u32 = 2000;

pub struct WindowsAccessibility {
    status: String,
    automation: Option<IUIAutomation>,
    hover_cache: Option<IUIAutomationCacheRequest>,
    process_cache: HashMap<u32, String>,
}

// COM interfaces are created on the thread that performs the hit test.
unsafe impl Send for WindowsAccessibility {}

impl WindowsAccessibility {
    pub fn new() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        match create_automation() {
            Ok(automation) => {
                let hover_cache = unsafe { create_hover_cache_request(&automation).ok() };
                Self {
                    status: "UI Automation ready (MSAA supplement enabled)".into(),
                    automation: Some(automation),
                    hover_cache,
                    process_cache: HashMap::new(),
                }
            }
            Err(err) => Self {
                status: format!("UI Automation unavailable: {err}; MSAA will be used"),
                automation: None,
                hover_cache: None,
                process_cache: HashMap::new(),
            },
        }
    }
}

impl AccessibilityBackend for WindowsAccessibility {
    fn element_at(&mut self, point: Point) -> Target {
        let started = std::time::Instant::now();
        if self.automation.is_none() {
            self.automation = create_automation().ok();
        }
        let uia = self
            .automation
            .as_ref()
            .and_then(|automation| unsafe { uia_at_point(automation, point).ok() });
        let uia_specific = uia.as_ref().is_some_and(|target| {
            target.name.as_deref().is_some_and(|name| !name.is_empty())
                || target.automation_id.as_deref().is_some_and(|id| !id.is_empty())
                || !generic_role(target.role.as_deref())
        });
        let msaa = if uia_specific {
            None
        } else {
            unsafe { msaa_at_point(point).ok() }
        };
        let mut target = match (uia, msaa) {
            (Some(uia), Some(msaa)) => merge_uia_msaa(uia, msaa),
            (Some(uia), None) => uia,
            (None, Some(msaa)) => msaa,
            (None, None) => window_fallback(point),
        };
        if is_recorder_target(&target) {
            if let Some(under) = unsafe { target_below_overlay(point) } {
                target = under;
            }
        }
        unsafe {
            enrich_html_from_point(point, &mut target);
            if target.window_bounds.is_none() {
                target.window_bounds = window_bounds_at_point(point);
            }
        }
        crate::debuglog::write(format!(
            "hit ({},{}) {}ms app={:?} process={:?} role={:?} name={:?} window={:?} bounds={:?} chromium={} pid={:?}",
            point.x,
            point.y,
            started.elapsed().as_millis(),
            target.application,
            target.process_name,
            target.role,
            target.name,
            target.window_title,
            target.bounds,
            crate::browser::is_chromium_browser(&target),
            target.process_id,
        ));
        target
    }

    fn hover_element_at(&mut self, point: Point) -> Target {
        let started = std::time::Instant::now();
        if self.automation.is_none() {
            self.automation = create_automation().ok();
        }
        if self.hover_cache.is_none() {
            if let Some(automation) = self.automation.as_ref() {
                self.hover_cache = unsafe { create_hover_cache_request(automation).ok() };
            }
        }
        let target = match (self.automation.as_ref(), self.hover_cache.as_ref()) {
            (Some(automation), Some(cache)) => unsafe {
                uia_hover_at_point(automation, cache, point, &mut self.process_cache)
                    .unwrap_or_else(|_| window_fallback(point))
            },
            _ => window_fallback(point),
        };
        crate::debuglog::write(format!(
            "hover-hit ({},{}) {}ms app={:?} process={:?} role={:?} name={:?} window={:?} bounds={:?} win_bounds={:?} chromium={} pid={:?}",
            point.x,
            point.y,
            started.elapsed().as_millis(),
            target.application,
            target.process_name,
            target.role,
            target.name,
            target.window_title,
            target.bounds,
            target.window_bounds,
            crate::browser::is_chromium_browser(&target),
            target.process_id,
        ));
        target
    }

    fn focused_element(&mut self) -> Option<Target> {
        let uia = create_automation().ok().and_then(|automation| unsafe {
            let element = automation.GetFocusedElement().ok()?;
            snapshot_uia(&automation, &element, HitTestMethod::UiAutomation).ok()
        });
        let msaa = unsafe { msaa_focused().ok() };
        let mut target = match (uia, msaa) {
            (Some(uia), Some(msaa)) => merge_uia_msaa(uia, msaa),
            (Some(uia), None) => uia,
            (None, Some(msaa)) => msaa,
            (None, None) => return None,
        };
        if let Some(bounds) = target.bounds {
            let point = Point {
                x: bounds.x + bounds.width / 2,
                y: bounds.y + bounds.height / 2,
            };
            unsafe {
                enrich_html_from_point(point, &mut target);
            }
        }
        Some(target)
    }

    fn pointer_position(&mut self) -> Option<Point> {
        unsafe {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt).ok()?;
            Some(Point { x: pt.x, y: pt.y })
        }
    }

    fn status(&self) -> String {
        self.status.clone()
    }
}

fn create_automation() -> windows::core::Result<IUIAutomation> {
    unsafe {
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let _ = automation.SetConnectionTimeout(UIA_TIMEOUT_MS);
        let _ = automation.SetTransactionTimeout(UIA_TIMEOUT_MS);
        automation.cast()
    }
}

unsafe fn create_hover_cache_request(
    automation: &IUIAutomation,
) -> windows::core::Result<IUIAutomationCacheRequest> {
    let req = automation.CreateCacheRequest()?;
    req.AddProperty(UIA_BoundingRectanglePropertyId)?;
    req.AddProperty(UIA_ControlTypePropertyId)?;
    req.AddProperty(UIA_NamePropertyId)?;
    req.AddProperty(UIA_ProcessIdPropertyId)?;
    req.AddProperty(UIA_NativeWindowHandlePropertyId)?;
    Ok(req)
}

/// Fast hover hit-test: fetches BoundingRectangle, ControlType, Name,
/// ProcessId, and NativeWindowHandle in a single cross-process COM call via
/// `ElementFromPointBuildCache`. Skips tree_path, ValuePattern,
/// LegacyIAccessible, and MSAA so live hover stays responsive.
unsafe fn uia_hover_at_point(
    automation: &IUIAutomation,
    cache: &IUIAutomationCacheRequest,
    point: Point,
    process_cache: &mut HashMap<u32, String>,
) -> windows::core::Result<Target> {
    let element = automation.ElementFromPointBuildCache(
        POINT {
            x: point.x,
            y: point.y,
        },
        cache,
    )?;
    let pid = element.CachedProcessId().ok().map(|p| p as u32);
    if pid == Some(std::process::id()) {
        if let Some(hwnd) = window_below_overlay(point) {
            return Ok(window_target_from_hwnd(hwnd, process_cache));
        }
    }
    let bounds = element.CachedBoundingRectangle().ok().map(rect_to_bounds);
    let role = control_type_name(element.CachedControlType().unwrap_or_default().0);
    let name = bstr_to_string(element.CachedName().ok());
    let cached_hwnd = element
        .CachedNativeWindowHandle()
        .ok()
        .filter(|h| !h.0.is_null());
    let hwnd = cached_hwnd.or_else(|| hwnd_at_point_skip_self(point));
    let root_hwnd = hwnd.map(|h| root_window(h));
    let window_bounds = root_hwnd.and_then(|h| window_bounds_for_hwnd(h));
    let window_title = root_hwnd.and_then(|h| window_title_of(h));
    let process_name = pid.and_then(|p| cached_process_name(process_cache, p));
    Ok(Target {
        application: process_name.clone(),
        process_id: pid,
        process_name,
        window_title,
        role: Some(role),
        name,
        description: None,
        role_description: None,
        automation_id: None,
        tree_path: Vec::new(),
        bounds,
        value: None,
        selected_text: None,
        url: None,
        page_title: None,
        page_url: None,
        states: Vec::new(),
        hit_test: HitTestMethod::UiAutomation,
        reliability: Reliability::High,
        limitation: None,
        secure: false,
        html_id: None,
        html_tag: None,
        html_class: None,
        dom: None,
        window_bounds,
    })
}

fn cached_process_name(cache: &mut HashMap<u32, String>, pid: u32) -> Option<String> {
    if let Some(name) = cache.get(&pid) {
        return Some(name.clone());
    }
    let name = process_image_name(pid)?;
    if cache.len() > 256 {
        cache.clear();
    }
    cache.insert(pid, name.clone());
    Some(name)
}

unsafe fn root_window(hwnd: HWND) -> HWND {
    let root = GetAncestor(hwnd, GA_ROOT);
    if root.0.is_null() {
        hwnd
    } else {
        root
    }
}

unsafe fn window_title_of(hwnd: HWND) -> Option<String> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut buf = [0u16; 512];
    let len = GetWindowTextW(hwnd, &mut buf);
    if len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

unsafe fn hwnd_at_point_skip_self(point: Point) -> Option<HWND> {
    let hwnd = WindowFromPoint(POINT {
        x: point.x,
        y: point.y,
    });
    if !hwnd.0.is_null() {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 && pid != std::process::id() {
            return Some(hwnd);
        }
    }
    window_below_overlay(point)
}

unsafe fn window_bounds_for_hwnd(hwnd: HWND) -> Option<Bounds> {
    if hwnd.0.is_null() {
        return None;
    }
    let root = root_window(hwnd);
    let mut rect = RECT::default();
    let got_dwm = DwmGetWindowAttribute(
        root,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        (&mut rect as *mut RECT).cast(),
        std::mem::size_of::<RECT>() as u32,
    )
    .is_ok();
    if !got_dwm && GetWindowRect(root, &mut rect).is_err() {
        return None;
    }
    let bounds = rect_to_bounds(rect);
    if bounds.width > 0 && bounds.height > 0 {
        Some(bounds)
    } else {
        None
    }
}

unsafe fn window_bounds_at_point(point: Point) -> Option<Bounds> {
    let hwnd = hwnd_at_point_skip_self(point)?;
    window_bounds_for_hwnd(hwnd)
}

unsafe fn window_target_from_hwnd(hwnd: HWND, process_cache: &mut HashMap<u32, String>) -> Target {
    let root = root_window(hwnd);
    let mut pid = 0u32;
    GetWindowThreadProcessId(root, Some(&mut pid));
    let pid_opt = if pid == 0 { None } else { Some(pid) };
    let process_name = pid_opt.and_then(|p| cached_process_name(process_cache, p));
    let title = window_title_of(root);
    let win_bounds = window_bounds_for_hwnd(root);
    let mut target = Target::window_fallback(
        process_name.clone(),
        pid_opt,
        process_name,
        title,
        win_bounds,
        "Fast hover hit over window below overlay",
    );
    target.window_bounds = win_bounds;
    target
}

unsafe fn uia_at_point(automation: &IUIAutomation, point: Point) -> windows::core::Result<Target> {
    let element = automation.ElementFromPoint(POINT {
        x: point.x,
        y: point.y,
    })?;
    let mut target = snapshot_uia(automation, &element, HitTestMethod::UiAutomation)?;
    if target.process_id == Some(std::process::id()) {
        if let Some(hwnd) = window_below_overlay(point) {
            wake_window_accessibility(hwnd);
            if let Ok(under) = automation.ElementFromHandle(hwnd) {
                target = snapshot_uia(automation, &under, HitTestMethod::UiAutomation)?;
                if let Some(deeper) = deepest_child_at(automation, &under, point) {
                    target = snapshot_uia(automation, &deeper, HitTestMethod::UiAutomation)?;
                }
            }
        }
    } else if !chromium_process(target.process_name.as_deref()) {
        // Chromium's control tree is huge; walking it for hover is slow and still
        // lands on the document. The extension supplies the real DOM bounds.
        if let Some(deeper) = deepest_child_at(automation, &element, point) {
            let candidate = snapshot_uia(automation, &deeper, HitTestMethod::UiAutomation)?;
            if more_specific(&candidate, &target) {
                target = candidate;
            }
        }
    }
    Ok(target)
}

unsafe fn window_below_overlay(point: Point) -> Option<HWND> {
    let self_pid = std::process::id();
    let mut hwnd = GetTopWindow(None).ok()?;
    for _ in 0..256 {
        if IsWindowVisible(hwnd).as_bool() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 && pid != self_pid {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok()
                    && point.x >= rect.left
                    && point.y >= rect.top
                    && point.x < rect.right
                    && point.y < rect.bottom
                {
                    return Some(hwnd);
                }
            }
        }
        hwnd = GetWindow(hwnd, GW_HWNDNEXT).ok()?;
        if hwnd.0.is_null() {
            break;
        }
    }
    None
}

unsafe fn deepest_child_at(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    point: Point,
) -> Option<IUIAutomationElement> {
    let walker = automation.ControlViewWalker().ok()?;
    let mut current = root.clone();
    for _ in 0..24 {
        let mut child = walker.GetFirstChildElement(&current).ok();
        let mut best: Option<(i32, IUIAutomationElement)> = None;
        while let Some(node) = child {
            if let Ok(rect) = node.CurrentBoundingRectangle() {
                if point.x >= rect.left
                    && point.y >= rect.top
                    && point.x < rect.right
                    && point.y < rect.bottom
                {
                    let area = (rect.right - rect.left).saturating_mul(rect.bottom - rect.top);
                    if best.as_ref().is_none_or(|(best_area, _)| area < *best_area) {
                        best = Some((area, node.clone()));
                    }
                }
            }
            child = walker.GetNextSiblingElement(&node).ok();
        }
        match best {
            Some((_, next)) => current = next,
            None => break,
        }
    }
    Some(current)
}

unsafe fn snapshot_uia(
    automation: &IUIAutomation,
    element: &IUIAutomationElement,
    method: HitTestMethod,
) -> windows::core::Result<Target> {
    let name = bstr_to_string(element.CurrentName().ok());
    let automation_id = bstr_to_string(element.CurrentAutomationId().ok());
    let role = control_type_name(element.CurrentControlType().unwrap_or_default().0);
    let role_description = bstr_to_string(element.CurrentLocalizedControlType().ok());
    let pid = element.CurrentProcessId().ok().map(|p| p as u32);
    let bounds = element.CurrentBoundingRectangle().ok().map(rect_to_bounds);
    let secure = element.CurrentIsPassword().ok().map(|b| b.as_bool()).unwrap_or(false);
    let value = if secure { None } else { uia_value(element) };
    let walker = automation.ControlViewWalker()?;
    let tree_path = tree_path(&walker, element);
    let window_title = window_title_from_element(&walker, element).or_else(|| {
        pid.and_then(|_| window_from_point_title())
    });
    let process_name = pid.and_then(process_image_name);
    let class_name = bstr_to_string(element.CurrentClassName().ok());
    let framework = bstr_to_string(element.CurrentFrameworkId().ok());
    let aria_role = bstr_to_string(element.CurrentAriaRole().ok());
    let help = bstr_to_string(element.CurrentHelpText().ok());
    let description = help;
    let mut target = Target {
        application: process_name.clone(),
        process_id: pid,
        process_name,
        window_title,
        role: Some(role),
        name,
        description,
        role_description,
        automation_id,
        tree_path,
        bounds,
        value: None,
        selected_text: None,
        url: None,
        page_title: None,
        page_url: None,
        states: uia_states(element),
        hit_test: method,
        reliability: Reliability::High,
        limitation: None,
        secure,
        html_id: None,
        html_tag: None,
        html_class: class_name.filter(|_class| {
            framework
                .as_deref()
                .map(|item| item.eq_ignore_ascii_case("Chrome") || item.eq_ignore_ascii_case("Gecko"))
                .unwrap_or(false)
                || chromium_process(target_process_hint(pid))
        }),
        dom: None,
        window_bounds: None,
    };
    if let Some(aria) = aria_role {
        if target.html_tag.is_none() {
            target.html_tag = Some(aria);
        }
    }
    if chromium_process(target.process_name.as_deref()) {
        target.html_id = target.automation_id.clone();
    }
    supplement_from_legacy(element, &mut target);
    target.value = redact_value(&target, value.or(target.value.clone()));
    Ok(target)
}

fn target_process_hint(pid: Option<u32>) -> Option<&'static str> {
    let _ = pid;
    None
}

unsafe fn supplement_from_legacy(element: &IUIAutomationElement, target: &mut Target) {
    let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
        UIA_LegacyIAccessiblePatternId,
    ) else {
        return;
    };
    if target.name.is_none() {
        target.name = bstr_to_string(pattern.CurrentName().ok());
    }
    if target.description.is_none() {
        target.description = bstr_to_string(pattern.CurrentDescription().ok());
    }
    if target.value.is_none() && !target.secure {
        target.value = bstr_to_string(pattern.CurrentValue().ok());
    }
    if target.role.as_deref() == Some("custom") || target.role.as_deref() == Some("pane") {
        if let Ok(role) = pattern.CurrentRole() {
            let mapped = msaa_role_name(role as i32);
            if mapped != "unknown" {
                target.role = Some(mapped);
            }
        }
    }
    if let Ok(state) = pattern.CurrentState() {
        for item in msaa_states(state as i32) {
            if !target.states.iter().any(|existing| existing == &item) {
                target.states.push(item);
            }
        }
        if state & 0x2000_0000 != 0 {
            target.secure = true;
        }
    }
}

unsafe fn uia_value(element: &IUIAutomationElement) -> Option<String> {
    let pattern: IUIAutomationValuePattern = element
        .GetCurrentPatternAs(UIA_ValuePatternId)
        .ok()?;
    bstr_to_string(pattern.CurrentValue().ok())
}

unsafe fn tree_path(walker: &IUIAutomationTreeWalker, element: &IUIAutomationElement) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = element.clone();
    for _ in 0..40 {
        let role = control_type_name(current.CurrentControlType().unwrap_or_default().0);
        let name = bstr_to_string(current.CurrentName().ok()).unwrap_or_default();
        if name.is_empty() {
            path.push(role);
        } else {
            path.push(format!("{role}:{name}"));
        }
        match walker.GetParentElement(&current) {
            Ok(parent) => current = parent,
            Err(_) => break,
        }
    }
    path.reverse();
    path
}

unsafe fn window_title_from_element(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
) -> Option<String> {
    let mut current = element.clone();
    for _ in 0..40 {
        let role = current.CurrentControlType().ok()?.0;
        if role == 50032 {
            return bstr_to_string(current.CurrentName().ok());
        }
        current = walker.GetParentElement(&current).ok()?;
    }
    None
}

unsafe fn uia_states(element: &IUIAutomationElement) -> Vec<String> {
    let mut states = Vec::new();
    if element.CurrentIsEnabled().ok().map(|b| b.as_bool()).unwrap_or(false) {
        states.push("enabled".into());
    }
    if element
        .CurrentHasKeyboardFocus()
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(false)
    {
        states.push("focused".into());
    }
    if element
        .CurrentIsPassword()
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(false)
    {
        states.push("protected".into());
    }
    if element
        .CurrentIsOffscreen()
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(false)
    {
        states.push("offscreen".into());
    }
    states
}

fn is_recorder_target(target: &Target) -> bool {
    target.process_id == Some(std::process::id())
        || target.process_name.as_deref().is_some_and(|name| {
            let name = name.rsplit(['\\', '/']).next().unwrap_or(name);
            name.eq_ignore_ascii_case("uni-recorder") || name.eq_ignore_ascii_case("uni-recorder.exe")
        })
        || target
            .window_title
            .as_deref()
            .is_some_and(|title| title.starts_with("Uni-Recorder"))
}

unsafe fn target_below_overlay(point: Point) -> Option<Target> {
    let hwnd = window_below_overlay(point)?;
    wake_window_accessibility(hwnd);
    if let Ok(automation) = create_automation() {
        if let Ok(under) = automation.ElementFromHandle(hwnd) {
            if let Ok(mut target) = snapshot_uia(&automation, &under, HitTestMethod::UiAutomation) {
                if let Some(deeper) = deepest_child_at(&automation, &under, point) {
                    if let Ok(deeper_target) = snapshot_uia(&automation, &deeper, HitTestMethod::UiAutomation) {
                        target = deeper_target;
                    }
                }
                if !is_recorder_target(&target) {
                    return Some(target);
                }
            }
        }
    }
    msaa_from_window(hwnd, point).ok().filter(|target| !is_recorder_target(target))
}

unsafe fn msaa_at_point(point: Point) -> windows::core::Result<Target> {
    let mut hwnd = WindowFromPoint(POINT {
        x: point.x,
        y: point.y,
    });
    let mut pid = 0u32;
    if !hwnd.0.is_null() {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == std::process::id() {
        if let Some(below) = window_below_overlay(point) {
            hwnd = below;
        }
    }
    if !hwnd.0.is_null() {
        wake_window_accessibility(hwnd);
    }
    if let Ok(target) = msaa_from_window(hwnd, point) {
        return Ok(target);
    }
    let mut accessible = None;
    let mut child = VARIANT::default();
    AccessibleObjectFromPoint(
        POINT {
            x: point.x,
            y: point.y,
        },
        &mut accessible,
        &mut child,
    )?;
    let accessible = accessible.ok_or_else(|| windows::core::Error::from_win32())?;
    let (accessible, child) = deepen_msaa(accessible, child, point);
    snapshot_msaa(&accessible, &child, point)
}

unsafe fn msaa_from_window(hwnd: HWND, point: Point) -> windows::core::Result<Target> {
    if hwnd.0.is_null() {
        return Err(windows::core::Error::from_win32());
    }
    let accessible = accessible_from_window(hwnd)?;
    let child = VARIANT::from(CHILDID_SELF);
    let hit = accessible.accHitTest(point.x, point.y).unwrap_or(child);
    let (accessible, child) = resolve_msaa_hit(accessible, hit, point);
    let (accessible, child) = deepen_msaa(accessible, child, point);
    snapshot_msaa(&accessible, &child, point)
}

unsafe fn msaa_focused() -> windows::core::Result<Target> {
    let foreground = GetForegroundWindow();
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let hwnd = if GetGUIThreadInfo(0, &mut info).is_ok() && !info.hwndFocus.0.is_null() {
        info.hwndFocus
    } else {
        foreground
    };
    wake_window_accessibility(hwnd);
    let accessible = accessible_from_window(hwnd)?;
    let self_id = VARIANT::from(CHILDID_SELF);
    let focused = accessible.accFocus().unwrap_or(self_id);
    let point = Point { x: 0, y: 0 };
    snapshot_msaa(&accessible, &focused, point)
}

unsafe fn accessible_from_window(hwnd: HWND) -> windows::core::Result<IAccessible> {
    let mut raw: *mut core::ffi::c_void = core::ptr::null_mut();
    AccessibleObjectFromWindow(
        hwnd,
        OBJID_CLIENT.0 as u32,
        &IAccessible::IID,
        &mut raw,
    )?;
    if raw.is_null() {
        return Err(windows::core::Error::from_win32());
    }
    Ok(IAccessible::from_raw(raw))
}

unsafe fn wake_window_accessibility(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    let _ = accessible_from_window(hwnd);
    let mut class = [0u16; 256];
    let len = GetClassNameW(hwnd, &mut class);
    let _ = len;
}

unsafe fn resolve_msaa_hit(
    accessible: IAccessible,
    hit: VARIANT,
    point: Point,
) -> (IAccessible, VARIANT) {
    if let Ok(unk) = windows::core::IUnknown::try_from(&hit) {
        if let Ok(child) = unk.cast::<IAccessible>() {
            return (child, VARIANT::from(CHILDID_SELF));
        }
    }
    if let Some(id) = variant_i32(&hit) {
        if id != CHILDID_SELF {
            if let Ok(disp) = accessible.get_accChild(&VARIANT::from(id)) {
                if let Ok(child) = disp.cast::<IAccessible>() {
                    return (child, VARIANT::from(CHILDID_SELF));
                }
            }
            return (accessible, VARIANT::from(id));
        }
    }
    let _ = point;
    (accessible, VARIANT::from(CHILDID_SELF))
}

unsafe fn deepen_msaa(
    mut accessible: IAccessible,
    mut child: VARIANT,
    point: Point,
) -> (IAccessible, VARIANT) {
    for _ in 0..24 {
        let Ok(hit) = accessible.accHitTest(point.x, point.y) else {
            break;
        };
        let (next_acc, next_child) = resolve_msaa_hit(accessible.clone(), hit, point);
        let same_object = next_acc.as_raw() == accessible.as_raw()
            && variant_i32(&next_child) == variant_i32(&child);
        if same_object {
            break;
        }
        accessible = next_acc;
        child = next_child;
    }
    (accessible, child)
}

unsafe fn snapshot_msaa(
    accessible: &IAccessible,
    child: &VARIANT,
    point: Point,
) -> windows::core::Result<Target> {
    let name = accessible
        .get_accName(child)
        .ok()
        .map(|b| b.to_string())
        .filter(|s| !s.is_empty());
    let value = accessible
        .get_accValue(child)
        .ok()
        .map(|b| b.to_string())
        .filter(|s| !s.is_empty());
    let description = accessible
        .get_accDescription(child)
        .ok()
        .map(|b| b.to_string())
        .filter(|s| !s.is_empty());
    let role = accessible
        .get_accRole(child)
        .ok()
        .and_then(|v| variant_i32(&v))
        .map(msaa_role_name)
        .unwrap_or_else(|| "unknown".into());
    let state = accessible
        .get_accState(child)
        .ok()
        .and_then(|v| variant_i32(&v))
        .unwrap_or(0);
    let secure = state & 0x2000_0000 != 0 || role == "password text";
    let mut left = 0;
    let mut top = 0;
    let mut width = 0;
    let mut height = 0;
    let bounds = accessible
        .accLocation(&mut left, &mut top, &mut width, &mut height, child)
        .ok()
        .map(|_| Bounds {
            x: left,
            y: top,
            width,
            height,
        });
    let hwnd = if point.x != 0 || point.y != 0 {
        WindowFromPoint(POINT {
            x: point.x,
            y: point.y,
        })
    } else {
        GetForegroundWindow()
    };
    let (pid, title, process_name) = window_info(hwnd);
    let tree_path = msaa_path(accessible, child);
    let mut target = Target {
        application: process_name.clone(),
        process_id: pid,
        process_name,
        window_title: title,
        role: Some(role),
        name,
        description,
        role_description: None,
        automation_id: None,
        tree_path,
        bounds,
        value: None,
        selected_text: None,
        url: None,
        page_title: None,
        page_url: None,
        states: msaa_states(state),
        hit_test: HitTestMethod::Msaa,
        reliability: Reliability::Medium,
        limitation: Some("Identified with MSAA IAccessible".into()),
        secure,
        html_id: None,
        html_tag: None,
        html_class: None,
        dom: None,
        window_bounds: None,
    };
    apply_ia2(accessible, child, &mut target);
    target.value = redact_value(&target, value);
    Ok(target)
}

unsafe fn msaa_path(accessible: &IAccessible, child: &VARIANT) -> Vec<String> {
    let mut path = Vec::new();
    if let Ok(name) = accessible.get_accName(child) {
        let text = name.to_string();
        if !text.is_empty() {
            path.push(text);
        }
    }
    let mut current = accessible.clone();
    for _ in 0..24 {
        let parent = match current.accParent() {
            Ok(disp) => match disp.cast::<IAccessible>() {
                Ok(acc) => acc,
                Err(_) => break,
            },
            Err(_) => break,
        };
        let self_id = VARIANT::from(CHILDID_SELF);
        if let Ok(name) = parent.get_accName(&self_id) {
            let text = name.to_string();
            if !text.is_empty() {
                path.push(text);
            }
        }
        current = parent;
    }
    path.reverse();
    path
}

fn merge_uia_msaa(mut uia: Target, msaa: Target) -> Target {
    let prefer_msaa = more_specific(&msaa, &uia) && msaa_is_usable(&msaa);
    if prefer_msaa {
        let mut chosen = msaa;
        if chosen.name.is_none() {
            chosen.name = uia.name.clone();
        }
        if chosen.automation_id.is_none() {
            chosen.automation_id = uia.automation_id.clone();
        }
        if chosen.role_description.is_none() {
            chosen.role_description = uia.role_description.clone();
        }
        if chosen.process_id.is_none() {
            chosen.process_id = uia.process_id;
            chosen.process_name = uia.process_name.clone();
            chosen.application = uia.application.clone();
        }
        if chosen.window_title.is_none() {
            chosen.window_title = uia.window_title.clone();
        }
        if chosen.value.is_none() {
            chosen.value = uia.value.clone();
        }
        if chosen.description.is_none() {
            chosen.description = uia.description.clone();
        }
        chosen.secure = chosen.secure || uia.secure;
        chosen.hit_test = HitTestMethod::UiAutomationWithMsaa;
        chosen.reliability = Reliability::High;
        chosen.limitation = Some(
            "MSAA IAccessible identified a more specific control than UI Automation".into(),
        );
        copy_html(&mut chosen, &uia);
        return chosen;
    }
    if uia.name.is_none() {
        uia.name = msaa.name.clone();
    }
    if uia.description.is_none() {
        uia.description = msaa.description.clone();
    }
    if uia.value.is_none() {
        uia.value = msaa.value.clone();
    }
    if uia.bounds.is_none() {
        uia.bounds = msaa.bounds;
    }
    if uia.automation_id.is_none() {
        uia.automation_id = msaa.automation_id.clone();
    }
    if generic_role(uia.role.as_deref()) && !generic_role(msaa.role.as_deref()) {
        uia.role = msaa.role.clone();
    }
    for state in &msaa.states {
        if !uia.states.iter().any(|existing| existing == state) {
            uia.states.push(state.clone());
        }
    }
    uia.secure = uia.secure || msaa.secure;
    if uia.tree_path.len() < msaa.tree_path.len() {
        uia.tree_path = msaa.tree_path.clone();
    }
    copy_html(&mut uia, &msaa);
    if msaa_is_usable(&msaa) {
        uia.hit_test = HitTestMethod::UiAutomationWithMsaa;
        if uia.limitation.is_none() {
            uia.limitation = Some(
                "UI Automation identified the element; MSAA IAccessible supplied additional properties"
                    .into(),
            );
        }
    }
    uia
}

fn copy_html(target: &mut Target, other: &Target) {
    if target.html_id.is_none() {
        target.html_id = other.html_id.clone();
    }
    if target.html_tag.is_none() {
        target.html_tag = other.html_tag.clone();
    }
    if target.html_class.is_none() {
        target.html_class = other.html_class.clone();
    }
}

fn generic_role(role: Option<&str>) -> bool {
    matches!(
        role,
        Some("pane" | "window" | "custom" | "group" | "client" | "unknown") | None
    )
}

fn msaa_is_usable(target: &Target) -> bool {
    target
        .name
        .as_deref()
        .map(|name| !name.is_empty())
        .unwrap_or(false)
        || target.automation_id.is_some()
        || !generic_role(target.role.as_deref())
}

fn more_specific(candidate: &Target, current: &Target) -> bool {
    let candidate_score = specificity(candidate);
    let current_score = specificity(current);
    if candidate_score != current_score {
        return candidate_score > current_score;
    }
    match (candidate.bounds, current.bounds) {
        (Some(a), Some(b)) => a.area() > 0 && a.area() < b.area(),
        (Some(a), None) => a.area() > 0,
        _ => false,
    }
}

fn specificity(target: &Target) -> i32 {
    let mut score = 0;
    if target.name.as_deref().is_some_and(|name| !name.is_empty()) {
        score += 3;
    }
    if target.automation_id.as_deref().is_some_and(|id| !id.is_empty()) {
        score += 3;
    }
    if !generic_role(target.role.as_deref()) {
        score += 2;
    }
    if target.html_id.is_some() || target.html_tag.is_some() {
        score += 1;
    }
    score
}

fn window_fallback(point: Point) -> Target {
    unsafe {
        let hwnd = WindowFromPoint(POINT {
            x: point.x,
            y: point.y,
        });
        let (pid, title, process_name) = window_info(hwnd);
        let win_bounds = window_bounds_for_hwnd(hwnd);
        let mut target = Target::window_fallback(
            process_name.clone(),
            pid,
            process_name,
            title,
            None,
            "Neither UI Automation nor MSAA returned an element; recorded the window and coordinates",
        );
        target.window_bounds = win_bounds;
        target
    }
}

unsafe fn window_info(hwnd: HWND) -> (Option<u32>, Option<String>, Option<String>) {
    if hwnd.0.is_null() {
        return (None, None, None);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let mut buf = [0u16; 512];
    let len = GetWindowTextW(hwnd, &mut buf);
    let title = if len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    };
    let process_name = if pid != 0 {
        process_image_name(pid)
    } else {
        None
    };
    (if pid == 0 { None } else { Some(pid) }, title, process_name)
}

unsafe fn window_from_point_title() -> Option<String> {
    let mut pt = POINT::default();
    GetCursorPos(&mut pt).ok()?;
    let hwnd = WindowFromPoint(pt);
    window_info(hwnd).1
}

fn process_image_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .ok()?;
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        path.rsplit(['\\', '/']).next().map(|s| s.to_string())
    }
}

fn bstr_to_string(value: Option<BSTR>) -> Option<String> {
    value.and_then(|b| {
        let s = b.to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    })
}

fn rect_to_bounds(rect: RECT) -> Bounds {
    Bounds {
        x: rect.left,
        y: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}

fn variant_i32(value: &VARIANT) -> Option<i32> {
    i32::try_from(value).ok()
}

fn msaa_states(state: i32) -> Vec<String> {
    let mut out = Vec::new();
    if state & 0x2 != 0 {
        out.push("selected".into());
    }
    if state & 0x4 != 0 {
        out.push("focused".into());
    }
    if state & 0x1 == 0 {
        out.push("enabled".into());
    }
    if state & 0x10 != 0 {
        out.push("checked".into());
    }
    if state & 0x2000_0000 != 0 {
        out.push("protected".into());
    }
    out
}

fn control_type_name(id: i32) -> String {
    match id {
        50000 => "button",
        50001 => "calendar",
        50002 => "check box",
        50003 => "combo box",
        50004 => "edit",
        50005 => "hyperlink",
        50006 => "image",
        50007 => "list item",
        50008 => "list",
        50009 => "menu",
        50010 => "menu bar",
        50011 => "menu item",
        50012 => "progress bar",
        50013 => "radio button",
        50014 => "scroll bar",
        50015 => "slider",
        50016 => "spinner",
        50017 => "status bar",
        50018 => "tab",
        50019 => "tab item",
        50020 => "text",
        50021 => "tool bar",
        50022 => "tool tip",
        50023 => "tree",
        50024 => "tree item",
        50025 => "custom",
        50026 => "group",
        50027 => "thumb",
        50028 => "data grid",
        50029 => "data item",
        50030 => "document",
        50031 => "split button",
        50032 => "window",
        50033 => "pane",
        50034 => "header",
        50035 => "header item",
        50036 => "table",
        50037 => "title bar",
        50038 => "separator",
        _ => "custom",
    }
    .into()
}

fn msaa_role_name(role: i32) -> String {
    match role {
        0x01 => "title bar",
        0x02 => "menu bar",
        0x03 => "scroll bar",
        0x09 => "window",
        0x0A => "client",
        0x0B => "menu popup",
        0x0C => "menu item",
        0x0D => "tool tip",
        0x0E => "application",
        0x0F => "document",
        0x10 => "pane",
        0x12 => "dialog",
        0x14 => "grouping",
        0x15 => "separator",
        0x16 => "tool bar",
        0x17 => "status bar",
        0x18 => "table",
        0x1D => "cell",
        0x21 => "grouping",
        0x22 => "separator",
        0x23 => "tool bar",
        0x24 => "status bar",
        0x25 => "table",
        0x29 => "static text",
        0x2A => "static text",
        0x2B => "text",
        0x2C => "push button",
        0x2D => "check button",
        0x2E => "radio button",
        0x2F => "combo box",
        0x30 => "drop down",
        0x31 => "progress bar",
        0x33 => "list",
        0x34 => "list item",
        0x37 => "page tab",
        0x39 => "graphic",
        0x3C => "slider",
        0x3D => "spin button",
        0x21B => "password text",
        _ => "unknown",
    }
    .into()
}

fn chromium_process(name: Option<&str>) -> bool {
    let Some(name) = name else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    [
        "chrome",
        "chromium",
        "msedge",
        "brave",
        "opera",
        "vivaldi",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

unsafe fn enrich_html_from_point(point: Point, target: &mut Target) {
    if target.html_id.is_some() && target.html_tag.is_some() && target.html_class.is_some() {
        return;
    }
    let hwnd = WindowFromPoint(POINT {
        x: point.x,
        y: point.y,
    });
    if let Ok(accessible) = accessible_from_window(hwnd) {
        let child = VARIANT::from(CHILDID_SELF);
        let hit = accessible.accHitTest(point.x, point.y).unwrap_or(child);
        let (accessible, child) = resolve_msaa_hit(accessible, hit, point);
        apply_ia2(&accessible, &child, target);
        if target.html_id.is_some() && target.html_tag.is_some() && target.html_class.is_some() {
            return;
        }
    }
    let mut accessible = None;
    let mut child = VARIANT::default();
    if AccessibleObjectFromPoint(
        POINT {
            x: point.x,
            y: point.y,
        },
        &mut accessible,
        &mut child,
    )
    .is_err()
    {
        return;
    }
    let Some(accessible) = accessible else {
        return;
    };
    apply_ia2(&accessible, &child, target);
}

unsafe fn apply_ia2(accessible: &IAccessible, child: &VARIANT, target: &mut Target) {
    let object = if variant_i32(child).unwrap_or(0) == 0 {
        accessible.clone()
    } else {
        match accessible.get_accChild(child) {
            Ok(disp) => match disp.cast::<IAccessible>() {
                Ok(child_acc) => child_acc,
                Err(_) => accessible.clone(),
            },
            Err(_) => accessible.clone(),
        }
    };
    if target.automation_id.is_none() {
        target.automation_id = ia2_unique_id(&object).map(|id| id.to_string());
    }
    let Some(attrs) = ia2_attributes(&object) else {
        return;
    };
    if target.html_id.is_none() {
        target.html_id = attribute_value(&attrs, "id");
    }
    if target.html_tag.is_none() {
        target.html_tag = attribute_value(&attrs, "tag");
    }
    if target.html_class.is_none() {
        target.html_class = attribute_value(&attrs, "class");
    }
    if target.url.is_none() {
        target.url = attribute_value(&attrs, "href").or_else(|| attribute_value(&attrs, "url"));
    }
}

fn attribute_value(attrs: &str, key: &str) -> Option<String> {
    for part in attrs.split(';') {
        let part = part.trim();
        let Some((name, value)) = part.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case(key) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

unsafe fn ia2_unique_id(accessible: &IAccessible) -> Option<i32> {
    const IID_IACCESSIBLE2: GUID = GUID::from_u128(0xe89f726e_c4f4_4c19_bb19_b647d7fa8478);
    let mut raw: *mut core::ffi::c_void = core::ptr::null_mut();
    let unk: windows::core::IUnknown = accessible.cast().ok()?;
    if unk.query(&IID_IACCESSIBLE2, &mut raw).is_err() || raw.is_null() {
        return None;
    }
    let vtable = *(raw as *mut *mut usize);
    let unique_id: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut i32,
    ) -> windows::core::HRESULT = std::mem::transmute(*vtable.add(41));
    let mut id = 0i32;
    let hr = unique_id(raw, &mut id);
    let release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
        std::mem::transmute(*vtable.add(2));
    release(raw);
    if hr.is_err() {
        None
    } else {
        Some(id)
    }
}

unsafe fn ia2_attributes(accessible: &IAccessible) -> Option<String> {
    ia2_bstr(accessible, 45)
}

unsafe fn ia2_bstr(accessible: &IAccessible, slot: usize) -> Option<String> {
    const IID_IACCESSIBLE2: GUID = GUID::from_u128(0xe89f726e_c4f4_4c19_bb19_b647d7fa8478);
    let mut raw: *mut core::ffi::c_void = core::ptr::null_mut();
    let unk: windows::core::IUnknown = accessible.cast().ok()?;
    if unk.query(&IID_IACCESSIBLE2, &mut raw).is_err() || raw.is_null() {
        return None;
    }
    let vtable = *(raw as *mut *mut usize);
    let method: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut *mut u16,
    ) -> windows::core::HRESULT = std::mem::transmute(*vtable.add(slot));
    let mut bstr: *mut u16 = core::ptr::null_mut();
    let hr = method(raw, &mut bstr);
    let release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
        std::mem::transmute(*vtable.add(2));
    release(raw);
    if hr.is_err() || bstr.is_null() {
        return None;
    }
    let text = windows::core::BSTR::from_raw(bstr).to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}
