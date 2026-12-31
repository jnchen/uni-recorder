use crate::model::{Action, Step};

/// Merge consecutive typing steps that landed in the same field.
///
/// Typing is merged when:
/// - both steps are `Type`
/// - neither is redacted, or both are redacted
/// - the targets share the same identity key
/// - the later step has no note of its own (notes stay attached to the step
///   the user annotated)
pub fn merge_consecutive_typing(steps: Vec<Step>) -> Vec<Step> {
    let mut merged: Vec<Step> = Vec::with_capacity(steps.len());
    for step in steps {
        if let Some(last) = merged.last_mut() {
            if can_merge(last, &step) {
                if let (
                    Action::Type {
                        text: last_text,
                        redacted: last_redacted,
                    },
                    Action::Type { text, redacted },
                ) = (&mut last.action, &step.action)
                {
                    if *last_redacted && *redacted {
                        // Keep a single redacted typing step; never reconstruct secrets.
                    } else {
                        last_text.push_str(text);
                    }
                    last.timestamp = step.timestamp;
                    continue;
                }
            }
        }
        merged.push(step);
    }
    merged
}

fn can_merge(previous: &Step, next: &Step) -> bool {
    match (&previous.action, &next.action) {
        (
            Action::Type {
                redacted: prev_redacted,
                ..
            },
            Action::Type {
                redacted: next_redacted,
                ..
            },
        ) => {
            prev_redacted == next_redacted
                && previous.target.same_typing_field(&next.target)
                && next.note.is_none()
                && !next.marker
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HitTestMethod, Point, Reliability, Target};
    use chrono::Utc;
    use uuid::Uuid;

    fn target(name: &str) -> Target {
        Target {
            application: Some("Editor".into()),
            process_id: Some(42),
            process_name: Some("editor".into()),
            window_title: Some("Doc".into()),
            role: Some("entry".into()),
            name: Some(name.into()),
            description: None,
            role_description: None,
            automation_id: Some(name.into()),
            tree_path: vec!["frame:Doc".into(), format!("entry:{name}")],
            bounds: None,
            value: None,
            selected_text: None,
            url: None,
            page_title: None,
            page_url: None,
            states: vec![],
            hit_test: HitTestMethod::AtspiGetAccessibleAtPoint,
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

    fn typed(name: &str, text: &str) -> Step {
        Step {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            action: Action::Type {
                text: text.into(),
                redacted: false,
            },
            target: target(name),
            pointer: Some(Point { x: 1, y: 1 }),
            note: None,
            marker: false,
            screenshot: None,
            element_image: None,
        }
    }

    #[test]
    fn merges_consecutive_typing_in_same_field() {
        let steps = vec![typed("Search", "he"), typed("Search", "llo")];
        let merged = merge_consecutive_typing(steps);
        assert_eq!(merged.len(), 1);
        match &merged[0].action {
            Action::Type { text, redacted } => {
                assert_eq!(text, "hello");
                assert!(!redacted);
            }
            other => panic!("unexpected action {other:?}"),
        }
    }

    #[test]
    fn does_not_merge_across_fields() {
        let steps = vec![typed("Search", "ab"), typed("Replace", "cd")];
        let merged = merge_consecutive_typing(steps);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn does_not_merge_when_later_step_has_note() {
        let mut second = typed("Search", "lo");
        second.note = Some("the query".into());
        let merged = merge_consecutive_typing(vec![typed("Search", "hel"), second]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn click_breaks_typing_run() {
        let click = Step {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            action: Action::Click {
                button: crate::model::MouseButton::Left,
                count: 1,
            },
            target: target("Search"),
            pointer: None,
            note: None,
            marker: false,
            screenshot: None,
            element_image: None,
        };
        let merged = merge_consecutive_typing(vec![
            typed("Search", "a"),
            click,
            typed("Search", "b"),
        ]);
        assert_eq!(merged.len(), 3);
    }
}
