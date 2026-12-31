use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Screen-space point in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// Screen-space rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Bounds {
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.x
            && point.y >= self.y
            && point.x < self.x + self.width
            && point.y < self.y + self.height
    }

    pub fn area(&self) -> i64 {
        i64::from(self.width.max(0)) * i64::from(self.height.max(0))
    }
}

/// How the target element was identified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HitTestMethod {
    UiAutomation,
    Msaa,
    UiAutomationWithMsaa,
    MacosAccessibility,
    AtspiGetAccessibleAtPoint,
    AtspiExtentsWalk,
    WindowAndCoordinates,
    Unavailable,
}

/// How trustworthy the element identity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reliability {
    High,
    Medium,
    Low,
}

/// Identity of the UI element an action was bound to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub application: Option<String>,
    pub process_id: Option<u32>,
    pub process_name: Option<String>,
    pub window_title: Option<String>,
    pub role: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    /// Localized role text, when the platform exposes one separately from `role`.
    #[serde(default)]
    pub role_description: Option<String>,
    pub automation_id: Option<String>,
    pub tree_path: Vec<String>,
    pub bounds: Option<Bounds>,
    pub value: Option<String>,
    /// Selected text inside the element, when the platform exposes a selection.
    #[serde(default)]
    pub selected_text: Option<String>,
    /// Link or document URL associated with the element, when the platform exposes one.
    #[serde(default)]
    pub url: Option<String>,
    /// Page title from the document that owns the element, when available.
    #[serde(default)]
    pub page_title: Option<String>,
    /// Page URL from the document that owns the element, when available.
    #[serde(default)]
    pub page_url: Option<String>,
    pub states: Vec<String>,
    pub hit_test: HitTestMethod,
    pub reliability: Reliability,
    pub limitation: Option<String>,
    pub secure: bool,
    /// HTML id from the accessibility API, when the browser exposes one.
    #[serde(default)]
    pub html_id: Option<String>,
    /// HTML tag from the accessibility API, when the browser exposes one.
    #[serde(default)]
    pub html_tag: Option<String>,
    /// HTML class attribute from the accessibility API, when the browser exposes one.
    #[serde(default)]
    pub html_class: Option<String>,
    /// DOM selector and frame chain from the Chromium extension, when it answered.
    #[serde(default)]
    pub dom: Option<DomIdentity>,
    /// Screen bounds of the top-level window under the pointer, when the
    /// platform can tell. Used only to keep the hover highlight inside the
    /// visible window; not recorded.
    #[serde(skip)]
    pub window_bounds: Option<Bounds>,
}

/// Whether a DOM lookup produced a selector that can be replayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomStatus {
    Resolved,
    Partial,
    Unavailable,
}

/// One step in the path from the top page to the frame that owns the element.
/// The first hop is the top document and has no iframe selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameHop {
    pub url: Option<String>,
    pub origin: Option<String>,
    /// Selector of the iframe element in the parent document. Empty for the top page.
    pub iframe_selector: Option<String>,
    /// Full absolute XPath of that iframe, kept for archival. Empty when it cannot be built.
    #[serde(default)]
    pub iframe_xpath: Option<String>,
    #[serde(default)]
    pub iframe_xpath_limitation: Option<String>,
    pub iframe_html_id: Option<String>,
    pub cross_origin: bool,
    pub status: DomStatus,
    pub limitation: Option<String>,
}

/// Reload-stable DOM identity for an element inside a Chromium page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomIdentity {
    pub status: DomStatus,
    pub page_url: Option<String>,
    pub frame_chain: Vec<FrameHop>,
    /// Selector scoped to the innermost frame, and to the innermost open shadow root when `shadow_path` is set.
    pub selector: Option<String>,
    pub selector_kind: Option<String>,
    /// Full absolute XPath of the target, kept for archival. The short selector stays preferred.
    #[serde(default)]
    pub xpath: Option<String>,
    #[serde(default)]
    pub xpath_limitation: Option<String>,
    /// Open shadow hosts from the document down to the root that contains the element.
    #[serde(default)]
    pub shadow_path: Vec<String>,
    pub html_id: Option<String>,
    pub html_tag: Option<String>,
    pub html_class: Option<String>,
    pub limitation: Option<String>,
    /// Element rectangle in physical screen pixels, from the extension hit test.
    #[serde(default)]
    pub bounds: Option<Bounds>,
}

