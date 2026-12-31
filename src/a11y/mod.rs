use crate::model::{Point, Target};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Platform accessibility backend.
pub trait AccessibilityBackend: Send {
    /// Identify the deepest accessible element at a screen point.
    fn element_at(&mut self, point: Point) -> Target;

    /// Lightweight element lookup used for live hover highlighting.
    /// Defaults to `element_at`; platforms with expensive full snapshots
    /// override this to avoid stalling the hover loop.
    fn hover_element_at(&mut self, point: Point) -> Target {
        self.element_at(point)
    }

    /// Identify the currently focused element, if the platform exposes one.
    fn focused_element(&mut self) -> Option<Target>;

    /// Current pointer position in screen coordinates, if available.
    fn pointer_position(&mut self) -> Option<Point>;

    /// Human-readable backend status for the UI and README-facing diagnostics.
    fn status(&self) -> String;
}

pub fn platform_backend() -> Box<dyn AccessibilityBackend> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxAccessibility::new())
    }
    #[cfg(windows)]
    {
        Box::new(windows::WindowsAccessibility::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacosAccessibility::new())
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        Box::new(UnsupportedAccessibility)
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
struct UnsupportedAccessibility;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
impl AccessibilityBackend for UnsupportedAccessibility {
    fn element_at(&mut self, point: Point) -> Target {
        Target::unavailable("accessibility is not implemented on this OS", Some(point))
    }
    fn focused_element(&mut self) -> Option<Target> {
        None
    }
    fn pointer_position(&mut self) -> Option<Point> {
        None
    }
    fn status(&self) -> String {
        "unsupported operating system".into()
    }
}

/// Probe helper used by the CLI and tests.
pub fn hit_test(point: Point) -> Target {
    platform_backend().element_at(point)
}
