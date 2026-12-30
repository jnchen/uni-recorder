//! Live AT-SPI hit test. Skips when the accessibility bus is not available.

use uni_recorder::a11y;
use uni_recorder::model::{HitTestMethod, Point};

#[test]
fn atspi_status_or_skip() {
    let backend = a11y::platform_backend();
    let status = backend.status();
    eprintln!("a11y status: {status}");
    if status.contains("unavailable") {
        eprintln!("skipping live AT-SPI assertions");
        return;
    }
    assert!(
        status.contains("AT-SPI"),
        "Linux backend should talk to AT-SPI, got {status}"
    );
}

#[test]
fn hit_test_returns_element_identity_when_desktop_is_accessible() {
    let mut backend = a11y::platform_backend();
    if backend.status().contains("unavailable") {
        return;
    }
    let point = backend
        .pointer_position()
        .unwrap_or(Point { x: 40, y: 40 });
    let target = backend.element_at(point);
    eprintln!("{}", serde_json::to_string_pretty(&target).unwrap());
    assert!(
        matches!(
            target.hit_test,
            HitTestMethod::AtspiGetAccessibleAtPoint
                | HitTestMethod::AtspiExtentsWalk
                | HitTestMethod::WindowAndCoordinates
                | HitTestMethod::Unavailable
        ),
        "unexpected hit-test method {:?}",
        target.hit_test
    );
    if target.hit_test == HitTestMethod::AtspiGetAccessibleAtPoint
        || target.hit_test == HitTestMethod::AtspiExtentsWalk
    {
        assert!(
            target.role.is_some() || target.name.is_some() || !target.tree_path.is_empty(),
            "AT-SPI hit should expose element identity"
        );
    }
}
