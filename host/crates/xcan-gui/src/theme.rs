//! Material Design 3 semantic color roles, shape scale, WCAG contrast helpers,
//! and synchronization onto `gpui_component::Theme`.
//!
//! All raw palette literals live exclusively in this module. View modules must
//! consume semantic roles from [`Md3Palette`] or [`Md3Tokens`] rather than
//! hardcoding hex colors.

use gpui::{App, Hsla, Pixels, Rgba, Window, px, rgb};
use gpui_component::{Theme, ThemeColor};

use crate::model::ThemeMode;

/// Material Design 3 shape scale tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeScale {
    pub none: Pixels,
    pub xs: Pixels,
    pub sm: Pixels,
    pub md: Pixels,
    pub lg: Pixels,
    pub full: Pixels,
}

pub const SHAPES: ShapeScale = ShapeScale {
    none: px(0.0),
    xs: px(4.0),
    sm: px(8.0),
    md: px(12.0),
    lg: px(16.0),
    full: px(9999.0),
};

/// Material Design 3 semantic color roles plus derived CAN analyzer roles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Md3Palette {
    // Surface hierarchy
    pub surface: Hsla,
    pub surface_container_lowest: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container_default: Hsla,
    pub surface_container_high: Hsla,
    pub surface_container_highest: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
    pub scrim: Hsla,

    // Primary
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_active: Hsla,
    pub primary_container: Hsla,
    pub on_primary_container: Hsla,

    // Secondary
    pub secondary: Hsla,
    pub on_secondary: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,

    // Tertiary
    pub tertiary: Hsla,
    pub on_tertiary: Hsla,
    pub tertiary_container: Hsla,
    pub on_tertiary_container: Hsla,

    // Error / Destructive
    pub error: Hsla,
    pub on_error: Hsla,
    pub error_hover: Hsla,
    pub error_active: Hsla,
    pub error_container: Hsla,
    pub on_error_container: Hsla,

    // Derived CAN domain semantic roles
    pub rx_container: Hsla,
    pub on_rx_container: Hsla,
    pub tx_container: Hsla,
    pub on_tx_container: Hsla,
    pub fd_container: Hsla,
    pub on_fd_container: Hsla,
    pub brs_container: Hsla,
    pub on_brs_container: Hsla,
    pub changed_byte_container: Hsla,
    pub on_changed_byte_container: Hsla,
    pub changed_byte_border: Hsla,
    pub warning_container: Hsla,
    pub on_warning_container: Hsla,
    pub warning_border: Hsla,
    pub success_container: Hsla,
    pub on_success_container: Hsla,
    pub recording: Hsla,
    pub on_recording: Hsla,
    pub recording_container: Hsla,
    pub on_recording_container: Hsla,
}

#[inline]
fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

#[inline]
fn scrim_rgba(hex: u32, alpha: f32) -> Hsla {
    let mut color: Rgba = rgb(hex);
    color.a = alpha;
    color.into()
}

