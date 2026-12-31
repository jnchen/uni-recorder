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


pub const AI_PROMPT_PREFIX_ZH: &str = "\
下面是一份从用户真实操作中记录的桌面操作日志。\
请生成能够复现这些步骤的自动化脚本或确定性流程。\
优先使用元素身份（应用、窗口标题、角色、名称或标签、automation id、树路径、\
HTML id/tag/class、iframe 框架链、DOM 选择器，以及留档用的绝对 XPath），不要优先使用屏幕坐标。\
对于浏览器步骤，从顶层页面沿框架链进入每一层 iframe，再在最内层框架中使用短选择器。\
绝对 XPath 是同一节点或 iframe 的留档副本。只有当步骤被标为可靠性较低，或应用没有暴露无障碍树时，才使用坐标。\
不要编造凭据：密码字段已经脱敏。\
如果某一步有用户备注，把该备注当作这一步的意图。";

#[derive(Debug, Serialize)]
struct ExportDocument<'a> {
    version: u32,
    prompt: &'static str,
    session: &'a RecordingSession,
}

/// Merge typing, then write JSON and a readable step list next to each other.
pub fn export_session(
    session: &RecordingSession,
    directory: &Path,
    chinese: bool,
) -> anyhow::Result<ExportPaths> {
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
    fs::write(&json_path, render_json_lang(&prepared, chinese)?)?;
    fs::write(&text_path, render_readable_lang(&prepared, chinese))?;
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
    render_json_lang(session, false)
}

pub fn render_json_lang(session: &RecordingSession, chinese: bool) -> anyhow::Result<String> {
    let mut prepared = session.clone();
    prepared.steps = merge_consecutive_typing(prepared.steps);
    let doc = ExportDocument {
        version: 1,
        prompt: if chinese { AI_PROMPT_PREFIX_ZH } else { AI_PROMPT_PREFIX },
        session: &prepared,
    };
    Ok(serde_json::to_string_pretty(&doc)?)
}

pub fn render_readable(session: &RecordingSession) -> String {
    render_readable_lang(session, false)
}

pub fn render_readable_lang(session: &RecordingSession, chinese: bool) -> String {
    let mut prepared = session.clone();
    prepared.steps = merge_consecutive_typing(prepared.steps);
    let mut out = String::new();
    out.push_str(if chinese { AI_PROMPT_PREFIX_ZH } else { AI_PROMPT_PREFIX });
    out.push_str("\n\n");
    if chinese {
        out.push_str(&format!(
            "会话 {}，系统 {}，开始于 {}\n",
            prepared.id, prepared.platform, prepared.started_at
        ));
    } else {
        out.push_str(&format!(
            "Session {} on {} started {}\n",
            prepared.id, prepared.platform, prepared.started_at
        ));
    }
    if let Some(ended) = prepared.ended_at {
        if chinese {
            out.push_str(&format!("结束于 {ended}\n"));
        } else {
            out.push_str(&format!("Ended {ended}\n"));
        }
    }
    out.push('\n');
    if prepared.steps.is_empty() {
        out.push_str(if chinese { "（没有记录到步骤）\n" } else { "(no steps recorded)\n" });
        return out;
    }
    for (index, step) in prepared.steps.iter().enumerate() {
        out.push_str(&format_step(index + 1, step, chinese));
        out.push('\n');
    }
    out
}

fn format_step(index: usize, step: &Step, chinese: bool) -> String {
    let mut line = format!("{index}. {}", describe_action(step, chinese));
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
        line.push_str(if chinese {
            "\n   标记：这个元素需要关注。"
        } else {
            "\n   Marker: this element matters."
        });
    }
    if let Some(note) = &step.note {
        if chinese {
            line.push_str(&format!("\n   备注：{note}"));
        } else {
            line.push_str(&format!("\n   Note: {note}"));
        }
    }
    if let Some(path) = &step.screenshot {
        if chinese {
            line.push_str(&format!("\n   桌面截图：{path}"));
        } else {
            line.push_str(&format!("\n   Desktop image: {path}"));
        }
    }
    if let Some(path) = &step.element_image {
        if chinese {
            line.push_str(&format!("\n   元素截图：{path}"));
        } else {
            line.push_str(&format!("\n   Element image: {path}"));
        }
    }
    line
}


