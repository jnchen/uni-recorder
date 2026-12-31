use uni_recorder::export::{render_json, render_readable, AI_PROMPT_PREFIX};
use uni_recorder::merge::merge_consecutive_typing;
use uni_recorder::model::{
    Action, HitTestMethod, MouseButton, Point, RecordingSession, Reliability, Step, Target,
};
use chrono::Utc;
use uuid::Uuid;

fn target(name: &str) -> Target {
    Target {
        application: Some("Demo".into()),
        process_id: Some(11),
        process_name: Some("demo".into()),
        window_title: Some("Demo window".into()),
        role: Some("entry".into()),
        name: Some(name.into()),
        description: None,
        role_description: None,
        automation_id: Some(name.to_ascii_lowercase()),
        tree_path: vec!["frame:Demo window".into(), format!("entry:{name}")],
        bounds: None,
        value: None,
        selected_text: None,
        url: None,
        page_title: None,
        page_url: None,
        states: vec![],
        hit_test: HitTestMethod::UiAutomation,
        reliability: Reliability::High,
        limitation: None,
        secure: false,
        html_id: None,
        html_tag: None,
        html_class: None,
        dom: None,
        window_bounds: None,
    }
}

fn type_step(name: &str, text: &str) -> Step {
    Step {
        id: Uuid::new_v4(),
        timestamp: Utc::now(),
        action: Action::Type {
            text: text.into(),
            redacted: false,
        },
        target: target(name),
        pointer: Some(Point { x: 8, y: 9 }),
        note: None,
        screenshot: None,
        element_image: None,
        marker: false,
    }
}

#[test]
fn consecutive_typing_in_one_field_becomes_one_step() {
    let merged = merge_consecutive_typing(vec![
        type_step("Query", "desk"),
        type_step("Query", "top"),
        type_step("Query", " recorder"),
    ]);
    assert_eq!(merged.len(), 1);
    match &merged[0].action {
        Action::Type { text, .. } => assert_eq!(text, "desktop recorder"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn export_contains_prompt_element_identity_and_merged_text() {
    let mut session = RecordingSession::new("test");
    session.steps = vec![
        type_step("Query", "save"),
        type_step("Query", " now"),
        Step {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            action: Action::Click {
                button: MouseButton::Left,
                count: 1,
            },
            target: target("Save"),
            pointer: Some(Point { x: 40, y: 50 }),
            note: Some("this matters".into()),
            screenshot: None,
            element_image: None,
            marker: true,
        },
    ];
    session.finish();

    let readable = render_readable(&session);
    assert!(readable.starts_with(AI_PROMPT_PREFIX));
    assert!(readable.contains("Type \"save now\" into"));
    assert!(readable.contains("automation_id=save"));
    assert!(readable.contains("Note: this matters"));

    let mut browser = target("Pay");
    browser.html_id = Some("pay".into());
    browser.html_tag = Some("button".into());
    browser.html_class = Some("primary".into());
    browser.dom = Some(uni_recorder::model::DomIdentity {
        status: uni_recorder::model::DomStatus::Resolved,
        page_url: Some("https://shop.example/".into()),
        frame_chain: vec![
            uni_recorder::model::FrameHop {
                url: Some("https://shop.example/".into()),
                origin: Some("https://shop.example".into()),
                iframe_selector: None,
                iframe_xpath: None,
                iframe_xpath_limitation: None,
                iframe_html_id: None,
                cross_origin: false,
                status: uni_recorder::model::DomStatus::Resolved,
                limitation: None,
            },
            uni_recorder::model::FrameHop {
                url: Some("https://pay.example/checkout".into()),
                origin: Some("https://pay.example".into()),
                iframe_selector: Some("#checkout".into()),
                iframe_xpath: Some("/html[1]/body[1]/iframe[1]".into()),
                iframe_xpath_limitation: None,
                iframe_html_id: Some("checkout".into()),
                cross_origin: true,
                status: uni_recorder::model::DomStatus::Resolved,
                limitation: None,
            },
        ],
        selector: Some("[data-testid=\"pay-button\"]".into()),
        selector_kind: Some("css".into()),
        xpath: Some("/html[1]/body[1]/button[1]".into()),
        xpath_limitation: None,
        shadow_path: vec![],
        html_id: Some("pay".into()),
        html_tag: Some("button".into()),
        html_class: Some("primary".into()),
        limitation: None,
        bounds: None,
    });
    let mut browser_session = RecordingSession::new("test");
    browser_session.steps.push(Step {
        id: Uuid::new_v4(),
        timestamp: Utc::now(),
        action: Action::Click {
            button: MouseButton::Left,
            count: 1,
        },
        target: browser,
        pointer: Some(Point { x: 4, y: 5 }),
        note: None,
        screenshot: None,
        element_image: None,
        marker: false,
    });
    let browser_text = render_readable(&browser_session);
    assert!(browser_text.contains("frame_chain=top > iframe #checkout xpath=/html[1]/body[1]/iframe[1]"));
    assert!(browser_text.contains("selector=[data-testid=\"pay-button\"]"));
    assert!(browser_text.contains("xpath=/html[1]/body[1]/button[1]"));
    assert!(browser_text.contains("html_id=pay"));
    let browser_json = render_json(&browser_session).unwrap();
    assert!(browser_json.contains("https://pay.example/checkout"));
    assert!(browser_json.contains("pay-button"));
    assert!(browser_json.contains("/html[1]/body[1]/iframe[1]"));
    assert!(browser_json.contains("/html[1]/body[1]/button[1]"));

    let json = render_json(&session).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["session"]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(value["session"]["steps"][0]["action"]["text"], "save now");
    assert_eq!(
        value["session"]["steps"][1]["target"]["name"],
        "Save"
    );
}
