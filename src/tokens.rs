//! Light design tokens for the recorder UI.
//!
//! The values follow QSkin's shadcn light theme: white and near-white surfaces,
//! near-black text, light gray borders, and a 4-point spacing scale. Input
//! fields use the same state rule as QSkin's input background: the idle fill is
//! darker than the page, focus brightens the fill, and the focused border uses
//! the theme color. State priority is error, then focus, then hover, then normal.

use eframe::egui::Color32;

pub const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct ColorTokens {
    pub bg: Color32,
    pub bg_subtle: Color32,
    pub bg_elevated: Color32,
    pub bg_sunken: Color32,
    pub fg: Color32,
    pub fg_secondary: Color32,
    pub fg_muted: Color32,
    pub fg_disabled: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub brand: Color32,
    pub brand_hover: Color32,
    pub brand_active: Color32,
    pub brand_subtle: Color32,
    pub on_brand: Color32,
    pub success: Color32,
    pub danger: Color32,
    pub focus: Color32,
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct SpaceTokens {
    pub xxs: f32,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct RadiusTokens {
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct FontTokens {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

#[derive(Clone, Copy)]
pub struct SizeTokens {
    pub control_sm: f32,
    pub control_md: f32,
    pub control_lg: f32,
    pub focus_ring: f32,
    pub focus_offset: f32,
}

#[derive(Clone, Copy)]
pub struct MotionTokens {
    /// Short color transition, in seconds. QSkin uses 120 ms.
    pub fast: f32,
}

#[derive(Clone, Copy)]
pub struct Tokens {
    pub color: ColorTokens,
    pub space: SpaceTokens,
    pub radius: RadiusTokens,
    pub font: FontTokens,
    pub size: SizeTokens,
    pub motion: MotionTokens,
}

/// shadcn light tokens, zinc scale.
pub const LIGHT: Tokens = Tokens {
    color: ColorTokens {
        bg: rgb(0xFFFFFF),
        bg_subtle: rgb(0xFAFAFA),
        bg_elevated: rgb(0xFFFFFF),
        bg_sunken: rgb(0xF4F4F5),
        fg: rgb(0x09090B),
        fg_secondary: rgb(0x52525B),
        fg_muted: rgb(0x71717A),
        fg_disabled: rgb(0xA1A1AA),
        border: rgb(0xE4E4E7),
        border_strong: rgb(0xD4D4D8),
        brand: rgb(0x18181B),
        brand_hover: rgb(0x2E2E33),
        brand_active: rgb(0x27272A),
        brand_subtle: rgb(0xF4F4F5),
        on_brand: rgb(0xFAFAFA),
        success: rgb(0x16A34A),
        danger: rgb(0xEF4444),
        focus: rgb(0xA1A1AA),
    },
    space: SpaceTokens {
        xxs: 2.0,
        xs: 4.0,
        sm: 8.0,
        md: 12.0,
        lg: 16.0,
        xl: 24.0,
    },
    radius: RadiusTokens {
        sm: 4.0,
        md: 6.0,
        lg: 8.0,
        xl: 12.0,
    },
    font: FontTokens {
        xs: 12.0,
        sm: 14.0,
        md: 16.0,
        lg: 18.0,
        xl: 24.0,
    },
    size: SizeTokens {
        control_sm: 32.0,
        control_md: 36.0,
        control_lg: 40.0,
        focus_ring: 2.0,
        focus_offset: 2.0,
    },
    motion: MotionTokens { fast: 0.12 },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputState {
    Normal,
    Hover,
    Focus,
    Error,
}

impl InputState {
    /// QSkin priority: error > focus > hover > normal.
    pub fn resolve(error: bool, focused: bool, hovered: bool) -> Self {
        if error {
            Self::Error
        } else if focused {
            Self::Focus
        } else if hovered {
            Self::Hover
        } else {
            Self::Normal
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputChrome {
    pub fill: Color32,
    pub border: Color32,
    pub ring: bool,
}

pub fn input_chrome(state: InputState) -> InputChrome {
    let color = LIGHT.color;
    let fill = if state == InputState::Focus {
        color.bg
    } else {
        color.bg_sunken
    };
    let border = match state {
        InputState::Error => color.danger,
        InputState::Focus => color.brand,
        InputState::Hover => color.border_strong,
        InputState::Normal => color.border,
    };
    InputChrome {
        fill,
        border,
        ring: state == InputState::Focus,
    }
}

pub fn mix(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |a: u8, b: u8| -> u8 {
        (a as f32 + (b as f32 - a as f32) * t).round() as u8
    };
    Color32::from_rgba_unmultiplied(
        lerp(from.r(), to.r()),
        lerp(from.g(), to.g()),
        lerp(from.b(), to.b()),
        lerp(from.a(), to.a()),
    )
}

/// Move `current` toward `target` over the fast color transition.
pub fn approach(current: f32, target: f32, dt: f32) -> f32 {
    let duration = LIGHT.motion.fast.max(0.001);
    let step = (dt / duration).clamp(0.0, 1.0);
    current + (target - current) * step
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color32) -> f32 {
        0.2126 * color.r() as f32 + 0.7152 * color.g() as f32 + 0.0722 * color.b() as f32
    }

    #[test]
    fn idle_input_is_darker_than_the_page() {
        let idle = input_chrome(InputState::Normal);
        assert!(luminance(idle.fill) < luminance(LIGHT.color.bg));
        assert_eq!(idle.fill, LIGHT.color.bg_sunken);
        assert!(!idle.ring);
    }

    #[test]
    fn focused_input_brightens_and_uses_the_theme_border() {
        let idle = input_chrome(InputState::Normal);
        let focused = input_chrome(InputState::Focus);
        assert!(luminance(focused.fill) > luminance(idle.fill));
        assert_eq!(focused.fill, LIGHT.color.bg);
        assert_eq!(focused.border, LIGHT.color.brand);
        assert!(focused.ring);
    }

    #[test]
    fn input_state_priority_is_error_then_focus_then_hover() {
        assert_eq!(InputState::resolve(true, true, true), InputState::Error);
        assert_eq!(InputState::resolve(false, true, true), InputState::Focus);
        assert_eq!(InputState::resolve(false, false, true), InputState::Hover);
        assert_eq!(InputState::resolve(false, false, false), InputState::Normal);
        assert_eq!(input_chrome(InputState::Error).border, LIGHT.color.danger);
        assert_eq!(
            input_chrome(InputState::Hover).border,
            LIGHT.color.border_strong
        );
    }

    #[test]
    fn color_mix_reaches_both_ends() {
        assert_eq!(mix(LIGHT.color.bg_sunken, LIGHT.color.bg, 0.0), LIGHT.color.bg_sunken);
        assert_eq!(mix(LIGHT.color.bg_sunken, LIGHT.color.bg, 1.0), LIGHT.color.bg);
    }
}
