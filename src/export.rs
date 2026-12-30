use crate::merge::merge_consecutive_typing;
use crate::model::{Action, RecordingSession, Reliability, Step};
use anyhow::Context;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const AI_PROMPT_PREFIX: &str = "\
You are given a desktop operation log recorded from a user's real session. \
Generate an automation script or a deterministic procedure that reproduces these steps. \
Prefer element identity (application, window title, role, name/label, automation id, tree path, \
HTML id/tag/class, iframe frame chain, DOM selector, and archival absolute XPath) over screen coordinates. \
For a browser step, follow the frame chain from the top page through each iframe, then use the \
short selector inside the innermost frame. The absolute XPath is an archival copy of the same node or iframe. Use coordinates only when a step is marked less reliable or when the \
application exposed no accessibility tree. Do not invent credentials: password fields are redacted. \
If a step has a user note, treat that note as the intent of the step.";

#[derive(Debug, Serialize)]
struct ExportDocument<'a> {
    version: u32,
    prompt: &'static str,
    session: &'a RecordingSession,
}

/// Merge typing, then write JSON and a readable step list next to each other.
pub fn export_session(session: &RecordingSession, directory: &Path) -> anyhow::Result<ExportPaths> {
    fs::create_dir_all(directory)
        .with_context(|| format!("create export directory {}", directory.display()))?;
    let mut prepared = session.clone();
    prepared.steps = merge_consecutive_typing(prepared.steps);
    for step in &mut prepared.steps {
        crate::capture::copy_step_images(step, directory);
    }
    let stamp = prepared.started_at.format("%Y%m%d-%H%M%S");
    let json_path = directory.join(format!("uni-recorder-{stamp}.json"));
    let text_path = directory.join(format!("uni-recorder-{stamp}.txt"));
    fs::write(&json_path, render_json(&prepared)?)?;
    fs::write(&text_path, render_readable(&prepared))?;
    Ok(ExportPaths {
        json: json_path,
        readable: text_path,
    })
}

#[derive(Debug, Clone)]
pub struct ExportPaths {
    pub json: PathBuf,
    pub readable: PathBuf,
}

pub fn render_json(session: &RecordingSession) -> anyhow::Result<String> {
    let mut prepared = session.clone();
    prepared.steps = merge_consecutive_typing(prepared.steps);
    let doc = ExportDocument {
        version: 1,
        prompt: AI_PROMPT_PREFIX,
        session: &prepared,
    };
    Ok(serde_json::to_string_pretty(&doc)?)
}

pub fn render_readable(session: &RecordingSession) -> String {
    let mut prepared = session.clone();
    prepared.steps = merge_consecutive_typing(prepared.steps);
    let mut out = String::new();
    out.push_str(AI_PROMPT_PREFIX);
    out.push_str("\n\n");
    out.push_str(&format!(
        "Session {} on {} started {}\n",
        prepared.id, prepared.platform, prepared.started_at
    ));
    if let Some(ended) = prepared.ended_at {
        out.push_str(&format!("Ended {ended}\n"));
    }
    out.push('\n');
    if prepared.steps.is_empty() {
        out.push_str("(no steps recorded)\n");
        return out;
    }
    for (index, step) in prepared.steps.iter().enumerate() {
        out.push_str(&format_step(index + 1, step));
        out.push('\n');
    }
    out
}

fn format_step(index: usize, step: &Step) -> String {
    let mut line = format!("{index}. {}", describe_action(step));
    let target = &step.target;
    let mut details = Vec::new();
    if let Some(app) = &target.application {
        details.push(format!("app={app}"));
    }
    if let Some(proc_name) = &target.process_name {
        details.push(format!("process={proc_name}"));
    }
    if let Some(pid) = target.process_id {
        details.push(format!("pid={pid}"));
    }
    if let Some(title) = &target.window_title {
        details.push(format!("window={title:?}"));
    }
    if let Some(role) = &target.role {
        details.push(format!("role={role}"));
    }
    if let Some(role_description) = &target.role_description {
        details.push(format!("role_description={role_description:?}"));
    }
    if let Some(name) = &target.name {
        details.push(format!("name={name:?}"));
    }
    if let Some(url) = &target.url {
        details.push(format!("url={url}"));
    }
    if let Some(page_title) = &target.page_title {
        details.push(format!("page_title={page_title:?}"));
    }
    if let Some(page_url) = &target.page_url {
        details.push(format!("page_url={page_url}"));
    }
    if let Some(selected) = &target.selected_text {
        details.push(format!("selected_text={selected:?}"));
    }
    if let Some(id) = &target.automation_id {
        details.push(format!("automation_id={id}"));
    }
    if let Some(id) = &target.html_id {
        details.push(format!("html_id={id}"));
    }
    if let Some(tag) = &target.html_tag {
        details.push(format!("html_tag={tag}"));
    }
    if let Some(class) = &target.html_class {
        details.push(format!("html_class={class:?}"));
    }
    if let Some(dom) = &target.dom {
        details.push(format!(
            "dom_status={}",
            crate::browser::status_label(dom.status)
        ));
        if let Some(url) = &dom.page_url {
            details.push(format!("page_url={url}"));
        }
        if !dom.frame_chain.is_empty() {
            details.push(format!(
                "frame_chain={}",
                crate::browser::frame_chain_label(&dom.frame_chain)
            ));
        }
        if let Some(selector) = &dom.selector {
            details.push(format!("selector={selector}"));
        }
        if let Some(kind) = &dom.selector_kind {
            details.push(format!("selector_kind={kind}"));
        }
        if let Some(xpath) = &dom.xpath {
            details.push(format!("xpath={xpath}"));
        } else if dom.selector.is_some() || !dom.shadow_path.is_empty() || dom.xpath_limitation.is_some() {
            details.push("xpath=".into());
            if let Some(limit) = &dom.xpath_limitation {
                details.push(format!("xpath_limitation={limit}"));
            }
        }
        if !dom.shadow_path.is_empty() {
            details.push(format!("shadow_path={}", dom.shadow_path.join(" >> ")));
        }
        if let Some(limit) = &dom.limitation {
            details.push(format!("dom_limitation={limit}"));
        }
    }
    if !target.tree_path.is_empty() {
        details.push(format!("path={}", target.tree_path.join(" > ")));
    }
    if let Some(bounds) = target.bounds {
        details.push(format!(
            "bounds=({},{} {}x{})",
            bounds.x, bounds.y, bounds.width, bounds.height
        ));
    }
    if let Some(value) = &target.value {
        details.push(format!("value={value:?}"));
    }
    if let Some(point) = step.pointer {
        details.push(format!("pointer=({},{})", point.x, point.y));
    }
    details.push(format!("hit_test={:?}", target.hit_test));
    details.push(format!("reliability={:?}", target.reliability));
    if target.reliability == Reliability::Low {
        details.push("less_reliable=true".into());
    }
    if let Some(limit) = &target.limitation {
        details.push(format!("limitation={limit}"));
    }
    line.push_str("\n   ");
    line.push_str(&details.join("; "));
    if step.marker {
        line.push_str("\n   Marker: this element matters.");
    }
    if let Some(note) = &step.note {
        line.push_str(&format!("\n   Note: {note}"));
    }
    if let Some(path) = &step.screenshot {
        line.push_str(&format!("\n   Desktop image: {path}"));
    }
    if let Some(path) = &step.element_image {
        line.push_str(&format!("\n   Element image: {path}"));
    }
    line
}