impl Md3Palette {
    /// Resolve the complete Material Design 3 semantic palette for `mode`.
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
        }
    }

    /// Calm engineering Light palette seeded from Deep Teal-Slate.
    pub fn light() -> Self {
        Self {
            surface: c(0xF7_F9_FB),
            surface_container_lowest: c(0xFF_FF_FF),
            surface_container_low: c(0xF0_F4_F8),
            surface_container_default: c(0xE9_EF_F4),
            surface_container_high: c(0xE1_E8_EE),
            surface_container_highest: c(0xD8_E0_E8),
            on_surface: c(0x16_1C_22),
            on_surface_variant: c(0x41_4B_54),
            outline: c(0x6B_76_80),
            outline_variant: c(0xC2_CC_D6),
            scrim: scrim_rgba(0x0B_12_18, 0.45),

            primary: c(0x00_5F_73),
            on_primary: c(0xFF_FF_FF),
            primary_hover: c(0x00_4F_60),
            primary_active: c(0x00_42_50),
            primary_container: c(0xC4_EC_F5),
            on_primary_container: c(0x00_2B_35),

            secondary: c(0x46_5F_6A),
            on_secondary: c(0xFF_FF_FF),
            secondary_container: c(0xCC_E5_EF),
            on_secondary_container: c(0x10_27_30),

            tertiary: c(0x78_51_00),
            on_tertiary: c(0xFF_FF_FF),
            tertiary_container: c(0xFF_DF_9E),
            on_tertiary_container: c(0x28_18_00),

            error: c(0xBA_1A_1A),
            on_error: c(0xFF_FF_FF),
            error_hover: c(0x9E_14_14),
            error_active: c(0x83_0E_0E),
            error_container: c(0xFF_DA_D6),
            on_error_container: c(0x41_00_02),

            rx_container: c(0xD2_F2_DF),
            on_rx_container: c(0x08_3D_21),
            tx_container: c(0xD6_E6_FF),
            on_tx_container: c(0x0A_2D_59),
            fd_container: c(0xC9_EB_F5),
            on_fd_container: c(0x04_36_44),
            brs_container: c(0xEB_DC_FC),
            on_brs_container: c(0x34_17_5B),
            changed_byte_container: c(0xFF_E3_A3),
            on_changed_byte_container: c(0x36_22_00),
            changed_byte_border: c(0x87_5A_00),
            warning_container: c(0xFC_E6_B4),
            on_warning_container: c(0x3B_27_00),
            warning_border: c(0x89_5E_00),
            success_container: c(0xD4_F1_DE),
            on_success_container: c(0x0C_40_22),
            recording: c(0xC2_20_20),
            on_recording: c(0xFF_FF_FF),
            recording_container: c(0xFD_E0_DE),
            on_recording_container: c(0x55_08_08),
        }
    }

    /// Calm engineering Dark palette seeded from Deep Teal-Slate.
    pub fn dark() -> Self {
        Self {
            surface: c(0x0F_14_19),
            surface_container_lowest: c(0x0A_0E_12),
            surface_container_low: c(0x16_1C_22),
            surface_container_default: c(0x1C_23_2A),
            surface_container_high: c(0x24_2C_34),
            surface_container_highest: c(0x2E_38_42),
            on_surface: c(0xE3_E9_EE),
            on_surface_variant: c(0xB4_C0_CA),
            outline: c(0x85_92_9D),
            outline_variant: c(0x3A_45_4F),
            scrim: scrim_rgba(0x00_00_00, 0.62),

            primary: c(0x78_D4_E7),
            on_primary: c(0x00_33_3E),
            primary_hover: c(0x8F_DE_EE),
            primary_active: c(0x5E_C5_DA),
            primary_container: c(0x00_4C_5C),
            on_primary_container: c(0xC8_EE_F7),

            secondary: c(0xB0_CA_D5),
            on_secondary: c(0x18_32_3B),
            secondary_container: c(0x2D_47_52),
            on_secondary_container: c(0xD6_EE_F7),

            tertiary: c(0xF3_BD_52),
            on_tertiary: c(0x3D_27_00),
            tertiary_container: c(0x5A_3D_00),
            on_tertiary_container: c(0xFF_E4_AD),

            error: c(0xFF_B4_AB),
            on_error: c(0x69_00_05),
            error_hover: c(0xFF_C7_C0),
            error_active: c(0xF2_99_8F),
            error_container: c(0x8C_1D_18),
            on_error_container: c(0xFF_DA_D6),

            rx_container: c(0x12_43_28),
            on_rx_container: c(0xBC_F2_D1),
            tx_container: c(0x16_3B_6C),
            on_tx_container: c(0xCE_E2_FF),
            fd_container: c(0x10_44_54),
            on_fd_container: c(0xBF_EB_F8),
            brs_container: c(0x44_24_6E),
            on_brs_container: c(0xEA_D9_FF),
            changed_byte_container: c(0x5A_3D_00),
            on_changed_byte_container: c(0xFF_E8_B5),
            changed_byte_border: c(0xF3_BD_52),
            warning_container: c(0x52_37_00),
            on_warning_container: c(0xFF_E4_AE),
            warning_border: c(0xE8_B2_49),
            success_container: c(0x13_45_29),
            on_success_container: c(0xBF_F1_D2),
            recording: c(0xFF_8A_80),
            on_recording: c(0x4D_05_05),
            recording_container: c(0x6D_15_15),
            on_recording_container: c(0xFF_DA_D6),
        }
    }
}