fn describe_action_zh(step: &Step) -> String {
    let label = label_zh(&step.target);
    match &step.action {
        Action::Click { button, count } => {
            let verb = if *count >= 2 { "双击" } else { "单击" };
            format!("在 {label} 上{verb}{}", button_zh(*button))
        }
        Action::Type { text, redacted } => {
            if *redacted {
                format!("在 {label} 中输入 [已隐藏]")
            } else {
                format!("在 {label} 中输入 {text:?}")
            }
        }
        Action::Key { key, modifiers } => {
            if modifiers.is_empty() {
                format!("在 {label} 上按下 {}", key_zh(key))
            } else {
                let mods = modifiers.iter().map(|item| key_zh(item)).collect::<Vec<_>>().join("+");
                format!("在 {label} 上按下 {mods}+{}", key_zh(key))
            }
        }
        Action::Shortcut { chord } => {
            let chord = chord.split('+').map(key_zh).collect::<Vec<_>>().join("+");
            format!("在 {label} 中使用快捷键 {chord}")
        }
        Action::Scroll { delta_x, delta_y } => {
            format!("在 {label} 上滚动 ({delta_x}, {delta_y})")
        }
        Action::Marker => format!("标记 {label}"),
    }
}

fn label_zh(target: &crate::model::Target) -> String {
    let role = role_zh(target.role.as_deref().unwrap_or("element"));
    let name = target
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            target
                .automation_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
        });
    match name {
        Some(name) => format!("{role} \"{name}\""),
        None => role.to_string(),
    }
}

fn button_zh(button: crate::model::MouseButton) -> &'static str {
    match button {
        crate::model::MouseButton::Left => "左键",
        crate::model::MouseButton::Right => "右键",
        crate::model::MouseButton::Middle => "中键",
        crate::model::MouseButton::Other(_) => "其他键",
    }
}

fn key_zh(key: &str) -> String {
    match key {
        "Return" | "Enter" | "KP_Enter" => "回车".into(),
        "BackSpace" | "Backspace" => "退格".into(),
        "space" | "Space" => "空格".into(),
        "Delete" => "删除".into(),
        "Left" => "左方向键".into(),
        "Right" => "右方向键".into(),
        "Up" => "上方向键".into(),
        "Down" => "下方向键".into(),
        other => other.to_string(),
    }
}

fn role_zh(role: &str) -> &'static str {
    match role {
        "edit" | "entry" | "password text" => "输入框",
        "document" | "document web" | "document frame" | "web area" | "rootwebarea" => "网页",
        "button" | "push button" | "split button" => "按钮",
        "window" => "窗口",
        "pane" | "client" => "窗格",
        "hyperlink" | "link" => "链接",
        "check box" | "check button" => "复选框",
        "radio button" => "单选按钮",
        "combo box" | "drop down" => "下拉框",
        "list" => "列表",
        "list item" => "列表项",
        "menu" | "menu popup" => "菜单",
        "menu bar" => "菜单栏",
        "menu item" => "菜单项",
        "tab" | "page tab" => "标签页",
        "tab item" => "标签",
        "image" | "graphic" => "图片",
        "tree" => "树",
        "tree item" => "树节点",
        "table" | "data grid" => "表格",
        "cell" | "data item" => "单元格",
        "slider" => "滑块",
        "scroll bar" => "滚动条",
        "spinner" | "spin button" => "微调框",
        "tool bar" => "工具栏",
        "status bar" => "状态栏",
        "title bar" => "标题栏",
        "dialog" => "对话框",
        "group" | "grouping" => "分组",
        "separator" => "分隔线",
        "tool tip" => "提示",
        "header" => "表头",
        "header item" => "表头项",
        "text" | "static" | "static text" | "label" | "paragraph" | "heading" | "caption" => "文本",
        "custom" | "element" | "unknown" => "组件",
        _ => "组件",
    }
}

fn describe_action(step: &Step, chinese: bool) -> String {
    if chinese {
        return describe_action_zh(step);
    }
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
        window_bounds: None,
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
        let paths = export_session(&sample_session(), dir.path(), false).unwrap();
        assert!(paths.json.exists());
        assert!(paths.readable.exists());
        let readable = std::fs::read_to_string(paths.readable).unwrap();
        assert!(readable.contains("Prefer element identity"));
    }
}