fn describe_action(step: &Step) -> String {
    match &step.action {
        Action::Click { button, count } => {
            let verb = if *count >= 2 { "Double-click" } else { "Click" };
            format!("{verb} {button:?} {}", step.target.short_label())
        }
        Action::Type { text, redacted } => {
            if *redacted {
                format!(
                    "Type into {} [redacted password/secure field]",
                    step.target.short_label()
                )
            } else {
                format!("Type {text:?} into {}", step.target.short_label())
            }
        }
        Action::Key { key, modifiers } => {
            if modifiers.is_empty() {
                format!("Press {key} on {}", step.target.short_label())
            } else {
                format!(
                    "Press {}+{} on {}",
                    modifiers.join("+"),
                    key,
                    step.target.short_label()
                )
            }
        }
        Action::Shortcut { chord } => {
            format!("Press shortcut {chord} in {}", step.target.short_label())
        }
        Action::Scroll { delta_x, delta_y } => format!(
            "Scroll delta=({delta_x},{delta_y}) on {}",
            step.target.short_label()
        ),
        Action::Marker => format!("Mark {} as important", step.target.short_label()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HitTestMethod, MouseButton, Point, Target};
    use chrono::Utc;
    use uuid::Uuid;

    fn sample_session() -> RecordingSession {
        let target = Target {
            application: Some("Notes".into()),
            process_id: Some(7),
            process_name: Some("notes".into()),
            window_title: Some("Untitled".into()),
            role: Some("entry".into()),
            name: Some("Body".into()),
            description: None,
            role_description: None,
            automation_id: Some("body".into()),
            tree_path: vec!["frame:Untitled".into(), "entry:Body".into()],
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
        };
        let mut session = RecordingSession::new("test");
        session.steps.push(Step {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            action: Action::Type {
                text: "hel".into(),
                redacted: false,
            },
            target: target.clone(),
            pointer: Some(Point { x: 10, y: 20 }),
            note: None,
            marker: false,
            screenshot: None,
            element_image: None,
        });
        session.steps.push(Step {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            action: Action::Type {
                text: "lo".into(),
                redacted: false,
            },
            target: target.clone(),
            pointer: Some(Point { x: 10, y: 20 }),
            note: None,
            marker: false,
            screenshot: None,
            element_image: None,
        });
        session.steps.push(Step {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            action: Action::Click {
                button: MouseButton::Left,
                count: 1,
            },
            target,
            pointer: Some(Point { x: 10, y: 20 }),
            note: Some("save the draft".into()),
            marker: false,
            screenshot: None,
            element_image: None,
        });
        session.finish();
        session
    }

    #[test]
    fn readable_export_includes_prompt_and_merged_typing() {
        let text = render_readable(&sample_session());
        assert!(text.starts_with(AI_PROMPT_PREFIX));
        assert!(text.contains("Type \"hello\" into"));
        assert!(text.contains("Note: save the draft"));
        assert!(!text.contains("Type \"hel\""));
    }

    #[test]
    fn json_export_is_structured_and_merged() {
        let json = render_json(&sample_session()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["version"], 1);
        assert!(value["prompt"].as_str().unwrap().contains("automation script"));
        let steps = value["session"]["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0]["action"]["text"], "hello");
        assert_eq!(steps[0]["target"]["automation_id"], "body");
    }

    #[test]
    fn export_writes_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = export_session(&sample_session(), dir.path()).unwrap();
        assert!(paths.json.exists());
        assert!(paths.readable.exists());
        let readable = std::fs::read_to_string(paths.readable).unwrap();
        assert!(readable.contains("Prefer element identity"));
    }
}