/// Map the Material Design 3 semantic palette onto `gpui_component::ThemeColor`
/// so all `gpui-component` controls (`Input`, `Button`, `Switch`, `Checkbox`,
/// scrollbars, focus rings) stay visually unified with the MD3 theme.
pub fn apply_palette_to_theme_color(palette: &Md3Palette, colors: &mut ThemeColor) {
    colors.background = palette.surface;
    colors.foreground = palette.on_surface;
    colors.border = palette.outline_variant;
    colors.input = palette.outline;
    colors.ring = palette.primary;
    colors.caret = palette.primary;
    colors.selection = palette.primary_container;
    colors.overlay = palette.scrim;

    colors.muted = palette.surface_container_high;
    colors.muted_foreground = palette.on_surface_variant;

    colors.accent = palette.surface_container_highest;
    colors.accent_foreground = palette.on_surface;

    colors.popover = palette.surface_container_high;
    colors.popover_foreground = palette.on_surface;

    colors.primary = palette.primary;
    colors.primary_foreground = palette.on_primary;
    colors.primary_hover = palette.primary_hover;
    colors.primary_active = palette.primary_active;

    colors.secondary = palette.secondary_container;
    colors.secondary_foreground = palette.on_secondary_container;
    colors.secondary_hover = palette.surface_container_highest;
    colors.secondary_active = palette.primary_container;

    colors.danger = palette.error;
    colors.danger_foreground = palette.on_error;
    colors.danger_hover = palette.error_hover;
    colors.danger_active = palette.error_active;

    colors.warning = palette.warning_container;
    colors.warning_foreground = palette.on_warning_container;
    colors.warning_hover = palette.tertiary_container;
    colors.warning_active = palette.tertiary_container;

    colors.success = palette.success_container;
    colors.success_foreground = palette.on_success_container;
    colors.success_hover = palette.rx_container;
    colors.success_active = palette.rx_container;

    colors.info = palette.primary_container;
    colors.info_foreground = palette.on_primary_container;
    colors.info_hover = palette.secondary_container;
    colors.info_active = palette.secondary_container;

    colors.button = palette.surface_container_low;
    colors.button_foreground = palette.on_surface;
    colors.button_hover = palette.surface_container_high;
    colors.button_active = palette.surface_container_highest;

    colors.button_primary = palette.primary;
    colors.button_primary_foreground = palette.on_primary;
    colors.button_primary_hover = palette.primary_hover;
    colors.button_primary_active = palette.primary_active;

    colors.button_secondary = palette.secondary_container;
    colors.button_secondary_foreground = palette.on_secondary_container;
    colors.button_secondary_hover = palette.primary_container;
    colors.button_secondary_active = palette.surface_container_highest;

    colors.button_danger = palette.error;
    colors.button_danger_foreground = palette.on_error;
    colors.button_danger_hover = palette.error_hover;
    colors.button_danger_active = palette.error_active;

    colors.button_warning = palette.warning_container;
    colors.button_warning_foreground = palette.on_warning_container;
    colors.button_warning_hover = palette.tertiary_container;
    colors.button_warning_active = palette.tertiary_container;

    colors.button_info = palette.primary_container;
    colors.button_info_foreground = palette.on_primary_container;
    colors.button_info_hover = palette.secondary_container;
    colors.button_info_active = palette.secondary_container;

    colors.button_success = palette.success_container;
    colors.button_success_foreground = palette.on_success_container;
    colors.button_success_hover = palette.rx_container;
    colors.button_success_active = palette.rx_container;

    colors.sidebar = palette.surface_container_low;
    colors.sidebar_foreground = palette.on_surface;
    colors.sidebar_border = palette.outline_variant;
    colors.sidebar_accent = palette.secondary_container;
    colors.sidebar_accent_foreground = palette.on_secondary_container;
    colors.sidebar_primary = palette.primary;
    colors.sidebar_primary_foreground = palette.on_primary;

    colors.list = palette.surface;
    colors.list_even = palette.surface_container_lowest;
    colors.list_head = palette.surface_container_default;
    colors.list_hover = palette.surface_container_high;
    colors.list_active = palette.secondary_container;
    colors.list_active_border = palette.primary;

    colors.table = palette.surface;
    colors.table_even = palette.surface_container_lowest;
    colors.table_head = palette.surface_container_default;
    colors.table_head_foreground = palette.on_surface_variant;
    colors.table_hover = palette.surface_container_high;
    colors.table_active = palette.secondary_container;
    colors.table_active_border = palette.primary;
    colors.table_row_border = palette.outline_variant;

    colors.switch = palette.surface_container_highest;
    colors.switch_thumb = palette.surface_container_lowest;

    colors.group_box = palette.surface_container_low;
    colors.group_box_foreground = palette.on_surface;

    colors.title_bar = palette.surface_container_default;
    colors.title_bar_border = palette.outline_variant;
    colors.status_bar = palette.surface_container_default;
    colors.status_bar_border = palette.outline_variant;

    colors.scrollbar = palette.surface_container_low;
    colors.scrollbar_thumb = palette.outline_variant;
    colors.scrollbar_thumb_hover = palette.outline;
}

/// Apply `mode` to both `gpui_component::Theme` and its underlying Base theme.
pub fn sync_gpui_theme(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    let gpui_mode = match mode {
        ThemeMode::Light => gpui_component::ThemeMode::Light,
        ThemeMode::Dark => gpui_component::ThemeMode::Dark,
    };
    Theme::change(gpui_mode, window, cx);
    let palette = Md3Palette::for_mode(mode);
    Theme::update(cx, |theme| {
        apply_palette_to_theme_color(&palette, &mut theme.colors);
        theme.radius = SHAPES.sm;
        theme.radius_lg = SHAPES.lg;
        theme.shadow = false;
    });
}

/// Compute WCAG 2.1 relative luminance for an opaque `Hsla` color.
pub fn relative_luminance(color: Hsla) -> f64 {
    let rgba: Rgba = color.into();
    let linearize = |channel: f32| -> f64 {
        let c = f64::from(channel.clamp(0.0, 1.0));
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(rgba.r) + 0.7152 * linearize(rgba.g) + 0.0722 * linearize(rgba.b)
}

/// Compute WCAG 2.1 contrast ratio (`1.0..=21.0`) between two opaque colors.
pub fn contrast_ratio(fg: Hsla, bg: Hsla) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (lighter + 0.05) / (darker + 0.05)
}
