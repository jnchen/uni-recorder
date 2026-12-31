use crate::model::Target;

const SECURE_ROLES: &[&str] = &[
    "password text",
    "password",
    "axsecuretextfield",
    "secure text field",
    "edit:password",
];

/// True when the element is a password or otherwise protected field.
pub fn is_secure_target(target: &Target) -> bool {
    if target.secure {
        return true;
    }
    if target
        .states
        .iter()
        .any(|s| matches_ignore_case(s, "protected") || matches_ignore_case(s, "password"))
    {
        return true;
    }
    if let Some(role) = &target.role {
        let lower = role.to_ascii_lowercase();
        if SECURE_ROLES.iter().any(|r| lower.contains(r)) {
            return true;
        }
    }
    if let Some(name) = &target.name {
        let lower = name.to_ascii_lowercase();
        if lower.contains("password") || lower.contains("passwd") || lower.contains("密码") {
            return true;
        }
    }
    false
}

/// Replace secret text with a placeholder. Never returns the original secret.
pub fn redact_typed_text(target: &Target, text: &str) -> (String, bool) {
    if is_secure_target(target) {
        (String::new(), true)
    } else {
        (text.to_string(), false)
    }
}

/// Strip a value that came from a secure field.
pub fn redact_value(target: &Target, value: Option<String>) -> Option<String> {
    if is_secure_target(target) {
        None
    } else {
        value.filter(|v| !v.is_empty())
    }
}

fn matches_ignore_case(value: &str, expected: &str) -> bool {
    value.eq_ignore_ascii_case(expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HitTestMethod, Reliability};

    fn field(role: &str, name: &str, secure: bool) -> Target {
        Target {
            application: Some("app".into()),
            process_id: Some(1),
            process_name: Some("app".into()),
            window_title: Some("Login".into()),
            role: Some(role.into()),
            name: Some(name.into()),
            description: None,
            role_description: None,
            automation_id: None,
            tree_path: vec![],
            bounds: None,
            value: Some("hunter2".into()),
            selected_text: None,
            url: None,
            page_title: None,
            page_url: None,
            states: vec![],
            hit_test: HitTestMethod::AtspiGetAccessibleAtPoint,
            reliability: Reliability::High,
            limitation: None,
            secure,
            html_id: None,
            html_tag: None,
            html_class: None,
            dom: None,
        window_bounds: None,
        }
    }

    #[test]
    fn password_role_is_redacted() {
        let target = field("password text", "Password", false);
        let (text, redacted) = redact_typed_text(&target, "secret");
        assert!(redacted);
        assert!(text.is_empty());
        assert_eq!(redact_value(&target, target.value.clone()), None);
    }

    #[test]
    fn ordinary_field_keeps_text() {
        let target = field("entry", "Search", false);
        let (text, redacted) = redact_typed_text(&target, "hello");
        assert!(!redacted);
        assert_eq!(text, "hello");
    }
}