impl DomIdentity {
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            status: DomStatus::Unavailable,
            page_url: None,
            frame_chain: Vec::new(),
            selector: None,
            selector_kind: None,
            xpath: None,
            xpath_limitation: None,
            shadow_path: Vec::new(),
            html_id: None,
            html_tag: None,
            html_class: None,
            limitation: Some(reason.into()),
            bounds: None,
        }
    }
}

impl Target {
    pub fn unavailable(reason: impl Into<String>, point: Option<Point>) -> Self {
        let limitation = reason.into();
        Self {
            application: None,
            process_id: None,
            process_name: None,
            window_title: None,
            role: None,
            name: None,
            description: None,
            role_description: None,
            automation_id: None,
            tree_path: Vec::new(),
            bounds: point.map(|p| Bounds {
                x: p.x,
                y: p.y,
                width: 0,
                height: 0,
            }),
            value: None,
            selected_text: None,
            url: None,
            page_title: None,
            page_url: None,
            states: Vec::new(),
            hit_test: HitTestMethod::Unavailable,
            reliability: Reliability::Low,
            limitation: Some(limitation),
            secure: false,
            html_id: None,
            html_tag: None,
            html_class: None,
            dom: None,
            window_bounds: None,
        }
    }

    pub fn window_fallback(
        application: Option<String>,
        process_id: Option<u32>,
        process_name: Option<String>,
        window_title: Option<String>,
        bounds: Option<Bounds>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            application,
            process_id,
            process_name,
            window_title,
            role: Some("window".into()),
            name: None,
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
            hit_test: HitTestMethod::WindowAndCoordinates,
            reliability: Reliability::Low,
            limitation: Some(reason.into()),
            secure: false,
            html_id: None,
            html_tag: None,
            html_class: None,
            dom: None,
            window_bounds: None,
        }
    }

    /// Stable identity used to decide whether two actions landed on the same field.
    pub fn identity_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.process_id.unwrap_or(0),
            self.automation_id.as_deref().unwrap_or(""),
            self.role.as_deref().unwrap_or(""),
            self.name.as_deref().unwrap_or(""),
            self.window_title.as_deref().unwrap_or(""),
            self.tree_path.join("/"),
            if self.automation_id.is_some() || !self.tree_path.is_empty() {
                String::new()
            } else {
                self.bounds
                    .map(|b| format!("{},{},{},{}", b.x, b.y, b.width, b.height))
                    .unwrap_or_default()
            },
            self.dom
                .as_ref()
                .and_then(|dom| dom.selector.clone())
                .unwrap_or_default(),
            self.html_id.as_deref().unwrap_or("")
        )
    }

    /// Whether two typing targets are the same field.
    ///
    /// The exact identity key changes while typing when the plugin later fills a
    /// selector on only some steps, or when the accessible name follows the value.
    pub fn same_typing_field(&self, other: &Self) -> bool {
        if self.identity_key() == other.identity_key() {
            return true;
        }
        if let (Some(a), Some(b)) = (self.process_id, other.process_id) {
            if a != b {
                return false;
            }
        }
        if let (Some(a), Some(b)) = (nonempty(self.window_title.as_deref()), nonempty(other.window_title.as_deref())) {
            if a != b {
                return false;
            }
        }
        let auto_a = nonempty(self.automation_id.as_deref());
        let auto_b = nonempty(other.automation_id.as_deref());
        if let (Some(a), Some(b)) = (auto_a, auto_b) {
            return a == b;
        }
        let sel_a = self.dom.as_ref().and_then(|dom| nonempty(dom.selector.as_deref()));
        let sel_b = other.dom.as_ref().and_then(|dom| nonempty(dom.selector.as_deref()));
        if let (Some(a), Some(b)) = (sel_a, sel_b) {
            return a == b;
        }
        if let (Some(a), Some(b)) = (self.bounds, other.bounds) {
            if !bounds_overlap(a, b) {
                return false;
            }
            return same_text_role(self.role.as_deref(), other.role.as_deref());
        }
        let name_a = nonempty(self.name.as_deref());
        let name_b = nonempty(other.name.as_deref());
        if let (Some(a), Some(b)) = (name_a, name_b) {
            if a != b {
                return false;
            }
        }
        same_text_role(self.role.as_deref(), other.role.as_deref())
            && (sel_a.is_some() || sel_b.is_some() || auto_a.is_some() || auto_b.is_some() || name_a == name_b)
    }

    pub fn short_label(&self) -> String {
        let role = self.role.as_deref().unwrap_or("element");
        let name = self
            .name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.automation_id.as_deref())
            .unwrap_or("");
        if name.is_empty() {
            role.to_string()
        } else {
            format!("{role} \"{name}\"")
        }
    }
}

/// Mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Other(u16),
}

/// Recorded user action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Click {
        button: MouseButton,
        count: u8,
    },
    Type {
        text: String,
        redacted: bool,
    },
    Key {
        key: String,
        modifiers: Vec<String>,
    },
    Shortcut {
        chord: String,
    },
    Scroll {
        delta_x: i32,
        delta_y: i32,
    },
    Marker,
}

/// One recorded step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub action: Action,
    pub target: Target,
    pub pointer: Option<Point>,
    pub note: Option<String>,
    pub marker: bool,
    /// Full desktop image with the target element outlined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
    /// Crop of the target element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_image: Option<String>,
}

impl Step {
    pub fn new(action: Action, target: Target, pointer: Option<Point>) -> Self {
        Self {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            action,
            target,
            pointer,
            note: None,
            marker: false,
            screenshot: None,
            element_image: None,
        }
    }

    pub fn summary(&self) -> String {
        match &self.action {
            Action::Click { button, count } => {
                let kind = if *count >= 2 { "Double-click" } else { "Click" };
                format!("{kind} {button:?} on {}", self.target.short_label())
            }
            Action::Type { text, redacted } => {
                if *redacted {
                    format!("Type [redacted] into {}", self.target.short_label())
                } else {
                    format!("Type {:?} into {}", text, self.target.short_label())
                }
            }
            Action::Key { key, modifiers } => {
                if modifiers.is_empty() {
                    format!("Press {key} on {}", self.target.short_label())
                } else {
                    format!(
                        "Press {}+{key} on {}",
                        modifiers.join("+"),
                        self.target.short_label()
                    )
                }
            }
            Action::Shortcut { chord } => {
                format!("Shortcut {chord} in {}", self.target.short_label())
            }
            Action::Scroll { delta_x, delta_y } => format!(
                "Scroll ({delta_x}, {delta_y}) on {}",
                self.target.short_label()
            ),
            Action::Marker => format!("Marker on {}", self.target.short_label()),
        }
    }
}

/// A finished or in-progress recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordingSession {
    pub id: Uuid,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub platform: String,
    pub steps: Vec<Step>,
}

impl RecordingSession {
    pub fn new(platform: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            started_at: Utc::now(),
            ended_at: None,
            platform: platform.into(),
            steps: Vec::new(),
        }
    }

    pub fn finish(&mut self) {
        self.ended_at = Some(Utc::now());
    }

    pub fn delete_step(&mut self, index: usize) -> bool {
        if index < self.steps.len() {
            self.steps.remove(index);
            true
        } else {
            false
        }
    }

    pub fn move_step(&mut self, from: usize, to: usize) -> bool {
        if from >= self.steps.len() || to >= self.steps.len() || from == to {
            return false;
        }
        let step = self.steps.remove(from);
        self.steps.insert(to, step);
        true
    }

    pub fn set_note(&mut self, index: usize, note: Option<String>) -> bool {
        if let Some(step) = self.steps.get_mut(index) {
            step.note = note.filter(|s| !s.trim().is_empty());
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_prefers_automation_id_over_bounds() {
        let mut a = Target::unavailable("x", Some(Point { x: 1, y: 2 }));
        a.process_id = Some(9);
        a.automation_id = Some("save".into());
        a.role = Some("button".into());
        a.bounds = Some(Bounds {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        });
        let mut b = a.clone();
        b.bounds = Some(Bounds {
            x: 50,
            y: 50,
            width: 10,
            height: 10,
        });
        assert_eq!(a.identity_key(), b.identity_key());
    }
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|item| !item.is_empty())
}

fn same_text_role(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) if a == b => true,
        (Some(a), Some(b)) => text_role(a) && text_role(b),
        _ => true,
    }
}

fn text_role(role: &str) -> bool {
    matches!(
        role,
        "edit" | "entry" | "text" | "document" | "document web" | "document frame" | "combo box" | "password text"
    )
}

fn bounds_overlap(a: Bounds, b: Bounds) -> bool {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    if right <= left || bottom <= top {
        return false;
    }
    let overlap = (right - left) as i64 * (bottom - top) as i64;
    let area_a = (a.width.max(1) as i64) * (a.height.max(1) as i64);
    let area_b = (b.width.max(1) as i64) * (b.height.max(1) as i64);
    overlap * 2 >= area_a.min(area_b)
}
