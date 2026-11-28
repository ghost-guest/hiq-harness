//! App theme: a GPUI [`Global`] with a selectable palette.
//!
//! Colors are semantic roles (backgrounds, text, borders, transcript
//! surfaces) rather than raw steps, so every paint site reads from one
//! place. A [`ThemeId`] names a palette; [`AppearancePrefs`] chooses which
//! light and which dark palette to use, and optionally follows the system
//! appearance. Every palette — the Orbit family, Flexoki and the near-black
//! Operational pair — belongs to one design system: they differ in colour,
//! never in geometry. The UI face is Zed's bundled IBM Plex Sans
//! (`.ZedSans`); code surfaces use Zed's Lilex (`.ZedMono`).

use std::path::PathBuf;
use std::sync::RwLock;

use gpui::{hsla, point, px, rgb, App, BoxShadow, Global, Hsla, Pixels, SharedString};
use serde_json::Value;

use crate::highlight::TokenClass;

pub(crate) mod appearance;
pub use appearance::*;

/// Zed's design tokens (spacing, type, icons, buttons, elevation, motion),
/// resolved through this theme.
pub mod tokens;

/// Dark or light appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// One of the selectable Orbit palettes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeId {
    Orbit,
    OrbitLight,
    OrbitPaper,
    OrbitContrast,
    OrbitDarker,
    /// Graphite canvas, cool ink, and an electric-blue accent. Formerly
    /// `OrbitMinimal`; renamed so "minimal" names the interface, never a hue.
    OrbitCobalt,
    /// The blue redesign that briefly held the `Orbit` name: charcoal canvas,
    /// neutral surfaces, restrained blue accent, accent-filled primary buttons.
    OrbitAzure,
    /// The one ported editor theme that stays: warm paper ink on a near-black
    /// ground, with a light counterpart.
    Flexoki,
    FlexokiLight,
    /// Light counterpart to [`Self::OrbitAzure`].
    OrbitAzureLight,
    /// Restrained Operational Minimalism, dark: near-black canvas, neutral
    /// charcoal layers, lime interaction accent.
    Operational,
    /// Restrained Operational Minimalism, light: warm off-white canvas, white
    /// panels, olive interaction accent.
    OperationalLight,
    /// Near-black neutral palette with a lavender accent.
    OrbitOnyx,
}

impl ThemeId {
    /// Every palette the app ships, dark first, in the order the settings
    /// gallery paints them. There is one catalog for the one design system,
    /// so palette invariants cover every shipped color set.
    pub const ALL: [ThemeId; 13] = [
        Self::Orbit,
        Self::OrbitDarker,
        Self::OrbitCobalt,
        Self::OrbitAzure,
        Self::Flexoki,
        Self::OrbitOnyx,
        Self::Operational,
        Self::OrbitLight,
        Self::OrbitAzureLight,
        Self::OrbitPaper,
        Self::OrbitContrast,
        Self::FlexokiLight,
        Self::OperationalLight,
    ];

    /// Persisted key; also accepts legacy theme names (mapped to Orbit).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Orbit => "orbit",
            Self::OrbitLight => "orbit-light",
            Self::OrbitPaper => "orbit-paper",
            Self::OrbitContrast => "orbit-contrast",
            Self::OrbitDarker => "orbit-darker",
            Self::OrbitCobalt => "orbit-cobalt",
            Self::OrbitAzure => "orbit-azure",
            Self::Flexoki => "flexoki",
            Self::FlexokiLight => "flexoki-light",
            Self::OrbitAzureLight => "orbit-azure-light",
            Self::Operational => "operational",
            Self::OperationalLight => "operational-light",
            Self::OrbitOnyx => "orbit-onyx",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            // Current keys, plus legacy dark theme names → Orbit.
            "orbit"
            | "dark"
            | "one-dark"
            | "zedokai"
            | "zedokai-darker"
            | "zedokai-filter-octagon"
            | "zedokai-darker-filter-octagon"
            | "zedokai-filter-spectrum"
            | "zedokai-darker-filter-spectrum" => Some(Self::Orbit),
            // Current key, plus the legacy generic light aliases → Orbit Light.
            "orbit-light" | "light" => Some(Self::OrbitLight),
            "orbit-paper" => Some(Self::OrbitPaper),
            "orbit-contrast" | "orbit-high-contrast" => Some(Self::OrbitContrast),
            "orbit-darker" => Some(Self::OrbitDarker),
            // Graphite-and-blue dark. `orbit-minimal` is the pre-rename key,
            // and the rest name the palette's origin; all three still load.
            "orbit-cobalt" | "orbit-minimal" | "codex" | "codex-dark" => Some(Self::OrbitCobalt),
            "orbit-azure" | "azure" => Some(Self::OrbitAzure),
            "orbit-azure-light" | "azure-light" => Some(Self::OrbitAzureLight),
            // Retired editor themes. Their saved keys still load: dark ones
            // land on Orbit, light ones on Orbit Light.
            "vague"
            | "batsignal-dark"
            | "batsignal"
            | "ashwood"
            | "obsidian-dark"
            | "obsidian"
            | "matte-black"
            | "matte-black-theme"
            | "adwaita-pastel-dark"
            | "adwaita-pastel"
            | "ashen"
            | "discord-dark"
            | "dark-discord"
            | "discord"
            | "catppuccin"
            | "catppuccin-mocha"
            | "catppuccin-dark"
            | "dracula"
            | "dracula-dark"
            | "gruvbox"
            | "gruvbox-dark"
            | "nord"
            | "nord-dark"
            | "tokyo-night"
            | "tokyonight"
            | "tokyo-night-storm"
            | "one-dark-pro"
            | "onedarkpro"
            | "one-dark-pro-max"
            | "onedarkpromax"
            | "odpm"
            | "monokai"
            | "solarized-dark"
            | "solarized"
            | "ayu-dark"
            | "ayu"
            | "kanagawa"
            | "kanagawa-wave"
            | "aura"
            | "aura-dark"
            | "carbonfox"
            | "carbonfox-dark"
            | "fields-of-the-shire"
            | "fields-of-the-shire-dark"
            | "jetbrains"
            | "jetbrains-dark"
            | "mono"
            | "mono-plus"
            | "night-owl"
            | "nightowl"
            | "night-owl-dark"
            | "open-chamber"
            | "openchamber"
            | "vesper"
            | "vitesse" => Some(Self::Orbit),
            "catppuccin-latte" | "catppuccin-light" | "latte" | "solarized-light" | "one-light"
            | "one-light-pro" | "nord-light" | "nord-snow-storm" | "gruvbox-light"
            | "tokyo-night-light" | "tokyonight-light" | "tokyo-night-day" | "ayu-light" => {
                Some(Self::OrbitLight)
            }
            "orbit-onyx" | "linear" => Some(Self::OrbitOnyx),
            "flexoki" | "flexoki-dark" => Some(Self::Flexoki),
            "flexoki-light" => Some(Self::FlexokiLight),
            "operational" | "operational-dark" | "operational-minimalism" => {
                Some(Self::Operational)
            }
            "operational-light" | "operational-minimalism-light" => Some(Self::OperationalLight),
            _ => None,
        }
    }

    /// Human label for the settings dropdown.
    pub fn label(self) -> &'static str {
        match self {
            Self::Orbit => "HIQ",
            Self::OrbitLight => "Orbit Light",
            Self::OrbitPaper => "Orbit Paper",
            Self::OrbitContrast => "Orbit Contrast",
            Self::OrbitDarker => "Orbit Darker",
            Self::OrbitCobalt => "Orbit Cobalt",
            Self::OrbitAzure => "Orbit Azure",
            Self::Flexoki => "Flexoki",
            Self::FlexokiLight => "Flexoki Light",
            Self::OrbitAzureLight => "Orbit Azure Light",
            Self::Operational => "Operational",
            Self::OperationalLight => "Operational Light",
            Self::OrbitOnyx => "Orbit Onyx",
        }
    }

    pub fn appearance(self) -> ThemeMode {
        match self {
            Self::OrbitLight
            | Self::OrbitAzureLight
            | Self::OrbitPaper
            | Self::OrbitContrast
            | Self::FlexokiLight
            | Self::OperationalLight => ThemeMode::Light,
            Self::Orbit
            | Self::OrbitAzure
            | Self::OrbitDarker
            | Self::OrbitCobalt
            | Self::Flexoki
            | Self::OrbitOnyx
            | Self::Operational => ThemeMode::Dark,
        }
    }
}

/// How the wallpaper affects the surfaces painted above it. `OPAQUE` keeps
/// every palette exactly as it was before wallpaper existed; the wallpaper
/// module replaces it with computed alphas once a processed image is ready.
///
/// The values live on [`Theme`] so paint sites that only receive a theme (the
/// elevation helpers, transcript cards, settings boards) can make the same
/// decision as the window renderer without threading an `App` through.
/// How far a frosted pane spreads the image behind it, in logical points.
/// Twelve points is the strength a menu or a popover needs to read as glass at
/// arm's length without turning the wallpaper into a flat wash.
pub const GLASS_BLUR: f32 = 12.;

/// How far a floating layer (menu, popover, tooltip, toast, modal) frosts the
/// workbench behind it when no wallpaper is set, in logical points. The
/// backdrop is the app's own text, not a photograph, and twelve points still
/// leaves letterforms legible through the glass; twenty-four turns them into
/// colour.
pub const FLOATING_GLASS_BLUR: f32 = 24.;

/// The floor for a floating layer's own fill alpha over that frost. Each
/// palette's actual tint is the lowest alpha at or above this at which its
/// text keeps the card targets over both a black and a white backdrop
/// ([`Theme::floating_glass_alpha`]), so a palette whose ink allows it shows
/// more of the blurred workbench and one whose ink does not stays readable.
pub const FLOATING_GLASS_MIN_ALPHA: f32 = 0.55;

/// WCAG targets a frosted floating layer keeps for its text, whatever is
/// behind it: the same body / secondary targets wallpaper cards use.
const FLOATING_GLASS_PRIMARY_CONTRAST: f32 = 4.5;
const FLOATING_GLASS_SECONDARY_CONTRAST: f32 = 4.5;
const FLOATING_GLASS_MUTED_CONTRAST: f32 = 4.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceTreatment {
    /// A processed wallpaper is behind the UI.
    pub active: bool,
    /// The image spans the whole window, so the sidebar is translucent too.
    pub full_window: bool,
    /// Requested image-layer opacity, 0..=1.
    pub image_opacity: f32,
    /// Legacy overlay alpha; always zero for wallpaper treatments.
    pub dim: f32,
    /// Effective alpha for cards, menus, and dialogs.
    pub card_alpha: f32,
    /// Effective alpha for the sidebar/main-column surfaces.
    pub panel_alpha: f32,
    /// Panes frost the image behind them instead of showing it sharp through
    /// their fill. False wherever the renderer has no backdrop pass, so a
    /// surface never asks for a blur that cannot be painted.
    pub glass: bool,
    /// The page's own appearance, composited once: its fill over the dimmed
    /// picture's average. Opaque, so an edge fade that has to hide content can
    /// land on the page instead of on the bare palette canvas behind it.
    /// `None` means the palette canvas is the page (no wallpaper).
    pub page: Option<Hsla>,
    /// Scoped by [`Theme::for_floating`]: the content of a floating layer
    /// that frosts the workbench with no wallpaper behind it (dark palettes).
    /// Only the control washes read it; every fill and edge keeps its rule.
    pub floating: bool,
    /// The "picture" is the desktop: the window is see-through and the OS
    /// compositor frosts what is behind it (macOS vibrancy, Windows
    /// Acrylic). The root paints no opaque canvas, so panes sit on that frost.
    pub desktop: bool,
}

impl SurfaceTreatment {
    /// The pre-wallpaper treatment: every surface is the palette's own
    /// opaque colour.
    pub const OPAQUE: Self = Self {
        active: false,
        full_window: false,
        image_opacity: 1.0,
        dim: 0.0,
        card_alpha: 1.0,
        panel_alpha: 1.0,
        glass: false,
        page: None,
        floating: false,
        desktop: false,
    };
}

impl Default for SurfaceTreatment {
    fn default() -> Self {
        Self::OPAQUE
    }
}

/// Semantic palette. Copy so list closures and hover styles can capture it
/// without a lifetime.
///
/// The first group is the canonical design-system surface: one semantic role
/// per meaning, resolved from the active [`ThemeId`] and [`ThemeMode`]. Paint
/// sites should read these names rather than raw color values. The remaining
/// fields are specialized roles (code washes, syntax, selection washes) that
/// do not belong to the general surface ramp.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub theme_id: ThemeId,
    pub mode: ThemeMode,
    /// UI customization (General settings): language + font sizes.
    pub ui: UiPrefs,
    /// Wallpaper-derived surface treatment. Opaque unless a wallpaper is
    /// active and its processed image is ready.
    pub wallpaper: SurfaceTreatment,

    // ── Surfaces ────────────────────────────────────────────────────────
    /// Root window and workspace canvas.
    pub background: Hsla,
    /// Primary panel surface: sidebars, panes, composer.
    pub surface: Hsla,
    /// Nested/secondary containers and subtle wells.
    pub surface_secondary: Hsla,
    /// Raised cards, chips, menus, popovers, modals.
    pub surface_elevated: Hsla,
    /// Pointer-hover feedback.
    pub surface_hover: Hsla,
    /// Pressed/open/highlighted feedback.
    pub surface_active: Hsla,
    /// Hairline between regions.
    pub border: Hsla,
    /// Quiet separator inside a surface.
    pub border_subtle: Hsla,

    // ── Text ─────────────────────────────────────────────────────────────
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_disabled: Hsla,

    // ── Accent ───────────────────────────────────────────────────────────
    /// The palette's identity hue: primary fills, selection washes, focus,
    /// tints, and accent-colored text derive from it.
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_pressed: Hsla,
    /// Foreground on an accent or error fill.
    pub accent_fg: Hsla,
    /// Accent-colored text/icons on canvas or panel surfaces.
    pub accent_text: Hsla,
    /// Selected navigation/list row wash.
    ///
    /// A step on the palette's **neutral** surface ramp, between hover and active,
    /// never an accent-tinted wash: an opened session or a highlighted list row
    /// reads as *raised*, not as *colored*. The accent stays the selection
    /// **ink** ([`Self::accent_text`], [`Self::focus_ring`]), which is what
    /// keeps "selected" legible as a place rather than a hue.
    pub surface_selected: Hsla,
    /// Text selection and find-match wash (terminal, editor, transcript).
    /// A tinted wash is correct here — it is text highlight, not a surface.
    pub selection: Hsla,
    /// Foreground on [`Self::surface_selected`] and [`Self::selection`].
    pub selection_fg: Hsla,
    /// Keyboard focus indicator.
    pub focus_ring: Hsla,

    // ── Primary action ───────────────────────────────────────────────────
    /// Fill of a primary action button (send, commit, Save, Update). A palette
    /// may key it to its accent or to a neutral step, so an existing identity
    /// keeps its primary buttons while the accent stays the selection/text hue.
    pub action: Hsla,
    pub action_hover: Hsla,
    pub action_pressed: Hsla,
    /// Foreground on [`Self::action`].
    pub action_fg: Hsla,

    // ── Status ───────────────────────────────────────────────────────────
    pub success: Hsla,
    pub warning: Hsla,
    pub error: Hsla,
    pub error_hover: Hsla,
    /// Foreground on a solid error fill.
    pub error_fg: Hsla,
    pub info: Hsla,

    // ── Specialized surfaces and roles ───────────────────────────────────
    /// Knob of a toggle switch. Kept light in both modes so it reads on the
    /// accent (on) and the elevated track (off).
    pub toggle_knob: Hsla,
    /// Translucent hover wash over content rows.
    pub overlay: Hsla,
    /// Stronger translucent hover/selection wash.
    pub overlay_strong: Hsla,
    /// Ink-derived strong hairline for floating surfaces.
    pub border_strong: Hsla,
    pub assistant_text: Hsla,
    pub code_bg: Hsla,
    pub code_text: Hsla,
    /// Syntax token colors (transcript code blocks + the review diff). A
    /// palette sets these explicitly so a ported editor theme keeps its own
    /// syntax identity instead of borrowing the UI's semantic roles.
    pub syn_string: Hsla,
    pub syn_number: Hsla,
    pub syn_function: Hsla,
    pub syn_type: Hsla,
    pub syn_comment: Hsla,
    pub syn_literal: Hsla,
    pub syn_meta: Hsla,
    pub syn_operator: Hsla,
    /// Inline-code chip wash. The wash is the accent at low alpha; the
    /// glyphs ride the body ink, so code stays distinct from links.
    pub inline_code_bg: Hsla,
    pub shadow_contact: Hsla,
}

impl Global for Theme {}

/// Interface language for the workbench chrome. Re-exported from
/// [`crate::i18n`] so every persisted pref reads as a locale id while the
/// `Language` name stays stable for the settings surface.
pub use crate::i18n::AppLanguage as Language;

/// How motion is decided: by the operating system, suppressed outright, or
/// always allowed.
///
/// `DESIGN.md` §Motion System makes the in-app choice authoritative, so
/// [`Self::Reduced`] suppresses even when the OS does not ask and [`Self::Full`]
/// animates even when it does. [`Self::System`] is the default, so a user who
/// turns Reduce Motion on system-wide does not also have to find this setting —
/// and a user who deliberately chose otherwise is not silently overruled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionPreference {
    /// Follow the operating system's Reduce Motion preference.
    System,
    /// Suppress motion whatever the OS says.
    Reduced,
    /// Animate whatever the OS says.
    Full,
}

impl MotionPreference {
    pub const ALL: [Self; 3] = [Self::System, Self::Reduced, Self::Full];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Reduced => "reduced",
            Self::Full => "full",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "system" => Some(Self::System),
            "reduced" => Some(Self::Reduced),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    /// Whether motion is suppressed, given whether the OS asks for it.
    ///
    /// This is the whole policy in one function: every surface reaches it
    /// through [`Theme::reduce_motion`].
    pub fn suppresses_motion(self, os_asks: bool) -> bool {
        match self {
            Self::System => os_asks,
            Self::Reduced => true,
            Self::Full => false,
        }
    }
}

/// Orbit UI preferences: language, type sizes, density, and composer behavior.
/// Every size is px with the built-in defaults (UI 14, terminal / editor 13);
/// only spacing density remains a percentage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiPrefs {
    pub language: Language,
    /// Interface text size, px ("UI font size").
    pub ui_font_size: f32,
    /// Terminal / tool-output size, px ("Terminal Font Size").
    pub terminal_font_size: f32,
    /// Editor / diff / code-block size, px ("Editor Font Size").
    pub editor_font_size: f32,
    /// Global spacing multiplier, percent ("Spacing Density").
    pub spacing_density: u32,
    /// How motion is decided. `Reduced` and `Full` are the user's own answer;
    /// `System` follows the OS. Every surface reads the resolved value through
    /// [`Theme::reduce_motion`], never this field.
    pub motion: MotionPreference,
    /// Enter's delivery mode while the agent is working (Orbit-only).
    pub composer_send_mode: crate::composer_send::SendMode,
    /// Underline misspelled words in the composer while typing (macOS; the
    /// checker is AppKit's `NSSpellChecker`). Off-platform builds ignore it —
    /// `spellcheck::enabled` is the single gate.
    pub spell_check: bool,
    /// What the window's close button does (#131).
    pub close_behavior: crate::tray::CloseBehavior,
}

/// The interface text size authored against, px. Chrome sizes scale relative
/// to this, like a rem authored at its default UI font size.
pub const DEFAULT_UI_FONT_SIZE: f32 = 14.;
/// Selectable interface / terminal / editor font sizes, px.
pub const FONT_SIZES: [f32; 8] = [11., 12., 13., 14., 15., 16., 18., 20.];
/// Selectable spacing densities, percent.
pub const SPACING_DENSITIES: [u32; 9] = [80, 85, 90, 95, 100, 105, 110, 115, 120];

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            language: Language::System,
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            terminal_font_size: 13.,
            editor_font_size: 13.,
            spacing_density: 100,
            motion: MotionPreference::System,
            composer_send_mode: crate::composer_send::SendMode::default(),
            // On by default, like a native text view: the exclusion rules keep
            // code and paths out, so a prompt is only marked where it reads as
            // English.
            spell_check: true,
            close_behavior: crate::tray::CloseBehavior::platform_default(),
        }
    }
}

impl UiPrefs {
    fn persist_path() -> PathBuf {
        crate::platform::home_dir()
            .join(".orbit-pi")
            .join("ui.json")
    }

    fn load() -> Self {
        let Ok(raw) = std::fs::read_to_string(Self::persist_path()) else {
            return Self::default();
        };
        serde_json::from_str::<Value>(&raw)
            .map(|value| Self::from_value(&value))
            .unwrap_or_default()
    }

    /// Nearest selectable font size, for migrating legacy percentage scales.
    fn nearest_size(value: f32) -> f32 {
        // A NaN in a legacy file must not panic startup; fall back to the
        // default size (a NaN-safe `total_cmp` alone would pick
        // `FONT_SIZES[0]`, because NaN compares greater than everything).
        if value.is_nan() {
            return DEFAULT_UI_FONT_SIZE;
        }
        FONT_SIZES
            .into_iter()
            .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
            .unwrap_or(DEFAULT_UI_FONT_SIZE)
    }

    /// Parse prefs from JSON, falling back to defaults per field. A legacy
    /// `interface_scale` percentage migrates onto the equivalent px size.
    fn from_value(value: &Value) -> Self {
        let mut prefs = Self::default();
        if let Some(language) = value
            .get("language")
            .and_then(Value::as_str)
            .and_then(Language::parse)
        {
            prefs.language = language;
        }
        if let Some(size) = value.get("ui_font_size").and_then(Value::as_f64) {
            let size = size as f32;
            if FONT_SIZES.contains(&size) {
                prefs.ui_font_size = size;
            }
        } else if let Some(scale) = value.get("interface_scale").and_then(Value::as_u64) {
            let px = scale as f32 / 100. * DEFAULT_UI_FONT_SIZE;
            prefs.ui_font_size = Self::nearest_size(px);
        }
        if let Some(size) = value.get("terminal_font_size").and_then(Value::as_f64) {
            if FONT_SIZES.contains(&(size as f32)) {
                prefs.terminal_font_size = size as f32;
            }
        }
        if let Some(size) = value.get("editor_font_size").and_then(Value::as_f64) {
            if FONT_SIZES.contains(&(size as f32)) {
                prefs.editor_font_size = size as f32;
            }
        } else if let Some(size) = value.get("code_font_size").and_then(Value::as_f64) {
            let size = size as f32;
            if FONT_SIZES.contains(&size) {
                prefs.editor_font_size = size;
            }
        }
        if let Some(density) = value.get("spacing_density").and_then(Value::as_u64) {
            let density = density as u32;
            if SPACING_DENSITIES.contains(&density) {
                prefs.spacing_density = density;
            }
        }
        if let Some(motion) = value
            .get("motion")
            .and_then(Value::as_str)
            .and_then(MotionPreference::parse)
        {
            prefs.motion = motion;
        } else if let Some(reduce) = value.get("reduce_motion").and_then(Value::as_bool) {
            // Legacy single switch. `true` was the only way to suppress motion;
            // `false` meant "whatever the system says", which is `System`.
            prefs.motion = if reduce {
                MotionPreference::Reduced
            } else {
                MotionPreference::System
            };
        }
        if let Some(mode) = value
            .get("composer_send_mode")
            .and_then(Value::as_str)
            .and_then(crate::composer_send::SendMode::parse)
        {
            prefs.composer_send_mode = mode;
        }
        if let Some(behavior) = value
            .get("close_behavior")
            .and_then(Value::as_str)
            .and_then(crate::tray::CloseBehavior::parse)
        {
            prefs.close_behavior = behavior;
        }
        if let Some(on) = value.get("spell_check").and_then(Value::as_bool) {
            prefs.spell_check = on;
        }
        prefs
    }

    fn persist(self) {
        let path = Self::persist_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, self.to_value().to_string());
    }

    fn to_value(self) -> Value {
        serde_json::json!({
            "language": self.language.as_str(),
            "ui_font_size": self.ui_font_size,
            "terminal_font_size": self.terminal_font_size,
            "editor_font_size": self.editor_font_size,
            "spacing_density": self.spacing_density,
            "motion": self.motion.as_str(),
            // Kept for one release so a downgrade keeps the choice: the older
            // build reads this bool and ORs the OS read exactly as it used to.
            "reduce_motion": self.motion == MotionPreference::Reduced,
            "composer_send_mode": self.composer_send_mode.as_str(),
            "spell_check": self.spell_check,
            "close_behavior": self.close_behavior.as_str(),
        })
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::for_id(ThemeId::OrbitAzure)
    }
}

/// Current UI / code font families. Stored as statics (readable without an
/// app handle) so transcript helpers, which don't carry `cx`, can look them
/// up — keeping [`Theme`] itself `Copy`. Persisted to `~/.orbit-pi/fonts.json`.
static UI_FONT_FAMILY: RwLock<SharedString> = RwLock::new(SharedString::new_static(".ZedSans"));
static CODE_FONT_FAMILY: RwLock<SharedString> = RwLock::new(SharedString::new_static(".ZedMono"));

/// The persisted font-families payload.
#[derive(Debug, Clone, PartialEq)]
pub struct FontPrefs {
    /// UI face family (`.ZedSans` → bundled IBM Plex Sans by default).
    pub ui_font_family: SharedString,
    /// Code/monospace face family (`.ZedMono` → bundled Lilex by default).
    pub code_font_family: SharedString,
}

impl Default for FontPrefs {
    fn default() -> Self {
        Self {
            ui_font_family: ".ZedSans".into(),
            code_font_family: ".ZedMono".into(),
        }
    }
}

impl FontPrefs {
    fn persist_path() -> PathBuf {
        crate::platform::home_dir()
            .join(".orbit-pi")
            .join("fonts.json")
    }

    fn load() -> Self {
        let Ok(raw) = std::fs::read_to_string(Self::persist_path()) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            return Self::default();
        };
        let mut prefs = Self::default();
        if let Some(family) = value.get("ui_font_family").and_then(Value::as_str) {
            if !family.is_empty() {
                prefs.ui_font_family = family.to_string().into();
            }
        }
        if let Some(family) = value.get("code_font_family").and_then(Value::as_str) {
            if !family.is_empty() {
                prefs.code_font_family = family.to_string().into();
            }
        }
        prefs
    }

    fn persist(&self) {
        let path = Self::persist_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(
            path,
            serde_json::json!({
                "ui_font_family": self.ui_font_family.to_string(),
                "code_font_family": self.code_font_family.to_string(),
            })
            .to_string(),
        );
    }
}

/// Current UI face family (readable without `cx`).
pub fn ui_font_family() -> SharedString {
    UI_FONT_FAMILY
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Current code/mono face family (readable without `cx`).
pub fn code_font_family() -> SharedString {
    CODE_FONT_FAMILY
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Current font families as a struct (for the settings UI).
pub fn font_prefs() -> FontPrefs {
    FontPrefs {
        ui_font_family: ui_font_family(),
        code_font_family: code_font_family(),
    }
}

/// The raw color tokens for one palette. Derived washes (hover overlay,
/// strong border, inline-code wash) and shadows are computed from these in
/// [`Theme::build`], so a palette only carries its actual colors.
#[derive(Clone, Copy)]
struct Palette {
    background: u32,
    surface: u32,
    surface_secondary: u32,
    elevated: u32,
    hover: u32,
    active: u32,
    selection: u32,
    /// Selected navigation/list row wash: a **neutral** step of the palette's
    /// own surface ramp (between `hover` and `active`), never an accent tint.
    selected_surface: u32,
    selection_fg: u32,
    border: u32,
    border_subtle: u32,
    text: u32,
    text_secondary: u32,
    text_muted: u32,
    text_disabled: u32,
    success: u32,
    error: u32,
    error_hover: u32,
    error_fg: u32,
    accent: u32,
    accent_hover: u32,
    accent_pressed: u32,
    accent_fg: u32,
    accent_text: u32,
    focus_ring: u32,
    /// Primary-action button fill, separate from the identity accent.
    action: u32,
    action_hover: u32,
    action_pressed: u32,
    action_fg: u32,
    warning: u32,
    info: u32,
    assistant_text: u32,
    code_bg: u32,
    code_text: u32,
    syn_string: u32,
    syn_number: u32,
    syn_function: u32,
    syn_type: u32,
    syn_comment: u32,
    syn_literal: u32,
    syn_meta: u32,
    syn_operator: u32,
}

/// Orbit dark: near-black canvas, neutral charcoal surfaces, the ember
/// interaction accent, and light primary buttons with dark ink. This is the
/// default dark appearance; Orbit Azure carries the blue design.
const ORBIT: Palette = Palette {
    background: 0x1A1A1A,
    surface: 0x181818,
    surface_secondary: 0x1E1E1E,
    elevated: 0x232323,
    // Hover and pressed are a full step apart from the raised plane and from
    // each other: one level of charcoal is not a state a pointer can see.
    hover: 0x272727,
    active: 0x2D2D2D,
    selection: 0x282828,
    selected_surface: 0x2A2A2A,
    selection_fg: 0xE2E2E2,
    border: 0x2A2A2A,
    border_subtle: 0x232323,
    text: 0xE2E2E2,
    text_secondary: 0xA3A3A3,
    text_muted: 0x959595,
    text_disabled: 0x606060,
    success: 0x62C987,
    error: 0xE2726A,
    error_hover: 0xEC8A82,
    error_fg: 0x17181C,
    accent: 0xE2795B,
    accent_hover: 0xEC8B72,
    accent_pressed: 0xD9634A,
    accent_fg: 0x17181C,
    accent_text: 0xE2795B,
    focus_ring: 0xE2E2E2,
    action: 0xE7E9EC,
    action_hover: 0xF2F3F6,
    action_pressed: 0xDDE0E4,
    action_fg: 0x17181C,
    warning: 0xE0B36A,
    info: 0x7FA7D9,
    assistant_text: 0xE2E2E2,
    code_bg: 0x151515,
    code_text: 0xE2E2E2,
    syn_string: 0x62C987,
    syn_number: 0xE0B36A,
    syn_function: 0xE2E2E2,
    syn_type: 0xE2E2E2,
    syn_comment: 0xA3A3A3,
    syn_literal: 0xE2795B,
    syn_meta: 0xE2726A,
    syn_operator: 0x8A8A8A,
};

/// Orbit Darker ("Premium Graphite"): a deeper cut of Orbit — near-black
/// graphite surfaces, lighter hairlines, restrained ember accent.
const ORBIT_DARKER: Palette = Palette {
    background: 0x111111,
    surface: 0x0D0D0D,
    surface_secondary: 0x131313,
    elevated: 0x191919,
    hover: 0x1E1E1E,
    active: 0x232323,
    selection: 0x222A38,
    selected_surface: 0x202020,
    selection_fg: 0xF0F0F0,
    border: 0x252525,
    border_subtle: 0x1B1B1B,
    text: 0xE8E8E8,
    text_secondary: 0xA1A1A1,
    text_muted: 0x909090,
    text_disabled: 0x5A5A5A,
    success: 0x69C58A,
    error: 0xE16F68,
    error_hover: 0xEB827A,
    error_fg: 0x111214,
    accent: 0xE07A5F,
    accent_hover: 0xEA8A72,
    accent_pressed: 0xC9644B,
    accent_fg: 0x111214,
    accent_text: 0xE9A288,
    focus_ring: 0xE9A288,
    action: 0xE9EAEC,
    action_hover: 0xFFFFFF,
    action_pressed: 0xDCDEE1,
    action_fg: 0x111214,
    warning: 0xDDB56A,
    info: 0x6EA0D8,
    assistant_text: 0xE4E4E4,
    code_bg: 0x0C0C0C,
    code_text: 0xE4E4E4,
    syn_string: 0x69C58A,
    syn_number: 0xDDB56A,
    syn_function: 0xE4E4E4,
    syn_type: 0xD7D7D7,
    syn_comment: 0x8D8D8D,
    syn_literal: 0xE07A5F,
    syn_meta: 0xE16F68,
    syn_operator: 0x8A8A8A,
};

/// Orbit Cobalt (formerly "Orbit Minimal", codex-inspired): a deep graphite
/// canvas with cool-gray ink and an electric-blue interaction accent.
const ORBIT_COBALT: Palette = Palette {
    background: 0x181818,
    surface: 0x121212,
    surface_secondary: 0x171717,
    elevated: 0x1E1E1E,
    hover: 0x242424,
    active: 0x292929,
    selection: 0x1D2B3F,
    selected_surface: 0x262626,
    selection_fg: 0xF1F1F1,
    border: 0x2A2A2A,
    border_subtle: 0x202020,
    text: 0xF1F1F1,
    text_secondary: 0xA7A7A7,
    text_muted: 0x919191,
    text_disabled: 0x5C5C5C,
    success: 0x40C977,
    error: 0xFA423E,
    error_hover: 0xFF625E,
    error_fg: 0x111111,
    accent: 0x339CFF,
    accent_hover: 0x4FA8FF,
    accent_pressed: 0x2B8AE6,
    accent_fg: 0x111111,
    accent_text: 0x5EAEFF,
    focus_ring: 0x6EA0FF,
    action: 0xF1F1F1,
    action_hover: 0xFFFFFF,
    action_pressed: 0xE4E4E4,
    action_fg: 0x111111,
    warning: 0xD9B45D,
    info: 0x65A4E8,
    assistant_text: 0xE8E8E8,
    code_bg: 0x101010,
    code_text: 0xE7E7E7,
    // Syntax keeps the editor's cool-blue keywords with semantic green/amber.
    syn_string: 0x40C977,
    syn_number: 0xD9B45D,
    syn_function: 0xFFFFFF,
    syn_type: 0xD7D7D7,
    syn_comment: 0x888888,
    syn_literal: 0x5EAEFF,
    syn_meta: 0xF06A6A,
    syn_operator: 0x8A8A8A,
};

/// Orbit Azure: charcoal canvas with a restrained blue interaction accent —
/// the blue counterpart to Orbit. Primary buttons ride the accent.
const ORBIT_AZURE: Palette = Palette {
    background: 0x181818,
    surface: 0x1F1F1F,
    surface_secondary: 0x242424,
    elevated: 0x292929,
    hover: 0x303030,
    active: 0x363636,
    // Text selection remains a subtle blue wash, separate from row surfaces.
    selection: 0x2F3949,
    selected_surface: 0x333333,
    selection_fg: 0xE5E5E5,
    border: 0x343434,
    border_subtle: 0x292929,
    text: 0xE5E5E5,
    text_secondary: 0xA3A3A3,
    text_muted: 0xA1A1A1,
    text_disabled: 0x606060,
    success: 0x4CAF86,
    error: 0xE47478,
    error_hover: 0xE98A8D,
    error_fg: 0x171717,
    accent: 0x286CF0,
    accent_hover: 0x2D6FEF,
    accent_pressed: 0x1F5DD8,
    accent_fg: 0xFFFFFF,
    accent_text: 0x6EA0FF,
    focus_ring: 0x6EA0FF,
    action: 0x286CF0,
    action_hover: 0x2D6FEF,
    action_pressed: 0x1F5DD8,
    action_fg: 0xFFFFFF,
    warning: 0xE5AD55,
    info: 0x65A4E8,
    assistant_text: 0xE5E5E5,
    code_bg: 0x151515,
    code_text: 0xE5E5E5,
    syn_string: 0x4CAF86,
    syn_number: 0xE5AD55,
    syn_function: 0xE5E5E5,
    syn_type: 0xE5E5E5,
    syn_comment: 0xA3A3A3,
    syn_literal: 0xE2795B,
    syn_meta: 0xE16D70,
    syn_operator: 0x8A8A8A,
};

/// Orbit Azure Light: the same blue on a cool near-white canvas. Primary
/// buttons ride the accent, so hover and pressed step deeper.
const ORBIT_AZURE_LIGHT: Palette = Palette {
    background: 0xF5F5F5,
    surface: 0xFFFFFF,
    surface_secondary: 0xF8F8F8,
    elevated: 0xF0F0F0,
    hover: 0xEBEBEB,
    active: 0xE2E2E2,
    selection: 0xE8EEFA,
    selected_surface: 0xE6E6E6,
    selection_fg: 0x171717,
    border: 0xE5E5E5,
    border_subtle: 0xEEEEEE,
    text: 0x171717,
    text_secondary: 0x525252,
    text_muted: 0x646464,
    text_disabled: 0xA3A3A3,
    success: 0x247A56,
    error: 0xC03940,
    error_hover: 0xB83239,
    error_fg: 0xFFFFFF,
    accent: 0x286CF0,
    accent_hover: 0x1F5DD8,
    accent_pressed: 0x194BB5,
    accent_fg: 0xFFFFFF,
    accent_text: 0x1F5DD8,
    focus_ring: 0x286CF0,
    action: 0x286CF0,
    action_hover: 0x1F5DD8,
    action_pressed: 0x194BB5,
    action_fg: 0xFFFFFF,
    warning: 0x94600D,
    info: 0x2864A8,
    assistant_text: 0x171717,
    code_bg: 0xEEEEEE,
    code_text: 0x171717,
    syn_string: 0x297E48,
    syn_number: 0x99631E,
    syn_function: 0x171717,
    syn_type: 0x171717,
    syn_comment: 0x525252,
    syn_literal: 0xB55035,
    syn_meta: 0xC03940,
    syn_operator: 0x5F5F5F,
};

/// Orbit Light: the ember accent on a warm off-white canvas, with dark
/// primary buttons. Orbit Azure Light carries the blue design.
const ORBIT_LIGHT: Palette = Palette {
    background: 0xF6F5F6,
    surface: 0xF3F3F3,
    surface_secondary: 0xEFEFEF,
    elevated: 0xECECEC,
    hover: 0xE7E7E7,
    active: 0xE1E1E1,
    selection: 0xE5E5E5,
    selected_surface: 0xE5E5E5,
    selection_fg: 0x242424,
    border: 0xE2E2E2,
    border_subtle: 0xECECEC,
    text: 0x242424,
    text_secondary: 0x666666,
    text_muted: 0x646464,
    text_disabled: 0xA3A3A3,
    success: 0x277845,
    error: 0xB94038,
    error_hover: 0xB83239,
    error_fg: 0xFFFFFF,
    accent: 0xB55035,
    accent_hover: 0xA8482B,
    accent_pressed: 0x8F3A22,
    accent_fg: 0xFFFFFF,
    accent_text: 0xA4462C,
    focus_ring: 0x242424,
    action: 0x202227,
    action_hover: 0x34363C,
    action_pressed: 0x171A1E,
    action_fg: 0xF8F8F9,
    warning: 0x915E1C,
    info: 0x2C6E9B,
    assistant_text: 0x242424,
    code_bg: 0xE6E6E6,
    code_text: 0x242424,
    syn_string: 0x297E48,
    syn_number: 0x99631E,
    syn_function: 0x242424,
    syn_type: 0x242424,
    syn_comment: 0x666666,
    syn_literal: 0xB55035,
    syn_meta: 0xC3433B,
    syn_operator: 0x6F6F6F,
};

/// Orbit Paper: a cooler, neutral paper canvas in the Orbit grammar — a light
/// counterpart to Orbit's warm off-white, with the same ember accent.
const ORBIT_PAPER: Palette = Palette {
    background: 0xF7F7F8,
    surface: 0xF1F1F3,
    surface_secondary: 0xF4F4F6,
    elevated: 0xE9E9EC,
    hover: 0xE3E3E7,
    active: 0xDBDBE0,
    selection: 0xE3E9F7,
    selected_surface: 0xDFDFE3,
    selection_fg: 0x232327,
    border: 0xE0E0E4,
    border_subtle: 0xE8E8EB,
    text: 0x232327,
    text_secondary: 0x5A5A62,
    text_muted: 0x606068,
    text_disabled: 0xA0A0A8,
    success: 0x277644,
    error: 0xB63F37,
    error_hover: 0xB83239,
    error_fg: 0xF7F7F8,
    accent: 0xB55035,
    accent_hover: 0xB24E30,
    accent_pressed: 0x9A3F27,
    accent_fg: 0xF7F7F8,
    accent_text: 0x9A3F27,
    focus_ring: 0xB55035,
    action: 0xB55035,
    action_hover: 0xB24E30,
    action_pressed: 0x9A3F27,
    action_fg: 0xF7F7F8,
    warning: 0x8F5D1C,
    info: 0x2864A8,
    assistant_text: 0x232327,
    code_bg: 0xEDEDF0,
    code_text: 0x232327,
    syn_string: 0x297E48,
    syn_number: 0x99631E,
    syn_function: 0x232327,
    syn_type: 0x232327,
    syn_comment: 0x62626A,
    syn_literal: 0xB55035,
    syn_meta: 0xC3433B,
    syn_operator: 0x5F5F5F,
};

/// Orbit Contrast: a near-white, high-contrast light palette with deeper ink
/// and a stronger hairline, for maximum legibility.
const ORBIT_CONTRAST: Palette = Palette {
    background: 0xFFFFFF,
    surface: 0xF7F7F7,
    surface_secondary: 0xF5F5F5,
    elevated: 0xEDEDED,
    hover: 0xE6E6E6,
    active: 0xDBDBDB,
    selection: 0xE4EBFA,
    selected_surface: 0xE0E0E0,
    selection_fg: 0x0F0F0F,
    border: 0xC9C9C9,
    border_subtle: 0xE2E2E2,
    text: 0x0F0F0F,
    text_secondary: 0x454545,
    text_muted: 0x606060,
    text_disabled: 0x8A8A8A,
    success: 0x1E6B39,
    error: 0xB02A22,
    error_hover: 0xC84037,
    error_fg: 0xFFFFFF,
    accent: 0xA8431F,
    accent_hover: 0xBA5430,
    accent_pressed: 0x8E3214,
    accent_fg: 0xFFFFFF,
    accent_text: 0x8E3214,
    focus_ring: 0xA8431F,
    action: 0xA8431F,
    action_hover: 0xBA5430,
    action_pressed: 0x96391A,
    action_fg: 0xFFFFFF,
    warning: 0x8A5310,
    info: 0x1F5A99,
    assistant_text: 0x0F0F0F,
    code_bg: 0xF2F2F2,
    code_text: 0x0F0F0F,
    syn_string: 0x1E6B39,
    syn_number: 0x8A5310,
    syn_function: 0x0F0F0F,
    syn_type: 0x0F0F0F,
    syn_comment: 0x5A5A5A,
    syn_literal: 0xA8431F,
    syn_meta: 0xB02A22,
    syn_operator: 0x5F5F5F,
};

/// Flexoki Light — the canonical light counterpart to Flexoki.
const FLEXOKI_LIGHT: Palette = Palette {
    background: 0xFFFCF0,
    surface: 0xF2F0E5,
    surface_secondary: 0xF7F4E9,
    elevated: 0xE6E4D9,
    hover: 0xDAD8CE,
    active: 0xCECDC3,
    selection: 0xE7E4D6,
    selected_surface: 0xD4D2C8,
    selection_fg: 0x282726,
    border: 0xDAD8CE,
    border_subtle: 0xE6E4D9,
    text: 0x282726,
    text_secondary: 0x575653,
    text_muted: 0x595752,
    text_disabled: 0xA09E98,
    success: 0x566C09,
    error: 0xAF3029,
    error_hover: 0xC4483F,
    error_fg: 0xFFFCF0,
    accent: 0xBC5215,
    accent_hover: 0xB24E0F,
    accent_pressed: 0xA84712,
    accent_fg: 0xFFFCF0,
    // Darker than Flexoki's `accent_text`: the row washes in this light
    // palette are grey (not near-white tints), and burnt orange at the ported
    // weight only clears 4.5:1 on them a step down.
    accent_text: 0x8A3E0F,
    focus_ring: 0xBC5215,
    action: 0xBC5215,
    action_hover: 0xB24E0F,
    action_pressed: 0xA84712,
    action_fg: 0xFFFCF0,
    warning: 0x7E6000,
    info: 0x2A6B8A,
    assistant_text: 0x282726,
    code_bg: 0xF2F0E5,
    code_text: 0x282726,
    syn_string: 0x24837B,
    syn_number: 0x5E409D,
    syn_function: 0xBC5215,
    syn_type: 0xA07901,
    syn_comment: 0x878580,
    syn_literal: 0x5E409D,
    syn_meta: 0xA02F6F,
    syn_operator: 0xAF3029,
};

/// Flexoki — ported from OpenChamber's `flexoki-dark`.
const FLEXOKI: Palette = Palette {
    background: 0x171515,
    surface: 0x1C1B1A,
    surface_secondary: 0x201E1D,
    elevated: 0x252221,
    hover: 0x2D2B2B,
    active: 0x3E3B3B,
    selection: 0x26242C,
    selected_surface: 0x302E2E,
    selection_fg: 0xCECDC3,
    border: 0x2D2C2A,
    border_subtle: 0x252221,
    text: 0xCECDC3,
    text_secondary: 0x9A9893,
    text_muted: 0xA6A6A2,
    text_disabled: 0x5A5855,
    success: 0xA0AF54,
    error: 0xD96A60,
    error_hover: 0xD96D63,
    error_fg: 0x0B0B0B,
    accent: 0xDA702C,
    accent_hover: 0xDE8044,
    accent_pressed: 0xC76322,
    accent_fg: 0x171515,
    // One step lighter than `accent`: Flexoki's row and hover washes are grey,
    // and the ported burnt orange only clears 4.5:1 on them at this step.
    accent_text: 0xDE8044,
    focus_ring: 0xDA702C,
    action: 0xDA702C,
    action_hover: 0xDE8044,
    action_pressed: 0xC76322,
    action_fg: 0x171515,
    warning: 0xD0A215,
    info: 0x6B99B8,
    assistant_text: 0xCECDC3,
    code_bg: 0x1C1B1A,
    code_text: 0xCECDC3,
    syn_string: 0x3AA99F,
    syn_number: 0x8B7EC8,
    syn_function: 0xDA702C,
    syn_type: 0xD0A215,
    syn_comment: 0x878580,
    syn_literal: 0x8B7EC8,
    syn_meta: 0xDA702C,
    syn_operator: 0xD14D41,
};

/// Operational dark: Restrained Operational Minimalism. A near-black canvas,
/// neutral charcoal layers, and a lime interaction accent. The muted ink is a
/// step lighter than the reference draft so it clears AA on elevated panels;
/// the row-selection wash is its own olive-tinted step, separate from the
/// blue-gray text-selection wash.
const OPERATIONAL: Palette = Palette {
    background: 0x080A0B,
    surface: 0x101112,
    surface_secondary: 0x141618,
    elevated: 0x181A1D,
    hover: 0x1D1F22,
    active: 0x232629,
    selection: 0x303A4B,
    selected_surface: 0x202225,
    selection_fg: 0xE6E7E8,
    border: 0x25272A,
    border_subtle: 0x1B1D20,
    text: 0xE6E7E8,
    text_secondary: 0xA2A4A7,
    text_muted: 0x8A8C90,
    text_disabled: 0x5C5F63,
    success: 0x36C979,
    error: 0xF0444E,
    error_hover: 0xFF6B73,
    error_fg: 0x171A11,
    accent: 0xC5F34A,
    accent_hover: 0xD4FA6A,
    accent_pressed: 0xACD936,
    accent_fg: 0x171A11,
    accent_text: 0xC5F34A,
    focus_ring: 0xC5F34A,
    action: 0xC5F34A,
    action_hover: 0xD4FA6A,
    action_pressed: 0xACD936,
    action_fg: 0x171A11,
    warning: 0xF5A623,
    info: 0x65A4E8,
    assistant_text: 0xE6E7E8,
    code_bg: 0x0C0E0F,
    code_text: 0xE6E7E8,
    syn_string: 0x36C979,
    syn_number: 0xF5B95C,
    syn_function: 0xE6E7E8,
    syn_type: 0xC6C9CD,
    syn_comment: 0x8A8C90,
    syn_literal: 0xD4FA6A,
    syn_meta: 0xF07A82,
    syn_operator: 0xA0A2A5,
};

/// Operational light: the same hierarchy on a warm off-white canvas. Panels
/// are white and lift above the canvas; the olive accent and its darker text
/// variant keep labels readable on both white and the selected-row wash.
const OPERATIONAL_LIGHT: Palette = Palette {
    background: 0xF4F4F1,
    surface: 0xFFFFFF,
    surface_secondary: 0xFAFAF8,
    // A hair off white so a light toggle knob stays visible on its off track.
    elevated: 0xF7F7F2,
    hover: 0xEEEEEA,
    active: 0xE4E5DF,
    selection: 0xE1E9D1,
    selected_surface: 0xE9E9E4,
    selection_fg: 0x24291C,
    border: 0xE1E2DC,
    border_subtle: 0xECEDE7,
    text: 0x171916,
    text_secondary: 0x50544D,
    text_muted: 0x636760,
    text_disabled: 0x989B93,
    success: 0x187847,
    error: 0xC4313D,
    error_hover: 0xD63B47,
    error_fg: 0xFFFFFF,
    accent: 0x5C791C,
    accent_hover: 0x4D6716,
    accent_pressed: 0x405611,
    accent_fg: 0xFFFFFF,
    accent_text: 0x4D6716,
    focus_ring: 0x5C791C,
    action: 0x5C791C,
    action_hover: 0x4D6716,
    action_pressed: 0x405611,
    action_fg: 0xFFFFFF,
    warning: 0x94600D,
    info: 0x2864A8,
    assistant_text: 0x171916,
    code_bg: 0xEEEDE5,
    code_text: 0x171916,
    syn_string: 0x187847,
    syn_number: 0x94600D,
    syn_function: 0x171916,
    syn_type: 0x50544D,
    syn_comment: 0x6A6E66,
    syn_literal: 0x4D6716,
    syn_meta: 0xC4313D,
    syn_operator: 0x50544D,
};

/// Orbit Onyx: a near-black palette with a lavender accent. Readable ink and
/// interaction steps are tuned to satisfy Orbit's contrast contracts.
const ORBIT_ONYX: Palette = Palette {
    background: 0x010102,
    surface: 0x111216,
    surface_secondary: 0x17181C,
    elevated: 0x1B1C20,
    hover: 0x202126,
    active: 0x282A2E,
    selection: 0x202126,
    selected_surface: 0x24262A,
    selection_fg: 0xF7F8F8,
    border: 0x23252A,
    border_subtle: 0x202126,
    text: 0xF7F8F8,
    text_secondary: 0xD0D6E0,
    // The reference subtle ink is too dim on active rows.
    text_muted: 0x969BA4,
    text_disabled: 0x62666D,
    success: 0x27A644,
    error: 0xF87171,
    error_hover: 0xFF8B8B,
    error_fg: 0x0F0F1A,
    accent: 0x828FFF,
    accent_hover: 0x9AA3FF,
    accent_pressed: 0x737FE8,
    accent_fg: 0x010102,
    accent_text: 0x828FFF,
    focus_ring: 0x5E69D1,
    action: 0x5E6AD2,
    // White labels fail AA on the lighter reference hover (#828FFF).
    action_hover: 0x5662C6,
    action_pressed: 0x4C58B8,
    action_fg: 0xFFFFFF,
    warning: 0xFBBF24,
    info: 0x828FFF,
    assistant_text: 0xF7F8F8,
    code_bg: 0x17181C,
    code_text: 0xF7F8F8,
    syn_string: 0x27A644,
    syn_number: 0xFBBF24,
    syn_function: 0x828FFF,
    syn_type: 0x9AA3FF,
    syn_comment: 0x8A8F98,
    syn_literal: 0x828FFF,
    syn_meta: 0xF87171,
    syn_operator: 0xD0D6E0,
};

fn palette(id: ThemeId) -> Palette {
    match id {
        ThemeId::Orbit => ORBIT,
        ThemeId::OrbitLight => ORBIT_LIGHT,
        ThemeId::OrbitPaper => ORBIT_PAPER,
        ThemeId::OrbitContrast => ORBIT_CONTRAST,
        ThemeId::OrbitDarker => ORBIT_DARKER,
        ThemeId::OrbitCobalt => ORBIT_COBALT,
        ThemeId::OrbitAzure => ORBIT_AZURE,
        ThemeId::Flexoki => FLEXOKI,
        ThemeId::FlexokiLight => FLEXOKI_LIGHT,
        ThemeId::OrbitAzureLight => ORBIT_AZURE_LIGHT,
        ThemeId::Operational => OPERATIONAL,
        ThemeId::OperationalLight => OPERATIONAL_LIGHT,
        ThemeId::OrbitOnyx => ORBIT_ONYX,
    }
}

impl Theme {
    pub fn for_id(id: ThemeId) -> Self {
        Self::build(id.appearance(), UiPrefs::default(), id, palette(id))
    }

    #[cfg(test)]
    pub fn dark() -> Self {
        Self::for_id(ThemeId::OrbitAzure)
    }

    #[cfg(test)]
    pub fn light() -> Self {
        Self::for_id(ThemeId::OrbitAzureLight)
    }

    /// Keep the current UI customization across a palette switch.
    pub fn with_ui(mut self, ui: UiPrefs) -> Self {
        self.ui = ui;
        self
    }

    /// Attach the wallpaper-derived surface treatment. The accent is applied
    /// separately by [`crate::wallpaper::decorate`]; this only carries the
    /// alphas paint sites read.
    pub fn with_wallpaper(mut self, wallpaper: SurfaceTreatment) -> Self {
        self.wallpaper = wallpaper;
        self
    }

    /// The fill of a card-like surface (settings board, transcript card, menu,
    /// dialog). With no active wallpaper this is exactly `base`.
    ///
    /// The reader's own message bubble uses it only while wallpaper glass
    /// frosts behind it, and stays opaque otherwise.
    pub fn card_fill(self, base: Hsla) -> Hsla {
        if self.wallpaper.active {
            base.opacity(self.wallpaper.card_alpha)
        } else {
            base
        }
    }

    /// Scope the composer's material to wallpaper actually behind the chat:
    /// hero wallpaper is painted only on the empty new-task page.
    pub fn for_composer(mut self, empty: bool) -> Self {
        self.wallpaper.active &= self.wallpaper.full_window || empty;
        self
    }

    /// Scope the wallpaper material to a full page (Git, Usage, Files,
    /// Worktrees, Review, Settings) and the docks beside the chat: hero
    /// wallpaper sits only behind the new-task page, so a page has the picture
    /// behind it in full-window mode alone. Elsewhere every surface resolves
    /// to the palette's own opaque fill, exactly as it did before.
    pub fn for_page(mut self) -> Self {
        self.wallpaper.active &= self.wallpaper.full_window;
        self
    }

    /// Whether a page is laid over the wallpaper as a glass card.
    pub fn page_glass(self) -> bool {
        self.wallpaper.active && self.wallpaper.full_window
    }

    /// The canvas of a page's own root (and of the flat rows on it). Over the
    /// wallpaper the page's glass card already paints the tint and the frost,
    /// so the page is clear; painting `background` here was what hid the
    /// glass behind every page. Without a wallpaper it is `background`.
    pub fn page_canvas(self) -> Hsla {
        if self.page_glass() {
            gpui::transparent_black()
        } else {
            self.background
        }
    }

    /// A raised surface inside a page (a file header, a board, the commit
    /// box): `base` at the contrast-floored card alpha over the page's glass,
    /// and exactly `base` everywhere else.
    pub fn page_fill(self, base: Hsla) -> Hsla {
        self.for_page().card_fill(base)
    }

    /// A lifted top-bar chip's gradient stops (top, bottom) — hovered, or its
    /// surface open; chips rest ghost: `overlay_strong`, denser at the top
    /// edge and eased off at the bottom, so it catches light like a meter.
    pub fn header_chip_lift(self) -> (Hsla, Hsla) {
        (
            self.overlay_strong.opacity(self.overlay_strong.a * 1.15),
            self.overlay_strong.opacity(self.overlay_strong.a * 0.85),
        )
    }

    /// The composer uses the floating material, with an opaque fallback when
    /// backdrop blur is unavailable or reduced transparency is requested.
    ///
    /// On the page glass (full-window wallpaper) the composer sits on the chat
    /// column, which has already tinted the picture, so it takes the
    /// transcript cards' rule ([`Self::on_page_glass_fill`]): the frost, a top-up
    /// to the card's contrast floor and the ink lift, not a second full tint
    /// that left it a dark slab beside the sidebar's single layer of glass.
    pub fn composer_fill(self) -> Hsla {
        self.on_page_glass_fill(self.surface_secondary)
            .unwrap_or_else(|| self.inspector_fill(self.surface_secondary))
    }

    /// `base` as the card tint only while wallpaper glass actually frosts
    /// behind it, and exactly `base` otherwise — for a surface whose text must
    /// never sit over a sharp picture (the composer, the reader's bubble, a
    /// code plane inside a frosted card).
    pub fn glass_fill(self, base: Hsla) -> Hsla {
        if self.glass_sigma().is_some() {
            self.card_fill(base)
        } else {
            base
        }
    }

    // ── Inspector glass ────────────────────────────────────────────────
    // The material of the surfaces a developer reads a run through: the
    // transcript's cards (tool calls, thoughts, delegations, history) and the
    // right-dock cards (session details, Review, Explorer). It frosts under
    // the *floating* rule (`floating_glass_sigma`): over a wallpaper the
    // wallpaper contract decides; with none, dark palettes on a renderer with
    // a backdrop pass frost, unless the OS asks for reduced transparency or
    // increased contrast. Light palettes without a wallpaper stay opaque.

    /// An inspector surface's tint: the wallpaper's card tint over a picture,
    /// `base` at the contrast floor ([`Self::floating_glass_alpha`]) over the
    /// bare workbench, and exactly `base` wherever it does not frost.
    pub fn inspector_fill(self, base: Hsla) -> Hsla {
        self.inspector_fill_with(base, os_reduce_transparency())
    }

    /// [`Self::inspector_fill`] with the OS preference passed in.
    pub fn inspector_fill_with(self, base: Hsla, reduce_transparency: bool) -> Hsla {
        match self.floating_glass_sigma_with(reduce_transparency) {
            None => base,
            Some(_) if self.wallpaper.active => self.card_fill(base),
            Some(_) => base.opacity(self.floating_glass_alpha(base)),
        }
    }

    /// A text well inside an inspector card (a tool call's command and
    /// output): never a second faint layer of glass. It sits at the contrast
    /// floor for `base`, and over a wallpaper at least at the user's card
    /// opacity, so code stays legible over any picture.
    pub fn inspector_well(self, base: Hsla) -> Hsla {
        self.inspector_well_with(base, os_reduce_transparency())
    }

    /// [`Self::inspector_well`] with the OS preference passed in.
    pub fn inspector_well_with(self, base: Hsla, reduce_transparency: bool) -> Hsla {
        match self.floating_glass_sigma_with(reduce_transparency) {
            None => base,
            Some(_) => base.opacity(self.well_alpha(base)),
        }
    }

    /// The tint of an inspector card laid on the chat column while that
    /// column is itself page glass (full-window wallpaper with Glass panes on).
    /// `None` everywhere else, where [`Self::inspector_fill`] already holds.
    ///
    /// The column has painted `background` at `panel_alpha` over the picture,
    /// and the card frosts that composite. A full [`Self::inspector_fill`] on
    /// top stacked a second card-strength tint, so almost none of the frost
    /// showed and the card read as an opaque slab beside the sidebar, which is
    /// one layer of the same glass. Here the card adds only what the column
    /// has not: `base` up to the card's contrast-floored coverage
    /// (`card_alpha`, so text keeps its floor), then the `overlay` ink lift a
    /// raised thing on glass takes, so the frost carries the shape.
    pub fn on_page_glass_fill(self, base: Hsla) -> Option<Hsla> {
        self.page_glass_layer(base, self.wallpaper.card_alpha, 0.0, self.overlay.a)
    }

    /// [`Self::on_page_glass_fill`] for a card whose face is a code well (a
    /// markdown code block): the same frost and lift, topped up to the well's
    /// contrast floor ([`Self::inspector_well`]) only where the column falls
    /// short of it.
    pub fn on_page_glass_code_card(self, base: Hsla) -> Option<Hsla> {
        self.page_glass_layer(base, self.well_alpha(base), 0.0, self.overlay.a)
    }

    /// A code well inside a page-glass card (a tool call's arguments and
    /// output). The column and the card beneath already cover most of the
    /// picture, so the well adds only what its contrast floor still asks for
    /// and no lift of its own; painting the full [`Self::inspector_well`]
    /// there was a third tint that turned the open card back into a slab.
    pub fn on_page_glass_well(self, base: Hsla) -> Option<Hsla> {
        let card = self.on_page_glass_fill(self.surface_secondary)?;
        self.page_glass_layer(base, self.well_alpha(base), card.a, 0.0)
    }

    /// The coverage a code well holds over a picture: its own contrast floor,
    /// and over a wallpaper at least the user's card opacity.
    fn well_alpha(self, base: Hsla) -> f32 {
        let floor = self.floating_glass_alpha(base);
        if self.wallpaper.active {
            floor.max(self.wallpaper.card_alpha)
        } else {
            floor
        }
    }

    /// One translucent layer on the page glass: `base` at whatever alpha
    /// brings the coverage of everything under it — the column's
    /// `panel_alpha`, then `beneath` — up to `target`, with `overlay` at
    /// `lift` on top, flattened into the one fill a quad can paint. `None` off
    /// the page glass.
    fn page_glass_layer(self, base: Hsla, target: f32, beneath: f32, lift: f32) -> Option<Hsla> {
        if !self.page_glass() {
            return None;
        }
        self.glass_sigma()?;
        let under = 1.0 - (1.0 - self.wallpaper.panel_alpha) * (1.0 - beneath);
        let residual = if under < 1.0 {
            (1.0 - (1.0 - target) / (1.0 - under)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let alpha = lift + residual * (1.0 - lift);
        if alpha <= 0.0 {
            return Some(gpui::transparent_black());
        }
        let (base, ink) = (gpui::Rgba::from(base), gpui::Rgba::from(self.overlay));
        let mix = |b: f32, i: f32| (i * lift + b * residual * (1.0 - lift)) / alpha;
        Some(
            gpui::Rgba {
                r: mix(base.r, ink.r),
                g: mix(base.g, ink.g),
                b: mix(base.b, ink.b),
                a: alpha,
            }
            .into(),
        )
    }

    /// Whether a right-dock card is glass: over a full-window wallpaper (the
    /// page rule), or as inspector glass with no wallpaper at all. A hero
    /// wallpaper is not behind the dock, so it stays opaque there.
    pub fn dock_glass(self) -> bool {
        self.page_glass() || (!self.wallpaper.active && self.floating_glass_sigma().is_some())
    }

    /// The canvas a dock's own root paints: clear while the dock card is glass
    /// (the card already paints tint and frost), `background` otherwise.
    pub fn dock_canvas(self) -> Hsla {
        if self.dock_glass() {
            gpui::transparent_black()
        } else {
            self.page_canvas()
        }
    }

    /// Scope a theme to the content of a floating layer (a menu, popover,
    /// picker, modal, tooltip or toast). Where that layer frosts the workbench
    /// with no wallpaper behind it — dark palettes, see
    /// [`Self::floating_glass_sigma`] — its controls take the ink washes, so a
    /// hovered or selected row is a state of the glass instead of an opaque
    /// slab on it. Fills, edges and the frost itself are unchanged; over a
    /// wallpaper, or where the layer stays opaque, this changes nothing.
    pub fn for_floating(self) -> Self {
        self.for_floating_with(os_reduce_transparency())
    }

    /// [`Self::for_floating`] with the OS preference passed in.
    pub fn for_floating_with(mut self, reduce_transparency: bool) -> Self {
        self.wallpaper.floating = self
            .floating_glass_sigma_with(reduce_transparency)
            .is_some();
        self
    }

    /// Whether a control here sits on something that shows through: the
    /// wallpaper, or a frosted floating layer ([`Self::for_floating`]).
    fn controls_on_glass(self) -> bool {
        self.wallpaper.active || self.wallpaper.floating
    }

    /// The hover wash for a control.
    ///
    /// On an opaque surface this is the palette's own `surface_hover` step.
    /// Once that surface shows the wallpaper (or a frosted floating layer)
    /// through it the step has to be ink at alpha instead: an opaque wash on a
    /// frosted card or pane reads as a slab cut into the glass rather than a
    /// state of it. On an opaque surface this resolves to exactly the same
    /// colour as before.
    pub fn hover_wash(self) -> Hsla {
        if self.controls_on_glass() {
            self.overlay_strong
        } else {
            self.surface_hover
        }
    }

    /// The region seam (`border`) for an edge that may sit over the wallpaper.
    ///
    /// [`Self::hover_wash`]'s rule, for edges: `border` is an opaque palette
    /// step, so on a translucent chip, pane or frosted popover it prints as a
    /// near-black outline over a light picture. Over the wallpaper the seam is
    /// ink at alpha instead — `overlay_strong`, which on the dark canvas reads
    /// as the same weight `border` does — so it takes the colour of whatever
    /// is behind it. With no wallpaper this is exactly `border`.
    pub fn hairline(self) -> Hsla {
        if self.wallpaper.active {
            self.overlay_strong
        } else {
            self.border
        }
    }

    /// [`Self::hairline`] for the quiet internal rule (`border_subtle`):
    /// `overlay` over the wallpaper, `border_subtle` without one.
    pub fn hairline_subtle(self) -> Hsla {
        if self.wallpaper.active {
            self.overlay
        } else {
            self.border_subtle
        }
    }

    /// The pressed wash: [`Self::hover_wash`]'s rule, one step deeper.
    ///
    /// Deepened from `overlay_strong`'s own alpha rather than from a new
    /// palette value, so each palette still decides how strong its ink states
    /// are. The clamp keeps a heavy wash from burying the surface it sits on.
    ///
    /// It is also the *open / active* fill — an open chip or icon button, the
    /// active tab — which on an opaque surface is the same `surface_active`
    /// step.
    pub fn pressed_wash(self) -> Hsla {
        if self.controls_on_glass() {
            self.glass_held_wash()
        } else {
            self.surface_active
        }
    }

    /// The blur radius, in logical points, a pane over the wallpaper frosts its
    /// backdrop with. `None` when there is no wallpaper, the Glass panes setting
    /// is off, or this renderer has no backdrop pass — the pane then keeps its
    /// plain translucent fill, which is the whole difference between the two.
    /// The selected fill: the open row, the chosen option, a selected chip or
    /// segment. On an opaque surface it is the palette's `surface_selected`
    /// step; on glass it is ink between the hover and pressed washes, so a
    /// selected row reads one clear step above a hovered one, stays distinct
    /// from a pressed one, and stays translucent.
    pub fn selected_wash(self) -> Hsla {
        if self.controls_on_glass() {
            self.text_primary
                .opacity((self.overlay_strong.a * 1.25).min(0.25))
        } else {
            self.surface_selected
        }
    }

    /// The face of a control that carries one (a Secondary, Outline or Danger
    /// button, an outlined chip, a file chip, a segmented group, a raised
    /// tile). On an opaque surface it is exactly `face`. On glass the face is
    /// glass too: `overlay` ink at low alpha under the control's hairline, so
    /// the frost behind it shows through instead of an opaque slab sitting on
    /// the pane — the same material as a hovered row or the sidebar's
    /// selected task.
    pub fn control_face(self, face: Hsla) -> Hsla {
        if self.controls_on_glass() {
            self.overlay
        } else {
            face
        }
    }

    /// [`Self::control_face`] for a recessed face (a text field, an inset
    /// chip or segmented track): on glass `face` at the palette's own
    /// `overlay_strong` alpha, a faint well that keeps the frost visible,
    /// instead of an opaque hole cut into the glass. Exactly `face` elsewhere.
    pub fn control_inset(self, face: Hsla) -> Hsla {
        if self.controls_on_glass() {
            face.opacity(self.overlay_strong.a)
        } else {
            face
        }
    }

    /// Hover on a control with its own face ([`Self::control_face`]). On an
    /// opaque surface it is the palette's `surface_hover` step. On glass the
    /// face is already an ink wash, so hover is the next wash up
    /// ([`Self::hover_wash`]): translucent, one visible step above rest.
    pub fn face_hover(self, _face: Hsla) -> Hsla {
        self.hover_wash()
    }

    /// The held (pressed, open) wash on glass: `overlay_strong`'s
    /// own alpha deepened, clamped so it never buries the surface.
    fn glass_held_wash(self) -> Hsla {
        self.text_primary
            .opacity((self.overlay_strong.a * 1.5).min(0.30))
    }

    pub fn glass_sigma(self) -> Option<f32> {
        (self.wallpaper.active && self.wallpaper.glass).then_some(GLASS_BLUR)
    }

    /// The blur a *floating* layer (menu, popover, tooltip, toast, modal)
    /// frosts its backdrop with. Structural panes keep
    /// [`Self::glass_sigma`]'s wallpaper-only rule; the composer and grouped
    /// page boards also use this floating treatment.
    ///
    /// Over a wallpaper the wallpaper contract decides, so the Glass panes
    /// setting still turns every frost off. With no wallpaper, floating layers
    /// frost the workbench beneath them in dark palettes on a renderer with a
    /// backdrop pass, unless the OS asks for reduced transparency or increased
    /// contrast. Light palettes keep their opaque card: a pale tint over a
    /// blurred workbench cannot hold contrast the way a dark one does.
    pub fn floating_glass_sigma(self) -> Option<f32> {
        self.floating_glass_sigma_with(os_reduce_transparency())
    }

    /// [`Self::floating_glass_sigma`] with the OS preference passed in, so the
    /// rule is testable without the process-wide cache.
    pub fn floating_glass_sigma_with(self, reduce_transparency: bool) -> Option<f32> {
        if self.wallpaper.active {
            return self.glass_sigma();
        }
        (self.mode == ThemeMode::Dark && gpui::backdrop_blur_supported() && !reduce_transparency)
            .then_some(FLOATING_GLASS_BLUR)
    }

    /// The alpha a frosted floating layer paints `base` at over the workbench:
    /// the lowest value from [`FLOATING_GLASS_MIN_ALPHA`] up at which
    /// primary, secondary, and muted text keep their targets over both a
    /// black and a white backdrop, so no blurred content behind the glass can
    /// make its text unreadable. Computed from the live colours rather than
    /// stored, so an accent or palette override can never leave it stale.
    pub fn floating_glass_alpha(self, base: Hsla) -> f32 {
        use crate::wallpaper::contrast_ratio;
        let rgb = |color: Hsla| {
            let color = gpui::Rgba::from(color);
            [color.r, color.g, color.b]
        };
        let (surface, primary, secondary, muted) = (
            rgb(base),
            rgb(self.text_primary),
            rgb(self.text_secondary),
            rgb(self.text_muted),
        );
        let holds = |alpha: f32| {
            [[0.0_f32; 3], [1.0_f32; 3]].iter().all(|backdrop| {
                let composite: [f32; 3] =
                    std::array::from_fn(|i| backdrop[i] + (surface[i] - backdrop[i]) * alpha);
                contrast_ratio(primary, composite) >= FLOATING_GLASS_PRIMARY_CONTRAST
                    && contrast_ratio(secondary, composite) >= FLOATING_GLASS_SECONDARY_CONTRAST
                    && contrast_ratio(muted, composite) >= FLOATING_GLASS_MUTED_CONTRAST
            })
        };
        // Whole hundredths: the result is stable and cheap (at most 45 steps).
        let floor = (FLOATING_GLASS_MIN_ALPHA * 100.).round() as u32;
        (floor..=100)
            .map(|step| step as f32 / 100.)
            .find(|alpha| holds(*alpha))
            .unwrap_or(1.)
    }

    /// The fill of a floating layer. Over a wallpaper this is the
    /// contrast-adjusted [`Self::card_fill`]; frosting the workbench it is
    /// `base` at [`Self::floating_glass_alpha`]; otherwise exactly `base`.
    pub fn floating_fill(self, base: Hsla) -> Hsla {
        self.floating_fill_with(base, os_reduce_transparency())
    }

    /// [`Self::floating_fill`] with the OS preference passed in.
    pub fn floating_fill_with(self, base: Hsla, reduce_transparency: bool) -> Hsla {
        if self.wallpaper.active {
            self.card_fill(base)
        } else if self
            .floating_glass_sigma_with(reduce_transparency)
            .is_some()
        {
            base.opacity(self.floating_glass_alpha(base))
        } else {
            base
        }
    }

    /// What the page behind the transcript reads as: the palette canvas, or —
    /// over a wallpaper — that canvas composited with the picture.
    ///
    /// Edge fades end here. A fade has to hide the content it covers, so it
    /// cannot be translucent; ending it on `background` printed a band of bare
    /// canvas across the picture wherever the page carried any of it.
    pub fn page_appearance(self) -> Hsla {
        if self.wallpaper.active {
            self.wallpaper.page.unwrap_or(self.background)
        } else {
            self.background
        }
    }

    /// The fill of the sidebar and the main column. Hero-only wallpaper leaves
    /// the sidebar opaque; full-window mode makes both translucent.
    pub fn panel_fill(self, base: Hsla) -> Hsla {
        if self.wallpaper.active && self.wallpaper.full_window {
            base.opacity(self.wallpaper.panel_alpha)
        } else {
            base
        }
    }

    /// Scale an interface text size by the UI font size setting, the way
    /// rems resolve against the UI font size (`ui_font_size /
    /// DEFAULT_UI_FONT_SIZE`). Chrome sizes are authored at the 14px default,
    /// so at the default setting this resolves to the authored pixel value.
    /// Whether motion should be suppressed.
    ///
    /// The one resolution point: [`MotionPreference::suppresses_motion`] reads
    /// the three-way choice against the cached OS preference. A surface reads
    /// this, never `ui.motion`, so the policy cannot be half-honoured.
    pub fn reduce_motion(self) -> bool {
        self.ui
            .motion
            .suppresses_motion(OS_REDUCE_MOTION.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn ui_px(&self, value: f32) -> Pixels {
        px(value * (self.ui.ui_font_size / DEFAULT_UI_FONT_SIZE))
    }

    /// Scale an editor-surface size (code blocks, diffs) by the Editor font
    /// size setting (`editor_font_size / 13`, the default).
    pub fn code_px(&self, value: f32) -> Pixels {
        px(value * (self.ui.editor_font_size / 13.))
    }

    /// Scale a terminal/tool-output size by the Terminal font size setting
    /// (`terminal_font_size / 13`, the default).
    pub fn term_px(&self, value: f32) -> Pixels {
        px(value * (self.ui.terminal_font_size / 13.))
    }

    /// Paint color for one syntax token, shared by transcript code blocks
    /// and the review diff so both read as the same editor. Each palette
    /// carries its own `syn_*` colors (so a ported editor theme keeps its
    /// syntax identity); comments are explicitly legible on the code wash.
    pub fn token_color(self, class: TokenClass) -> Hsla {
        match class {
            TokenClass::Keyword => self.accent_text,
            TokenClass::Literal => self.syn_literal,
            TokenClass::String => self.syn_string,
            TokenClass::Comment => self.syn_comment,
            TokenClass::Number => self.syn_number,
            TokenClass::Type => self.syn_type,
            TokenClass::Function => self.syn_function,
            TokenClass::Meta => self.syn_meta,
            // Terminal vocabulary: command, flag, path, control operator.
            TokenClass::Command => self.accent_text,
            TokenClass::Flag => self.syn_number,
            TokenClass::Path => self.text_primary,
            TokenClass::Operator => self.syn_operator,
            TokenClass::Added => self.success,
            TokenClass::Removed => self.error,
        }
    }

    /// Paint color for a `/command` token in the composer. Commands are
    /// actions, so they take the readable accent foreground — the role
    /// terminal command words and syntax keywords already carry.
    pub fn mention_command(self) -> Hsla {
        self.accent_text
    }

    /// Paint color for an `@file` mention in the composer. Files take the
    /// accent's complement, so an `@reference` never reads as a `/command`
    /// while still riding the palette's tuned chroma and lightness.
    pub fn mention_file(self) -> Hsla {
        if self.accent_text.s < 0.15 {
            return self.accent_text.opacity(0.7);
        }
        let mut color = self.accent_text;
        color.h = (color.h + 0.5).fract();
        color.s = color.s.max(0.5);
        color
    }

    /// Build a full [`Theme`] from its appearance + raw palette tokens.
    fn build(mode: ThemeMode, ui: UiPrefs, id: ThemeId, p: Palette) -> Self {
        let text = hex(p.text);
        let accent = hex(p.accent);
        let (wash, wash_strong, border_strong, contact) = match mode {
            ThemeMode::Dark => (0.05, 0.09, 0.14, 0.32),
            ThemeMode::Light => (0.06, 0.10, 0.16, 0.10),
        };
        Self {
            theme_id: id,
            mode,
            ui,
            wallpaper: SurfaceTreatment::OPAQUE,
            background: hex(p.background),
            surface: hex(p.surface),
            surface_secondary: hex(p.surface_secondary),
            surface_elevated: hex(p.elevated),
            surface_hover: hex(p.hover),
            surface_active: hex(p.active),
            border: hex(p.border),
            border_subtle: hex(p.border_subtle),
            text_primary: text,
            text_secondary: hex(p.text_secondary),
            text_muted: hex(p.text_muted),
            text_disabled: hex(p.text_disabled),
            accent,
            accent_hover: hex(p.accent_hover),
            accent_pressed: hex(p.accent_pressed),
            accent_fg: hex(p.accent_fg),
            accent_text: hex(p.accent_text),
            surface_selected: hex(p.selected_surface),
            selection: hex(p.selection),
            selection_fg: hex(p.selection_fg),
            focus_ring: hex(p.focus_ring),
            action: hex(p.action),
            action_hover: hex(p.action_hover),
            action_pressed: hex(p.action_pressed),
            action_fg: hex(p.action_fg),
            success: hex(p.success),
            warning: hex(p.warning),
            error: hex(p.error),
            error_hover: hex(p.error_hover),
            error_fg: hex(p.error_fg),
            info: hex(p.info),
            toggle_knob: match mode {
                ThemeMode::Light => hex(0xFFFFFF),
                ThemeMode::Dark => text,
            },
            overlay: text.opacity(wash),
            overlay_strong: text.opacity(wash_strong),
            border_strong: text.opacity(border_strong),
            assistant_text: hex(p.assistant_text),
            code_bg: hex(p.code_bg),
            code_text: hex(p.code_text),
            syn_string: hex(p.syn_string),
            syn_number: hex(p.syn_number),
            syn_function: hex(p.syn_function),
            syn_type: hex(p.syn_type),
            syn_comment: hex(p.syn_comment),
            syn_literal: hex(p.syn_literal),
            syn_meta: hex(p.syn_meta),
            syn_operator: hex(p.syn_operator),
            inline_code_bg: accent.opacity(0.10),
            shadow_contact: hsla(0., 0., 0., contact),
        }
    }

    /// Soft lift for the floating composer: one tight contact layer. The
    /// hairline border carries definition, so no wide ambient here (a
    /// border under a broad shadow reads as a ghost card).
    pub fn composer_shadow(self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.shadow_contact,
            offset: point(px(0.), px(2.)),
            blur_radius: px(10.),
            spread_radius: px(-3.),
        }]
    }

    /// Backdrop dim under a floating search surface (command palette):
    /// present enough to separate the card from the page, light enough that
    /// the workspace still reads through.
    pub fn scrim(self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(0., 0., 0., 0.26),
            ThemeMode::Light => hsla(0., 0., 0., 0.14),
        }
    }

    /// Backdrop dim under a blocking modal (extension dialogs, custom-UI
    /// surfaces, the update prompt): a step stronger than [`Self::scrim`]
    /// because a modal *must* read as the only live layer.
    pub fn scrim_modal(self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(0., 0., 0., 0.32),
            ThemeMode::Light => hsla(0., 0., 0., 0.18),
        }
    }

    /// Backdrop dim under the image lightbox: near-opaque, so a viewed
    /// attachment is what the eye lands on, not the transcript behind it.
    pub fn scrim_media(self) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(0., 0., 0., 0.72),
            ThemeMode::Light => hsla(0., 0., 0., 0.6),
        }
    }
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn persist_path() -> PathBuf {
    crate::platform::home_dir().join(".orbit-pi").join("theme")
}

/// Install the persisted appearance (System by default) and font preferences.
pub fn init(cx: &mut App) {
    refresh_os_display_prefs();
    crate::wallpaper::init();
    let prefs = AppearancePrefs::load();
    cx.set_global(prefs);
    rebuild_theme_with_ui(cx, UiPrefs::load());
    let prefs = FontPrefs::load();
    *UI_FONT_FAMILY
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = prefs.ui_font_family;
    *CODE_FONT_FAMILY
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = prefs.code_font_family;
}

/// Rebuild the active theme from the persisted appearance, the supplied UI
/// preferences, and the wallpaper treatment. Centralised so a palette change,
/// an accent extraction, and a wallpaper opacity change all land on the same
/// base palette instead of stacking overrides on an already-decorated theme.
pub fn rebuild_theme_with_ui(cx: &mut App, ui: UiPrefs) {
    let system = cx.window_appearance();
    rebuild_theme_for(cx, ui, system);
}

/// Rebuild using the current UI preferences.
pub fn rebuild_theme(cx: &mut App) {
    let ui = get(cx).ui;
    rebuild_theme_with_ui(cx, ui);
}

fn rebuild_theme_for(cx: &mut App, ui: UiPrefs, system: gpui::WindowAppearance) {
    let prefs = appearance_prefs(cx);
    let id = prefs.resolve(system);
    let theme = prefs.apply(Theme::for_id(id).with_ui(ui));
    let theme = crate::wallpaper::decorate(theme);
    cx.set_global(theme);
    // The window follows the theme: see-through for the Desktop background,
    // opaque otherwise. Deferred, because a rebuild can run inside a window's
    // own update, where that window cannot be updated again.
    let appearance = window_background(theme);
    cx.defer(move |cx| {
        for window in cx.windows() {
            window
                .update(cx, |_, window, _| {
                    window.set_background_appearance(appearance)
                })
                .ok();
        }
    });
}

/// What the compositor puts behind the window for `theme`: the frosted
/// desktop while the Desktop background is in effect, opaque otherwise.
pub fn window_background(theme: Theme) -> gpui::WindowBackgroundAppearance {
    if theme.wallpaper.desktop {
        gpui::WindowBackgroundAppearance::Blurred
    } else {
        gpui::WindowBackgroundAppearance::Opaque
    }
}

/// Current theme. Panics if [`init`] has not run.
pub fn get(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

/// Whether the user asked to reduce motion. Looping animations should render
/// static when this is true.
pub fn reduce_motion(cx: &App) -> bool {
    get(cx).ui.motion.suppresses_motion(os_reduce_motion())
}

/// The operating system's Reduce Motion preference, cached because it is read
/// on every frame's worth of render calls and changes only when the user leaves
/// the app to change it.
static OS_REDUCE_MOTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Re-read the OS preference. Called at launch and whenever a window becomes
/// active: a user who changes the setting returns to a window, which is when it
/// needs to be true again.
pub fn refresh_os_reduce_motion() {
    OS_REDUCE_MOTION.store(
        crate::platform::os_reduce_motion(),
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub fn os_reduce_motion() -> bool {
    OS_REDUCE_MOTION.load(std::sync::atomic::Ordering::Relaxed)
}

/// The OS Reduce Transparency / Increase Contrast preference, cached like
/// [`OS_REDUCE_MOTION`] and refreshed with it.
static OS_REDUCE_TRANSPARENCY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Re-read both OS display preferences that change how surfaces paint.
/// Called at launch and whenever a window becomes active.
pub fn refresh_os_display_prefs() {
    refresh_os_reduce_motion();
    OS_REDUCE_TRANSPARENCY.store(
        crate::platform::os_reduce_transparency(),
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub fn os_reduce_transparency() -> bool {
    OS_REDUCE_TRANSPARENCY.load(std::sync::atomic::Ordering::Relaxed)
}

/// Set the cached OS preference directly. Tests only: the real value comes
/// from the platform read.
#[cfg(test)]
pub fn set_os_reduce_motion_for_test(wants: bool) {
    OS_REDUCE_MOTION.store(wants, std::sync::atomic::Ordering::Relaxed);
}

/// Apply new UI / code font families to the statics and persist them.
pub fn set_font_prefs(prefs: FontPrefs) {
    *UI_FONT_FAMILY
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = prefs.ui_font_family.clone();
    *CODE_FONT_FAMILY
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = prefs.code_font_family.clone();
    prefs.persist();
}

/// Apply new UI customization (language / font sizes), persist it, and
/// notify global observers — every paint site reads sizes through the
/// theme, so the change is live.
pub fn set_ui_prefs(cx: &mut App, ui: UiPrefs) {
    let previous = get(cx).ui;
    if previous == ui {
        return;
    }
    // Adopt the new locale before the theme global changes so the repaint
    // driven by that change already reads the right strings, then rebuild
    // the native menu bar (which only GPUI can refresh).
    crate::i18n::set_language(ui.language);
    crate::set_app_menus(cx);
    ui.persist();
    rebuild_theme_with_ui(cx, ui);
    // The tray menu is native too: a language or close-policy change
    // reaches it here.
    crate::main_window::sync_tray(cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole Reduce Motion policy is one function, and every surface
    /// reaches it through `Theme::reduce_motion`. This is the gate the motion
    /// plan's P2 names.
    #[test]
    fn the_motion_preference_resolves_in_one_place() {
        // `System` follows the OS in both directions.
        assert!(!MotionPreference::System.suppresses_motion(false));
        assert!(MotionPreference::System.suppresses_motion(true));
        // `Reduced` suppresses whatever the OS says…
        assert!(MotionPreference::Reduced.suppresses_motion(false));
        assert!(MotionPreference::Reduced.suppresses_motion(true));
        // …and `Full` animates whatever the OS says, so an app-level choice is
        // never silently overruled.
        assert!(!MotionPreference::Full.suppresses_motion(false));
        assert!(!MotionPreference::Full.suppresses_motion(true));

        // The string form is what `ui.json` stores, so it has to round-trip.
        for preference in MotionPreference::ALL {
            assert_eq!(
                MotionPreference::parse(preference.as_str()),
                Some(preference)
            );
        }
        assert_eq!(MotionPreference::parse("nonsense"), None);
    }

    /// A `ui.json` written before the three-way preference existed must keep
    /// the choice the user made, and a downgrade must still see it.
    #[test]
    fn a_legacy_reduce_motion_file_migrates_to_the_preference() {
        let on = UiPrefs::from_value(&serde_json::json!({"reduce_motion": true}));
        assert_eq!(on.motion, MotionPreference::Reduced);
        let off = UiPrefs::from_value(&serde_json::json!({"reduce_motion": false}));
        assert_eq!(off.motion, MotionPreference::System);
        // The new key wins when both are present, and the default is `System`.
        let both = UiPrefs::from_value(&serde_json::json!({
            "motion": "full",
            "reduce_motion": true,
        }));
        assert_eq!(both.motion, MotionPreference::Full);
        assert_eq!(
            UiPrefs::from_value(&serde_json::json!({})).motion,
            MotionPreference::System
        );

        // Both keys are written for one release: the old build reads the bool,
        // the new one reads the preference.
        let written = UiPrefs {
            motion: MotionPreference::Reduced,
            ..UiPrefs::default()
        }
        .to_value();
        assert_eq!(written["motion"], serde_json::json!("reduced"));
        assert_eq!(written["reduce_motion"], serde_json::json!(true));
        let full = UiPrefs {
            motion: MotionPreference::Full,
            ..UiPrefs::default()
        }
        .to_value();
        assert_eq!(full["reduce_motion"], serde_json::json!(false));
    }

    #[test]
    fn orbit_onyx_accepts_the_previous_theme_key() {
        assert_eq!(ThemeId::parse("linear"), Some(ThemeId::OrbitOnyx));
        assert_eq!(ThemeId::parse("orbit-onyx"), Some(ThemeId::OrbitOnyx));
        assert_eq!(ThemeId::OrbitOnyx.as_str(), "orbit-onyx");
    }

    #[test]
    fn orbit_onyx_keeps_its_reference_colors() {
        let p = palette(ThemeId::OrbitOnyx);
        assert_eq!(p.background, 0x010102);
        assert_eq!(p.border, 0x23252A);
        assert_eq!(p.text, 0xF7F8F8);
        assert_eq!(p.text_secondary, 0xD0D6E0);
        assert_eq!(p.text_disabled, 0x62666D);
        assert_eq!(p.action, 0x5E6AD2);
        assert_eq!(p.accent, 0x828FFF);
        assert_eq!(p.focus_ring, 0x5E69D1);
        assert_eq!(p.success, 0x27A644);
    }

    #[test]
    fn parse_theme_id() {
        assert_eq!(ThemeId::parse("orbit"), Some(ThemeId::Orbit));
        assert_eq!(ThemeId::parse("orbit-light"), Some(ThemeId::OrbitLight));
        assert_eq!(ThemeId::parse("system"), None);
        assert_eq!(ThemeId::Flexoki.as_str(), "flexoki");
        assert_eq!(ThemeId::Flexoki.appearance(), ThemeMode::Dark);
        // Legacy theme names map onto Orbit / Orbit Light.
        assert_eq!(ThemeId::parse("dark"), Some(ThemeId::Orbit));
        assert_eq!(ThemeId::parse("light"), Some(ThemeId::OrbitLight));
        assert_eq!(ThemeId::parse("one-dark"), Some(ThemeId::Orbit));
        assert_eq!(ThemeId::parse("zedokai"), Some(ThemeId::Orbit));
        assert_eq!(ThemeId::parse("flexoki-dark"), Some(ThemeId::Flexoki));
        assert_eq!(ThemeId::parse("flexoki"), Some(ThemeId::Flexoki));
        assert_eq!(ThemeId::parse("flexoki-light"), Some(ThemeId::FlexokiLight));
        // Orbit-family keys.
        assert_eq!(ThemeId::parse("orbit-paper"), Some(ThemeId::OrbitPaper));
        assert_eq!(
            ThemeId::parse("orbit-contrast"),
            Some(ThemeId::OrbitContrast)
        );
        assert_eq!(ThemeId::parse("orbit-darker"), Some(ThemeId::OrbitDarker));
        assert_eq!(ThemeId::OrbitDarker.as_str(), "orbit-darker");
        assert_eq!(ThemeId::OrbitDarker.appearance(), ThemeMode::Dark);
        assert_eq!(ThemeId::parse("orbit-cobalt"), Some(ThemeId::OrbitCobalt));
        // The pre-rename key and the palette's origin still load.
        assert_eq!(ThemeId::parse("orbit-minimal"), Some(ThemeId::OrbitCobalt));
        assert_eq!(ThemeId::parse("codex"), Some(ThemeId::OrbitCobalt));
        assert_eq!(ThemeId::OrbitCobalt.as_str(), "orbit-cobalt");
        assert_eq!(ThemeId::parse("operational"), Some(ThemeId::Operational));
        assert_eq!(
            ThemeId::parse("operational-dark"),
            Some(ThemeId::Operational)
        );
        assert_eq!(
            ThemeId::parse("operational-light"),
            Some(ThemeId::OperationalLight)
        );
        assert_eq!(ThemeId::Operational.as_str(), "operational");
        assert_eq!(ThemeId::OperationalLight.as_str(), "operational-light");
        // Retired editor themes still load: dark onto Orbit, light onto Orbit
        // Light.
        assert_eq!(ThemeId::parse("dracula"), Some(ThemeId::Orbit));
        assert_eq!(ThemeId::parse("nord"), Some(ThemeId::Orbit));
        assert_eq!(ThemeId::parse("catppuccin-mocha"), Some(ThemeId::Orbit));
        assert_eq!(ThemeId::parse("one-light"), Some(ThemeId::OrbitLight));
        assert_eq!(ThemeId::parse("nord-snow-storm"), Some(ThemeId::OrbitLight));
        assert_eq!(ThemeId::parse("tokyo-night-day"), Some(ThemeId::OrbitLight));
        // Every selectable theme round-trips through its persisted key.
        for id in ThemeId::ALL {
            assert_eq!(ThemeId::parse(id.as_str()), Some(id));
        }
    }

    /// Composer mention tokens stay legible and distinct from each other in
    /// every palette, including the monochrome ones (Ashwood, Mono) where the
    /// split is by ink rather than hue.
    #[test]
    fn mention_token_colors_are_distinct_across_palettes() {
        for id in ThemeId::ALL {
            let theme = Theme::for_id(id);
            let command = theme.mention_command();
            let file = theme.mention_file();
            assert!(
                command != file,
                "mention colors collide in {id:?}: {command:?}"
            );
            assert!(command.a > 0., "command token is transparent in {id:?}");
            assert!(file.a > 0., "file token is transparent in {id:?}");
        }
    }

    /// The toggle knob must read on both the accent (on) and the raised track
    /// (off) in every palette. Light mode used `text` — a near-black dot on
    /// the pale track — so the knob is its own light token there.
    #[test]
    fn toggle_knob_stays_light_on_light_tracks() {
        for id in ThemeId::ALL {
            let theme = Theme::for_id(id);
            match theme.mode {
                ThemeMode::Light => assert!(
                    theme.toggle_knob.l > theme.surface_elevated.l,
                    "toggle knob is not lighter than the off track in {id:?}"
                ),
                ThemeMode::Dark => assert_eq!(
                    theme.toggle_knob, theme.text_primary,
                    "dark toggle knob drifted in {id:?}"
                ),
            }
        }
    }

    /// Every shipped palette is selectable under its name.
    #[test]
    fn theme_catalog_labels() {
        let labels: Vec<&str> = ThemeId::ALL.iter().map(|id| id.label()).collect();
        assert_eq!(
            labels,
            vec![
                "HIQ",
                "Orbit Darker",
                "Orbit Cobalt",
                "Orbit Azure",
                "Flexoki",
                "Orbit Onyx",
                "Operational",
                "Orbit Light",
                "Orbit Azure Light",
                "Orbit Paper",
                "Orbit Contrast",
                "Flexoki Light",
                "Operational Light",
            ]
        );
    }

    fn rel_lum(v: u32) -> f64 {
        let f = |c: u32| {
            let c = c as f64 / 255.;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f((v >> 16) & 0xff) + 0.7152 * f((v >> 8) & 0xff) + 0.0722 * f(v & 0xff)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (l1, l2) = (rel_lum(a), rel_lum(b));
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// A built theme's ink against a built theme's surface. The palette tests
    /// below use the raw hex `Palette`; a color *derived* at build time (the
    /// sidebar's accent-leaning project ink) can only be checked on the resolved
    /// `Theme`.
    fn theme_contrast(ink: Hsla, surface: Hsla) -> f64 {
        let lum = |color: Hsla| {
            let to_lin = |v: f32| -> f64 {
                let v = v.clamp(0.0, 1.0) as f64;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            let rgba = gpui::Rgba::from(color);
            0.2126 * to_lin(rgba.r) + 0.7152 * to_lin(rgba.g) + 0.0722 * to_lin(rgba.b)
        };
        let (l1, l2) = (lum(ink), lum(surface));
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// The sidebar's project ink is derived, not authored: primary ink leaned
    /// toward the accent. Both inputs clear AA, and a shortest-arc blend of two
    /// inks lands between them, so the derived name ink must clear AA too — on
    /// the sidebar surface and on the hover pill it is painted over.
    #[test]
    fn the_project_name_ink_stays_readable_in_every_palette() {
        for id in ThemeId::ALL {
            let theme = Theme::for_id(id);
            let ink = crate::workspace_mark::default_label_ink(&theme);
            // Untinted is the common case; a tinted project is the user's own
            // choice and is checked against the same floor.
            for (label, ink) in [
                ("untinted", ink),
                (
                    "tinted",
                    crate::workspace_mark::label_ink(&theme, Some("accent")),
                ),
            ] {
                for (surface_label, surface) in
                    [("sidebar", theme.surface), ("hover", theme.surface_hover)]
                {
                    let ratio = theme_contrast(ink, surface);
                    assert!(
                        ratio >= 4.5,
                        "{id:?}: {label} project name on {surface_label} is {ratio:.2}:1"
                    );
                }
            }
        }
    }

    /// Every palette must keep its foreground readable against the surfaces
    /// it is painted on. The bars are the delivered floor: ink clears AA on
    /// the canvas, the accent stays legible as text (`accent_text`, the role
    /// links and inline code read) rather than only as a wash, and every state
    /// pair (selected row, primary button) holds at 4.5:1.
    #[test]
    fn every_theme_has_readable_foregrounds() {
        for id in ThemeId::ALL {
            let p = palette(id);
            let c = |a, b| contrast(a, b);
            assert!(
                c(p.text, p.background) >= 7.0,
                "{id:?}: body text on canvas"
            );
            assert!(c(p.text, p.elevated) >= 4.5, "{id:?}: body text on raised");
            assert!(
                c(p.text_secondary, p.background) >= 4.0,
                "{id:?}: secondary text"
            );
            assert!(
                c(p.text_muted, p.background) >= 3.0,
                "{id:?}: tertiary/label text"
            );
            assert!(
                c(p.accent_text, p.background) >= 4.5,
                "{id:?}: accent as text"
            );
            assert!(
                c(p.selection_fg, p.selection) >= 4.5,
                "{id:?}: selected row"
            );
            assert!(c(p.action_fg, p.action) >= 4.5, "{id:?}: primary button");
            assert!(c(p.accent_fg, p.accent) >= 4.5, "{id:?}: accent fill");
            assert!(
                c(p.border, p.background) >= 1.15,
                "{id:?}: hairline vs canvas"
            );
            // Syntax must stay legible on the code wash, comments included.
            for (label, token) in [
                ("string", p.syn_string),
                ("number", p.syn_number),
                ("function", p.syn_function),
                ("type", p.syn_type),
                ("literal", p.syn_literal),
                ("meta", p.syn_meta),
                ("operator", p.syn_operator),
            ] {
                assert!(
                    c(token, p.code_bg) >= 3.5,
                    "{id:?}: syntax {label} on code wash"
                );
            }
            assert!(
                c(p.syn_comment, p.code_bg) >= 3.0,
                "{id:?}: comment on code wash"
            );
            // Status and diff colors are painted on the dark work surfaces as
            // badge dots and +/− counts. AA-large is the floor there; labels
            // ride ink, so the hue is reinforcement, never the only signal.
            // Both modes paint these on the canvas and on cards, so both are
            // held to the same floor rather than only the dark work surfaces.
            for (label, token) in [
                ("success", p.success),
                ("danger", p.error),
                ("caution", p.warning),
            ] {
                assert!(
                    c(token, p.background) >= 3.0,
                    "{id:?}: status {label} on canvas"
                );
                assert!(
                    c(token, p.elevated) >= 2.5,
                    "{id:?}: status {label} on raised"
                );
            }
            // A run's failed/cancelled badge and a deleted diff line both use
            // red; the badge's dot + label is what separates them, never the
            // hue alone. Guard the one collision that would erase that:
            // `error` (failure) must not equal `text_muted` (cancel).
            assert_ne!(
                p.error, p.text_muted,
                "{id:?}: failure red collides with the muted cancel ink"
            );
        }
    }

    /// The two default appearances ship the agreed neutral/blue design
    /// tokens. `text_muted` and the primary hover step are the two values
    /// adjusted from the first draft: the draft muted gray failed AA on
    /// elevated cards, and the draft hover blue failed AA with a white label.
    #[test]
    fn default_palettes_ship_the_agreed_tokens() {
        let dark = Theme::dark();
        let light = Theme::light();
        let expected_dark = [
            ("background", dark.background, 0x181818),
            ("surface", dark.surface, 0x1F1F1F),
            ("surface_secondary", dark.surface_secondary, 0x242424),
            ("surface_elevated", dark.surface_elevated, 0x292929),
            ("surface_hover", dark.surface_hover, 0x303030),
            ("surface_active", dark.surface_active, 0x363636),
            ("border", dark.border, 0x343434),
            ("border_subtle", dark.border_subtle, 0x292929),
            ("text_primary", dark.text_primary, 0xE5E5E5),
            ("text_secondary", dark.text_secondary, 0xA3A3A3),
            ("text_muted", dark.text_muted, 0xA1A1A1),
            ("text_disabled", dark.text_disabled, 0x606060),
            ("accent", dark.accent, 0x286CF0),
            ("accent_hover", dark.accent_hover, 0x2D6FEF),
            ("accent_pressed", dark.accent_pressed, 0x1F5DD8),
            ("selection", dark.selection, 0x2F3949),
            ("focus_ring", dark.focus_ring, 0x6EA0FF),
            ("success", dark.success, 0x4CAF86),
            ("warning", dark.warning, 0xE5AD55),
            ("error", dark.error, 0xE47478),
            ("info", dark.info, 0x65A4E8),
        ];
        for (label, actual, expected) in expected_dark {
            assert_eq!(actual, hex(expected), "dark {label}");
        }
        let expected_light = [
            ("background", light.background, 0xF5F5F5),
            ("surface", light.surface, 0xFFFFFF),
            ("surface_secondary", light.surface_secondary, 0xF8F8F8),
            ("surface_elevated", light.surface_elevated, 0xF0F0F0),
            ("surface_hover", light.surface_hover, 0xEBEBEB),
            ("surface_active", light.surface_active, 0xE2E2E2),
            ("border", light.border, 0xE5E5E5),
            ("border_subtle", light.border_subtle, 0xEEEEEE),
            ("text_primary", light.text_primary, 0x171717),
            ("text_secondary", light.text_secondary, 0x525252),
            ("text_muted", light.text_muted, 0x646464),
            ("text_disabled", light.text_disabled, 0xA3A3A3),
            ("accent", light.accent, 0x286CF0),
            ("accent_hover", light.accent_hover, 0x1F5DD8),
            ("accent_pressed", light.accent_pressed, 0x194BB5),
            ("selection", light.selection, 0xE8EEFA),
            ("focus_ring", light.focus_ring, 0x286CF0),
            ("success", light.success, 0x247A56),
            ("warning", light.warning, 0x94600D),
            ("error", light.error, 0xC03940),
            ("info", light.info, 0x2864A8),
        ];
        for (label, actual, expected) in expected_light {
            assert_eq!(actual, hex(expected), "light {label}");
        }
        // The canvas is charcoal / warm-neutral, never pure black or white.
        assert_ne!(dark.background, hex(0x000000));
        assert_ne!(light.background, hex(0xFFFFFF));
        assert_ne!(dark.text_primary, light.text_primary);
    }

    /// Every palette resolves the complete semantic vocabulary. A missing or
    /// transparent role is a defect in the palette, not in the caller.
    #[test]
    fn every_palette_exposes_the_semantic_vocabulary() {
        for id in ThemeId::ALL {
            let t = Theme::for_id(id);
            let colors = [
                ("background", t.background),
                ("surface", t.surface),
                ("surface_secondary", t.surface_secondary),
                ("surface_elevated", t.surface_elevated),
                ("surface_hover", t.surface_hover),
                ("surface_active", t.surface_active),
                ("border", t.border),
                ("border_subtle", t.border_subtle),
                ("surface_selected", t.surface_selected),
                ("text_primary", t.text_primary),
                ("text_secondary", t.text_secondary),
                ("text_muted", t.text_muted),
                ("text_disabled", t.text_disabled),
                ("accent", t.accent),
                ("accent_hover", t.accent_hover),
                ("accent_pressed", t.accent_pressed),
                ("accent_fg", t.accent_fg),
                ("accent_text", t.accent_text),
                ("selection", t.selection),
                ("selection_fg", t.selection_fg),
                ("focus_ring", t.focus_ring),
                ("action", t.action),
                ("action_hover", t.action_hover),
                ("action_pressed", t.action_pressed),
                ("action_fg", t.action_fg),
                ("success", t.success),
                ("warning", t.warning),
                ("error", t.error),
                ("error_hover", t.error_hover),
                ("error_fg", t.error_fg),
                ("info", t.info),
            ];
            for (name, color) in colors {
                assert!(color.a > 0., "{id:?}: {name} is transparent");
            }
            assert_ne!(t.selection, t.surface_active, "{id:?}: selection role");
            assert_ne!(t.text_disabled, t.text_muted, "{id:?}: disabled role");
            assert_ne!(t.accent_text, t.text_primary, "{id:?}: accent text role");
        }
    }

    /// Muted metadata is painted on cards, not only on the canvas; it must
    /// still clear AA there in every palette. The accent foreground and all
    /// three primary-button states carry the same floor.
    #[test]
    fn interactive_and_muted_foregrounds_clear_aa() {
        for id in ThemeId::ALL {
            let p = palette(id);
            let c = |a, b| contrast(a, b);
            assert!(
                c(p.text_muted, p.elevated) >= 4.5,
                "{id:?}: muted text on elevated surface"
            );
            assert!(
                c(p.accent_text, p.background) >= 4.5,
                "{id:?}: accent text on canvas"
            );
            assert!(
                c(p.accent_text, p.elevated) >= 4.5,
                "{id:?}: accent text on elevated surface"
            );
            assert!(
                c(p.accent_fg, p.accent) >= 4.5,
                "{id:?}: accent fill foreground"
            );
            assert!(
                c(p.action_fg, p.action) >= 4.5,
                "{id:?}: primary action rest state"
            );
            assert!(
                c(p.action_fg, p.action_hover) >= 4.5,
                "{id:?}: primary action hover state"
            );
            assert!(
                c(p.action_fg, p.action_pressed) >= 4.5,
                "{id:?}: primary action pressed state"
            );
            assert!(
                c(p.error_fg, p.error) >= 4.5,
                "{id:?}: error fill foreground"
            );
            assert!(
                c(p.error_fg, p.error_hover) >= 4.5,
                "{id:?}: error fill hover foreground"
            );
            assert!(
                c(p.focus_ring, p.background) >= 3.0,
                "{id:?}: focus ring on canvas"
            );
            assert!(
                c(p.focus_ring, p.elevated) >= 3.0,
                "{id:?}: focus ring on elevated surface"
            );
            // The primary-action fill is its own role (a palette may key it to
            // a neutral step rather than its accent), so its ink needs its own
            // floor. Hover is transient and not held here.
            assert!(
                c(p.action_fg, p.action) >= 4.5,
                "{id:?}: primary action rest state"
            );
        }
    }

    /// A selected row paints its metadata with `text_secondary`, never
    /// `text_muted`: the selection wash sits between the canvas and a card,
    /// where muted ink drops below AA. The same holds for the accent text on
    /// the selection wash. Guard both so a palette edit cannot silently
    /// reintroduce low-contrast metadata on the active row.
    #[test]
    fn selection_rows_keep_their_metadata_readable() {
        for id in ThemeId::ALL {
            let p = palette(id);
            let c = |a, b| contrast(a, b);
            for (label, wash) in [
                ("selection", p.selection),
                ("selected row", p.selected_surface),
            ] {
                assert!(
                    c(p.text_secondary, wash) >= 4.5,
                    "{id:?}: secondary text on the {label} wash"
                );
                assert!(
                    c(p.selection_fg, wash) >= 7.0,
                    "{id:?}: primary ink on the {label} wash"
                );
                assert!(
                    c(p.accent_text, wash) >= 4.5,
                    "{id:?}: accent text on the {label} wash"
                );
            }
        }
    }

    /// The combinations a row actually paints that the pair tests above do not
    /// cover: muted metadata on a selected or hovered row, and the assistant's
    /// ink on the canvas. Phase 9 asked for the whole matrix, not a sample.
    #[test]
    fn metadata_stays_readable_on_every_row_state() {
        for id in ThemeId::ALL {
            let p = palette(id);
            let c = |a, b| contrast(a, b);
            for (label, wash) in [
                ("hover", p.hover),
                ("active", p.active),
                ("selected row", p.selected_surface),
            ] {
                assert!(
                    c(p.text_muted, wash) >= 4.5,
                    "{id:?}: muted metadata on the {label} row"
                );
                assert!(
                    c(p.text, wash) >= 4.5,
                    "{id:?}: primary ink on the {label} row"
                );
            }
            assert!(
                c(p.assistant_text, p.background) >= 4.5,
                "{id:?}: assistant ink on the canvas"
            );
            assert!(
                c(p.code_text, p.code_bg) >= 4.5,
                "{id:?}: code ink on the code plane"
            );
            assert!(
                c(p.text_muted, p.background) >= 4.5,
                "{id:?}: muted ink on the canvas"
            );
        }
    }

    /// A state change the eye cannot see is not feedback.
    ///
    /// Every palette's interaction steps must clear a floor against the surface
    /// they replace: a hover one charcoal level above the card, or a press one
    /// level above the hover, reads as no feedback at all on a real display.
    /// The floor is the smallest step that still registers on an 8-bit ramp
    /// without turning quiet chrome into a two-tone surface.
    #[test]
    fn every_interaction_step_is_visible_on_its_surface() {
        const FLOOR: f64 = 1.045;
        for id in ThemeId::ALL {
            let p = palette(id);
            let c = |a, b| contrast(a, b);
            assert!(
                c(p.hover, p.elevated) >= FLOOR,
                "{id:?}: hover on a raised surface is only {:.3}:1",
                c(p.hover, p.elevated)
            );
            assert!(
                c(p.active, p.hover) >= FLOOR,
                "{id:?}: pressed against hover is only {:.3}:1",
                c(p.active, p.hover)
            );
            // A hovered row and an open row are different states; a palette
            // that gives both the same fill erases the difference between
            // "under the pointer" and "this is the thing".
            assert_ne!(
                p.hover, p.selected_surface,
                "{id:?}: hover and selected row share a fill"
            );
        }
    }

    /// One surface grammar for every palette: on dark, each step up the ramp is
    /// lighter than the one below (canvas → raised → hover → active); on light
    /// it is the inverse. Menus paint on `surface_elevated`, which `Theme::build`
    /// sets to the palette's raised step by construction, and the primary
    /// button always answers a hover with a visible step.
    #[test]
    fn every_theme_holds_its_surface_grammar() {
        for id in ThemeId::ALL {
            let p = palette(id);
            let l = |v: u32| rel_lum(v);
            match id.appearance() {
                ThemeMode::Dark => {
                    assert!(
                        l(p.elevated) > l(p.background),
                        "{id:?}: raised must lift off the canvas"
                    );
                    assert!(
                        l(p.elevated) >= l(p.surface),
                        "{id:?}: raised must float above the chrome plane"
                    );
                    assert!(
                        l(p.hover) >= l(p.elevated),
                        "{id:?}: hover must sit above raised"
                    );
                    assert!(
                        l(p.active) >= l(p.hover),
                        "{id:?}: active must sit above hover"
                    );
                }
                ThemeMode::Light if id == ThemeId::OperationalLight => {
                    // Operational light is paper-canvas + white panels: the
                    // raised step is the brightest plane, so it lifts off the
                    // warm canvas instead of recessing into it. The interaction
                    // steps still recess from there.
                    assert!(
                        l(p.elevated) > l(p.background),
                        "{id:?}: raised must lift off the paper canvas"
                    );
                    assert!(
                        l(p.elevated) <= l(p.surface),
                        "{id:?}: the primary panel must stay the brightest plane"
                    );
                    assert!(
                        l(p.hover) <= l(p.elevated),
                        "{id:?}: hover must recess below raised"
                    );
                    assert!(
                        l(p.active) <= l(p.hover),
                        "{id:?}: active must recess below hover"
                    );
                }
                ThemeMode::Light => {
                    assert!(
                        l(p.elevated) < l(p.background),
                        "{id:?}: raised must recess in light mode"
                    );
                    assert!(
                        l(p.elevated) <= l(p.surface),
                        "{id:?}: raised must sit below the light chrome plane"
                    );
                    assert!(
                        l(p.hover) <= l(p.elevated),
                        "{id:?}: hover must recess below raised"
                    );
                    assert!(
                        l(p.active) <= l(p.hover),
                        "{id:?}: active must recess below hover"
                    );
                }
            }
            assert_ne!(
                p.accent, p.accent_hover,
                "{id:?}: primary button hover feedback"
            );
            // The accent is the lone interactive hue; it can never double as
            // a status color or a second accent would read as state.
            assert_ne!(p.accent, p.success, "{id:?}: accent collides with success");
            assert_ne!(p.accent, p.error, "{id:?}: accent collides with error");
            assert_ne!(p.accent, p.warning, "{id:?}: accent collides with warning");
        }
    }

    /// A selected row is a step on the palette's own **neutral** ramp, never an
    /// accent-tinted wash: the row that is open reads as *raised*, not as
    /// *colored*, and the accent marks selection with ink and focus instead.
    ///
    /// It also has to hold its place on the ramp — above `hover` and below
    /// `active` in dark mode, the inverse in light, and on the raised side of
    /// `elevated` so a highlighted menu row can never recess into a hole.
    #[test]
    fn selected_rows_are_neutral_surface_steps() {
        for id in ThemeId::ALL {
            let p = palette(id);
            let l = |v: u32| rel_lum(v);
            let selected = p.selected_surface;
            assert!(
                contrast(selected, p.surface) >= 1.13
                    && contrast(selected, p.surface) > contrast(p.surface_secondary, p.surface),
                "{id:?}: selected row needs more contrast against the sidebar than the secondary surface"
            );
            let channels = [
                (selected >> 16) & 255,
                (selected >> 8) & 255,
                selected & 255,
            ];
            assert!(
                channels.iter().max().unwrap() - channels.iter().min().unwrap() <= 16,
                "{id:?}: selected row is not a neutral surface"
            );
            match id.appearance() {
                ThemeMode::Dark => {
                    assert!(
                        l(selected) >= l(p.hover),
                        "{id:?}: a selected row is dimmer than a hovered one"
                    );
                    assert!(
                        l(selected) <= l(p.active),
                        "{id:?}: a selected row outshines a pressed control"
                    );
                    assert!(
                        l(selected) >= l(p.elevated),
                        "{id:?}: a selected row recesses below a raised menu"
                    );
                }
                ThemeMode::Light => {
                    assert!(
                        l(selected) <= l(p.hover),
                        "{id:?}: a selected row is paler than a hovered one"
                    );
                    assert!(
                        l(selected) >= l(p.active),
                        "{id:?}: a selected row outshines a pressed control"
                    );
                    assert!(
                        l(selected) <= l(p.elevated),
                        "{id:?}: a selected row recesses above a raised menu"
                    );
                }
            }
        }
    }

    /// Every palette must carry a real accent hue (the composer derives
    /// `@file` by inverting it), so a grey accent is a defect.
    #[test]
    fn accent_carries_chroma() {
        for id in ThemeId::ALL {
            let accent = Theme::for_id(id).accent;
            assert!(
                accent.s > 0.05,
                "{id:?}: accent is nearly achromatic (s = {:.3})",
                accent.s
            );
        }
    }

    #[test]
    fn theme_appearance_matches_label() {
        assert_eq!(ThemeId::Orbit.appearance(), ThemeMode::Dark);
        assert_eq!(ThemeId::OrbitLight.appearance(), ThemeMode::Light);
        assert_eq!(ThemeId::OrbitPaper.appearance(), ThemeMode::Light);
        assert_eq!(ThemeId::OrbitContrast.appearance(), ThemeMode::Light);
        assert_eq!(ThemeId::OrbitDarker.appearance(), ThemeMode::Dark);
        assert_eq!(ThemeId::OrbitCobalt.appearance(), ThemeMode::Dark);
        assert_eq!(ThemeId::FlexokiLight.appearance(), ThemeMode::Light);
        assert_eq!(ThemeId::OrbitAzure.appearance(), ThemeMode::Dark);
        assert_eq!(ThemeId::OrbitAzureLight.appearance(), ThemeMode::Light);
        assert_eq!(ThemeId::Operational.appearance(), ThemeMode::Dark);
        assert_eq!(ThemeId::OperationalLight.appearance(), ThemeMode::Light);
        assert_eq!(ThemeId::Orbit.label(), "HIQ");
        assert_eq!(ThemeId::OrbitLight.label(), "Orbit Light");
        assert_eq!(ThemeId::OrbitPaper.label(), "Orbit Paper");
        assert_eq!(ThemeId::OrbitContrast.label(), "Orbit Contrast");
        assert_eq!(ThemeId::OrbitDarker.label(), "Orbit Darker");
        assert_eq!(ThemeId::OrbitCobalt.label(), "Orbit Cobalt");
        assert_eq!(ThemeId::Flexoki.label(), "Flexoki");
        assert_eq!(ThemeId::FlexokiLight.label(), "Flexoki Light");
        assert_eq!(ThemeId::OrbitAzure.label(), "Orbit Azure");
        assert_eq!(ThemeId::OrbitAzureLight.label(), "Orbit Azure Light");
        assert_eq!(ThemeId::Operational.label(), "Operational");
        assert_eq!(ThemeId::OperationalLight.label(), "Operational Light");
        // The reverted default is the ember identity; Azure is the blue design.
        assert_eq!(
            Theme::for_id(ThemeId::Orbit).accent,
            hex(0xE2795B),
            "Orbit keeps its ember accent"
        );
        assert_eq!(
            Theme::for_id(ThemeId::OrbitAzure).accent,
            hex(0x286CF0),
            "Orbit Azure keeps the blue accent"
        );
    }

    /// Flexoki is ported, so it keeps its own syntax colors rather than
    /// borrowing Orbit's semantic green/amber reuse. If the two ever collapse
    /// onto the same tokens, the theme has lost what makes it Flexoki.
    #[test]
    fn flexoki_keeps_its_own_syntax_palette() {
        let flexoki = Theme::for_id(ThemeId::Flexoki);
        let orbit = Theme::dark();
        assert_eq!(flexoki.mode, ThemeMode::Dark);
        assert_ne!(
            flexoki.token_color(TokenClass::String),
            orbit.token_color(TokenClass::String)
        );
        assert_eq!(flexoki.token_color(TokenClass::String), hex(0x3AA99F));
        assert_eq!(flexoki.token_color(TokenClass::Function), hex(0xDA702C));
    }

    #[test]
    fn parse_language() {
        assert_eq!(Language::parse("system"), Some(Language::System));
        assert_eq!(Language::parse("en"), Some(Language::English));
        assert_eq!(Language::parse("zh-CN"), Some(Language::SimplifiedChinese));
        assert_eq!(Language::parse("fr"), Some(Language::French));
        assert_eq!(Language::parse("xx"), None);
        assert_eq!(Language::English.label(), "English");
    }

    #[test]
    fn ui_prefs_parse_rejects_out_of_range_sizes() {
        use serde_json::json;
        let prefs = UiPrefs::from_value(&json!({
            "language": "en",
            "ui_font_size": 500,
            "terminal_font_size": 15,
            "editor_font_size": 12,
            "spacing_density": 100,
        }));
        // 500px isn't selectable — falls back to the default; the rest apply.
        assert_eq!(prefs.language, Language::English);
        assert_eq!(prefs.ui_font_size, 14.);
        assert_eq!(prefs.terminal_font_size, 15.);
        assert_eq!(prefs.editor_font_size, 12.);
        assert_eq!(prefs.spacing_density, 100);
        // Malformed payload → all defaults.
        assert_eq!(
            UiPrefs::from_value(&json!({"language": 3})),
            UiPrefs::default()
        );
        // Legacy percentage / px keys migrate onto the px scales.
        let legacy = UiPrefs::from_value(&json!({
            "interface_scale": 115,
            "code_font_size": 15,
        }));
        assert_eq!(legacy.ui_font_size, 16.);
        assert_eq!(legacy.editor_font_size, 15.);
    }

    #[test]
    fn a_saved_corner_rounding_is_ignored_and_dropped() {
        // The setting was removed; a prefs file written by an older build
        // still loads, and the next save no longer carries the key.
        let prefs = UiPrefs::from_value(&serde_json::json!({
            "corner_rounding": 4,
            "spacing_density": 110,
        }));
        assert_eq!(
            prefs.spacing_density, 110,
            "the rest of the file still loads"
        );
        assert!(prefs.to_value().get("corner_rounding").is_none());
    }

    #[test]
    fn close_behavior_round_trips_and_defaults_per_platform() {
        assert_eq!(
            UiPrefs::default().close_behavior,
            crate::tray::CloseBehavior::platform_default()
        );
        for behavior in [
            crate::tray::CloseBehavior::HideToTray,
            crate::tray::CloseBehavior::Quit,
        ] {
            let prefs = UiPrefs {
                close_behavior: behavior,
                ..UiPrefs::default()
            };
            assert_eq!(
                UiPrefs::from_value(&prefs.to_value()).close_behavior,
                behavior
            );
        }
        assert_eq!(
            UiPrefs::from_value(&serde_json::json!({"close_behavior": "minimize"})).close_behavior,
            crate::tray::CloseBehavior::platform_default(),
            "an unknown value keeps the platform default"
        );
    }

    #[test]
    fn composer_send_mode_round_trips_in_ui_prefs() {
        use crate::composer_send::SendMode;
        for mode in [SendMode::FollowUp, SendMode::Steer] {
            let prefs = UiPrefs {
                composer_send_mode: mode,
                language: Language::French,
                ui_font_size: 16.,
                ..UiPrefs::default()
            };
            let json = prefs.to_value().to_string();
            assert_eq!(
                UiPrefs::from_value(&serde_json::from_str(&json).unwrap()),
                prefs
            );
        }
    }

    #[test]
    fn composer_send_mode_missing_or_invalid_keeps_legacy_default() {
        use crate::composer_send::SendMode;
        for value in [
            serde_json::json!({}),
            serde_json::json!({"composer_send_mode": "unknown"}),
            serde_json::json!({"composer_send_mode": 42}),
            serde_json::json!({"composer_send_mode": null}),
        ] {
            assert_eq!(
                UiPrefs::from_value(&value).composer_send_mode,
                SendMode::FollowUp
            );
        }
    }

    #[test]
    fn font_scale_helpers() {
        fn close(a: Pixels, b: Pixels) -> bool {
            (f32::from(a) - f32::from(b)).abs() < 0.01
        }
        let mut theme = Theme::dark();
        // Defaults are unscaled.
        assert_eq!(theme.ui_px(14.), px(14.));
        assert_eq!(theme.code_px(13.), px(13.));
        assert_eq!(theme.term_px(13.), px(13.));
        theme.ui.ui_font_size = 18.;
        theme.ui.editor_font_size = 11.;
        theme.ui.terminal_font_size = 15.;
        theme.ui.spacing_density = 75;
        assert_eq!(theme.ui_px(14.), px(18.));
        assert!(close(theme.code_px(13.), px(11.)));
        assert!(close(theme.term_px(13.), px(15.)));
        // A palette switch carries UI customization over.
        let light = Theme::for_id(ThemeId::OrbitLight).with_ui(theme.ui);
        assert_eq!(light.theme_id, ThemeId::OrbitLight);
        assert_eq!(light.ui, theme.ui);
    }

    #[test]
    fn glass_needs_a_wallpaper_and_the_setting() {
        let theme = Theme::dark();
        assert_eq!(
            theme.glass_sigma(),
            None,
            "no wallpaper means nothing to frost"
        );

        let treatment = SurfaceTreatment {
            active: true,
            glass: true,
            ..SurfaceTreatment::OPAQUE
        };
        assert_eq!(
            theme.with_wallpaper(treatment).glass_sigma(),
            Some(GLASS_BLUR)
        );

        let off = SurfaceTreatment {
            glass: false,
            ..treatment
        };
        assert_eq!(theme.with_wallpaper(off).glass_sigma(), None);
    }

    #[test]
    fn pages_are_glass_only_over_a_full_window_wallpaper() {
        let theme = Theme::dark();
        let base = theme.surface_elevated;
        // No wallpaper: every page surface is the palette's own opaque fill.
        assert!(!theme.page_glass());
        assert_eq!(theme.page_canvas(), theme.background);
        assert_eq!(theme.page_fill(base), base);
        assert_eq!(theme.for_page().glass_sigma(), None);

        let full = theme.with_wallpaper(SurfaceTreatment {
            active: true,
            full_window: true,
            glass: true,
            card_alpha: 0.7,
            ..SurfaceTreatment::OPAQUE
        });
        assert!(full.page_glass());
        assert_eq!(full.page_canvas(), gpui::transparent_black());
        assert_eq!(full.page_fill(base), base.opacity(0.7));
        assert_eq!(full.for_page().glass_sigma(), Some(GLASS_BLUR));

        // Hero wallpaper is only behind the new-task page: a page stays opaque
        // and never asks for a blur over a flat canvas.
        let hero = theme.with_wallpaper(SurfaceTreatment {
            full_window: false,
            ..full.wallpaper
        });
        assert!(!hero.page_glass());
        assert_eq!(hero.page_canvas(), hero.background);
        assert_eq!(hero.page_fill(base), base);
        assert_eq!(hero.for_page().glass_sigma(), None);
    }

    #[test]
    fn floating_glass_frosts_dark_palettes_without_a_wallpaper() {
        let supported = gpui::backdrop_blur_supported();
        for id in ThemeId::ALL {
            let theme = Theme::for_id(id);
            let base = theme.surface_elevated;
            let expect =
                (theme.mode == ThemeMode::Dark && supported).then_some(FLOATING_GLASS_BLUR);
            assert_eq!(theme.floating_glass_sigma_with(false), expect, "{id:?}");
            assert_eq!(
                theme.glass_sigma(),
                None,
                "{id:?}: panes stay wallpaper-only"
            );
            let fill = theme.floating_fill_with(base, false);
            if expect.is_some() {
                assert_eq!(
                    fill,
                    base.opacity(theme.floating_glass_alpha(base)),
                    "{id:?}"
                );
            } else {
                assert_eq!(fill, base, "{id:?}: light palettes keep the opaque card");
            }

            // Reduce Transparency / Increase Contrast restores the solid card.
            assert_eq!(theme.floating_glass_sigma_with(true), None, "{id:?}");
            assert_eq!(theme.floating_fill_with(base, true), base, "{id:?}");
        }
    }

    #[test]
    fn hairlines_are_the_palette_edge_until_a_wallpaper_shows_through() {
        for id in ThemeId::ALL {
            let theme = Theme::for_id(id);
            // No wallpaper: exactly the palette's own opaque steps.
            assert_eq!(theme.hairline(), theme.border, "{id:?}");
            assert_eq!(theme.hairline_subtle(), theme.border_subtle, "{id:?}");
            // Over the wallpaper: ink at alpha, so the edge takes the colour of
            // the picture behind it instead of printing an opaque outline.
            let glass = theme.with_wallpaper(SurfaceTreatment {
                active: true,
                ..SurfaceTreatment::OPAQUE
            });
            assert_eq!(glass.hairline(), theme.overlay_strong, "{id:?}");
            assert_eq!(glass.hairline_subtle(), theme.overlay, "{id:?}");
            assert!(
                glass.hairline().a < 1. && glass.hairline_subtle().a < 1.,
                "{id:?}"
            );
            // The quiet rule stays quieter than the seam.
            assert!(glass.hairline_subtle().a < glass.hairline().a, "{id:?}");
        }
    }

    #[test]
    fn floating_glass_over_a_wallpaper_follows_the_wallpaper_contract() {
        let theme = Theme::dark();
        let base = theme.surface_elevated;
        let glass = SurfaceTreatment {
            active: true,
            glass: true,
            card_alpha: 0.6,
            ..SurfaceTreatment::OPAQUE
        };
        let frosted = theme.with_wallpaper(glass);
        assert_eq!(frosted.floating_glass_sigma_with(false), Some(GLASS_BLUR));
        assert_eq!(frosted.floating_fill_with(base, false), base.opacity(0.6));

        // The Glass panes setting still turns floating frost off.
        let off = theme.with_wallpaper(SurfaceTreatment {
            glass: false,
            ..glass
        });
        assert_eq!(off.floating_glass_sigma_with(false), None);
        assert_eq!(off.floating_fill_with(base, false), base.opacity(0.6));
    }

    #[test]
    fn inspector_glass_frosts_where_floating_glass_does() {
        let supported = gpui::backdrop_blur_supported();
        for id in ThemeId::ALL {
            let theme = Theme::for_id(id);
            let card = theme.surface_secondary;
            let code = theme.code_bg;
            if theme.mode == ThemeMode::Dark && supported {
                assert_eq!(
                    theme.inspector_fill_with(card, false),
                    card.opacity(theme.floating_glass_alpha(card)),
                    "{id:?}"
                );
                assert_eq!(
                    theme.inspector_well_with(code, false),
                    code.opacity(theme.floating_glass_alpha(code)),
                    "{id:?}: the code well sits at its own contrast floor"
                );
            } else {
                assert_eq!(theme.inspector_fill_with(card, false), card, "{id:?}");
                assert_eq!(theme.inspector_well_with(code, false), code, "{id:?}");
            }
            // Reduce Transparency / Increase Contrast: the opaque card.
            assert_eq!(theme.inspector_fill_with(card, true), card, "{id:?}");
            assert_eq!(theme.inspector_well_with(code, true), code, "{id:?}");
        }
    }

    #[test]
    fn inspector_glass_over_a_wallpaper_follows_the_wallpaper_contract() {
        let theme = Theme::dark();
        let card = theme.surface_secondary;
        let code = theme.code_bg;
        let glass = SurfaceTreatment {
            active: true,
            glass: true,
            card_alpha: 0.3,
            ..SurfaceTreatment::OPAQUE
        };
        let frosted = theme.with_wallpaper(glass);
        assert_eq!(frosted.inspector_fill_with(card, false), card.opacity(0.3));
        // The well never drops below its contrast floor, however clear the
        // user sets the cards.
        let floor = frosted.floating_glass_alpha(code);
        assert_eq!(
            frosted.inspector_well_with(code, false),
            code.opacity(floor.max(0.3))
        );

        // Glass panes off: an opaque card over the picture, never an
        // unblurred translucent one.
        let off = theme.with_wallpaper(SurfaceTreatment {
            glass: false,
            ..glass
        });
        assert_eq!(off.inspector_fill_with(card, false), card);
        assert_eq!(off.inspector_well_with(code, false), code);
    }

    #[test]
    fn docks_are_glass_only_where_something_frosts_behind_them() {
        let theme = Theme::dark();
        let wallpaper = |full_window: bool| SurfaceTreatment {
            active: true,
            full_window,
            glass: true,
            card_alpha: 0.6,
            ..SurfaceTreatment::OPAQUE
        };
        // A full-window wallpaper: the page glass.
        let full = theme.with_wallpaper(wallpaper(true));
        assert!(full.dock_glass());
        assert_eq!(full.dock_canvas(), gpui::transparent_black());
        // A hero wallpaper is not behind the dock: it stays opaque.
        let hero = theme.with_wallpaper(wallpaper(false));
        assert!(!hero.dock_glass());
        assert_eq!(hero.dock_canvas(), hero.page_canvas());
        // No wallpaper: inspector glass exactly where floating glass frosts.
        for id in ThemeId::ALL {
            let bare = Theme::for_id(id);
            assert_eq!(
                bare.dock_glass(),
                bare.floating_glass_sigma().is_some(),
                "{id:?}"
            );
            if !bare.dock_glass() {
                assert_eq!(bare.dock_canvas(), bare.background, "{id:?}");
            }
        }
    }

    #[test]
    fn floating_glass_keeps_text_contrast_over_any_backdrop() {
        use crate::wallpaper::contrast_ratio;
        let rgb = |c: Hsla| {
            let c = gpui::Rgba::from(c);
            [c.r, c.g, c.b]
        };
        // The blurred workbench can be anything from black to a white image;
        // the tint alone has to hold the card's text targets over both, and it
        // must be the lowest such tint (one step lower fails, unless floored).
        let passes = |theme: Theme, surface: [f32; 3], a: f32| {
            [[0., 0., 0.], [1., 1., 1.]]
                .iter()
                .all(|backdrop: &[f32; 3]| {
                    let composite: [f32; 3] =
                        std::array::from_fn(|i| backdrop[i] + (surface[i] - backdrop[i]) * a);
                    contrast_ratio(rgb(theme.text_primary), composite) >= 4.5
                        && contrast_ratio(rgb(theme.text_secondary), composite) >= 4.5
                        && contrast_ratio(rgb(theme.text_muted), composite) >= 4.5
                })
        };
        for id in ThemeId::ALL {
            let theme = Theme::for_id(id);
            if theme.mode != ThemeMode::Dark {
                continue;
            }
            for base in [theme.surface_elevated, theme.surface_secondary] {
                let surface = rgb(base);
                let alpha = theme.floating_glass_alpha(base);
                assert!(
                    (FLOATING_GLASS_MIN_ALPHA..=1.).contains(&alpha),
                    "{id:?}: {alpha}"
                );
                assert!(
                    passes(theme, surface, alpha),
                    "{id:?}: {alpha} loses contrast"
                );
                if alpha > FLOATING_GLASS_MIN_ALPHA + 0.005 {
                    assert!(
                        !passes(theme, surface, alpha - 0.01),
                        "{id:?}: {alpha} is not the lowest passing tint"
                    );
                }
            }
        }
        // Onyx's ink still allows some translucency with readable secondary text.
        let onyx = Theme::for_id(ThemeId::OrbitOnyx);
        assert!(onyx.floating_glass_alpha(onyx.surface_elevated) < 1.0);
    }

    #[test]
    fn composer_glass_uses_the_floating_material() {
        let base = Theme::dark();
        let glass = SurfaceTreatment {
            active: true,
            glass: true,
            card_alpha: 0.88,
            ..SurfaceTreatment::OPAQUE
        };
        assert_eq!(
            base.composer_fill(),
            base.inspector_fill(base.surface_secondary)
        );
        assert_eq!(
            base.with_wallpaper(glass).composer_fill(),
            base.surface_secondary.opacity(0.88)
        );
        assert_eq!(
            base.with_wallpaper(SurfaceTreatment {
                glass: false,
                ..glass
            })
            .composer_fill(),
            base.surface_secondary
        );
        assert_eq!(
            base.with_wallpaper(SurfaceTreatment {
                active: false,
                ..glass
            })
            .composer_fill(),
            base.inspector_fill(base.surface_secondary)
        );
    }

    /// A card on the page glass is one layer of the sidebar's material, not a
    /// second slab: with the column already at the card's coverage it adds only
    /// the ink lift, and when the card's contrast floor asks for more it tops
    /// the coverage up to exactly that floor. Off the page glass it defers.
    #[test]
    fn cards_on_page_glass_add_only_what_the_column_lacks() {
        for base in [Theme::dark(), Theme::light()] {
            let full = |card_alpha: f32, panel_alpha: f32, glass: bool| {
                base.with_wallpaper(SurfaceTreatment {
                    active: true,
                    full_window: true,
                    glass,
                    card_alpha,
                    panel_alpha,
                    ..SurfaceTreatment::OPAQUE
                })
            };
            let even = full(0.82, 0.82, true);
            let fill = even
                .on_page_glass_fill(even.surface_secondary)
                .expect("page glass");
            assert!((fill.a - even.overlay.a).abs() < 1e-4, "only the lift");
            assert!(fill.a < 0.5, "the frost shows through");

            let floored = full(0.9, 0.8, true);
            let fill = floored
                .on_page_glass_fill(floored.surface_secondary)
                .expect("page glass");
            let coverage = 1.0 - (1.0 - 0.8) * (1.0 - fill.a);
            assert!(coverage >= 0.9 - 1e-4, "keeps the card's floor: {coverage}");
            assert!(fill.a < floored.card_fill(floored.surface_secondary).a);

            // A code well, inside a card or as the card, tops the coverage up
            // to its own floor and no further, never the full stacked well.
            for theme in [even, floored] {
                let code = theme.code_bg;
                let panel = theme.wallpaper.panel_alpha;
                let floor = theme.well_alpha(code);
                let card = theme.on_page_glass_fill(theme.surface_secondary).unwrap();
                let well = theme.on_page_glass_well(code).unwrap();
                let covered = 1.0 - (1.0 - panel) * (1.0 - card.a) * (1.0 - well.a);
                assert!(covered >= floor - 1e-4, "well keeps its floor: {covered}");
                assert!(well.a < theme.inspector_well_with(code, false).a);
                let block = theme.on_page_glass_code_card(code).unwrap();
                let covered = 1.0 - (1.0 - panel) * (1.0 - block.a);
                assert!(
                    covered >= floor - 1e-4,
                    "code card keeps its floor: {covered}"
                );
                assert!(block.a >= theme.overlay.a - 1e-4, "and the card lift");
            }

            for off in [
                full(0.82, 0.82, false),
                base.with_wallpaper(SurfaceTreatment {
                    full_window: false,
                    ..even.wallpaper
                }),
                base,
            ] {
                assert_eq!(off.on_page_glass_fill(off.surface_secondary), None);
                assert_eq!(off.on_page_glass_well(off.code_bg), None);
                assert_eq!(off.on_page_glass_code_card(off.code_bg), None);
            }
        }
    }

    /// Over a full-window wallpaper the composer is the sidebar's material:
    /// it adds only the ink lift to a column already at the card's coverage
    /// (and tops up to the card floor when that is higher), instead of a
    /// second card-strength tint.
    #[test]
    fn the_composer_on_page_glass_is_one_layer_of_glass() {
        for base in [Theme::dark(), Theme::light()] {
            let full = base.with_wallpaper(SurfaceTreatment {
                active: true,
                full_window: true,
                glass: true,
                card_alpha: 0.82,
                panel_alpha: 0.82,
                ..SurfaceTreatment::OPAQUE
            });
            for empty in [true, false] {
                let composer = full.for_composer(empty);
                let fill = composer.composer_fill();
                assert!((fill.a - composer.overlay.a).abs() < 1e-4, "only the lift");
                assert!(fill.a < composer.inspector_fill(composer.surface_secondary).a);
            }
            // Hero wallpaper sits straight under the composer: one layer of
            // card glass, unchanged.
            let hero = base.with_wallpaper(SurfaceTreatment {
                full_window: false,
                ..full.wallpaper
            });
            let composer = hero.for_composer(true);
            assert_eq!(
                composer.composer_fill(),
                composer.inspector_fill(composer.surface_secondary)
            );
        }
    }

    #[test]
    fn composer_glass_tracks_wallpaper_behind_chat() {
        let base = Theme::dark();
        let hero = base.with_wallpaper(SurfaceTreatment {
            active: true,
            glass: true,
            card_alpha: 0.88,
            ..SurfaceTreatment::OPAQUE
        });
        let full = hero.with_wallpaper(SurfaceTreatment {
            full_window: true,
            ..hero.wallpaper
        });
        for (theme, empty, frosted) in [
            (hero, true, true),
            (hero, false, false),
            (full, true, true),
            (full, false, true),
            (base, true, false),
            (base, false, false),
            (
                hero.with_wallpaper(SurfaceTreatment {
                    glass: false,
                    ..hero.wallpaper
                }),
                true,
                false,
            ),
        ] {
            let composer = theme.for_composer(empty);
            assert_eq!(composer.glass_sigma().is_some(), frosted);
            // On the page glass the composer is one layer of the column's
            // glass; everywhere else it is the floating material.
            let expected = composer
                .on_page_glass_fill(base.surface_secondary)
                .unwrap_or_else(|| composer.inspector_fill(base.surface_secondary));
            assert_eq!(composer.composer_fill(), expected);
        }
    }

    /// A control with its own face is glass on glass: an `overlay` ink face
    /// (a recessed one: the face at `overlay_strong` alpha) that lets the
    /// frost through, hovering to the next wash up. On an opaque surface the
    /// face and its hover are exactly the palette's steps.
    #[test]
    fn a_faced_control_is_glass_on_glass_and_opaque_elsewhere() {
        for base in [Theme::dark(), Theme::light()] {
            let face = base.surface_elevated;
            assert_eq!(base.control_face(face), face);
            assert_eq!(base.control_inset(base.background), base.background);
            assert_eq!(base.face_hover(face), base.surface_hover);
            for floating in [false, true] {
                let glass = if floating {
                    base.for_floating_with(false)
                } else {
                    base.with_wallpaper(SurfaceTreatment {
                        active: true,
                        ..SurfaceTreatment::OPAQUE
                    })
                };
                if !floating || glass.floating_glass_sigma_with(false).is_some() {
                    let rest = glass.control_face(face);
                    let hover = glass.face_hover(face);
                    assert_eq!(rest, glass.overlay, "an ink face");
                    assert!(rest.a < 0.5, "the frost shows through");
                    assert!(hover.a > rest.a, "hover is a visible step up");
                    assert!(hover.a < 0.5, "and stays glass");
                    let well = glass.control_inset(glass.background);
                    assert!(well.a < 0.5, "a recessed face is glass too");
                }
            }
        }
    }

    /// Selected rows, chips and segments follow the same rule as hover and
    /// pressed: the palette's own step on an opaque surface, a translucent
    /// ink wash one clear step above hover on glass.
    #[test]
    fn the_selected_wash_follows_the_surface_under_it() {
        for base in [Theme::dark(), Theme::light()] {
            assert_eq!(base.selected_wash(), base.surface_selected);
            let glass = base.with_wallpaper(SurfaceTreatment {
                active: true,
                ..SurfaceTreatment::OPAQUE
            });
            let selected = glass.selected_wash();
            assert_eq!(selected.h, glass.text_primary.h, "an ink wash");
            assert!(
                selected.a > glass.hover_wash().a,
                "selected reads above hover"
            );
            assert!(selected.a < 0.31, "and stays translucent");
        }
    }

    /// Inside a floating layer that frosts the workbench (dark palettes, no
    /// wallpaper) the washes go translucent; where that layer stays opaque —
    /// light palettes, reduced transparency, no backdrop pass — nothing moves.
    #[test]
    fn floating_scope_switches_washes_only_where_the_layer_frosts() {
        for base in [Theme::dark(), Theme::light()] {
            let frosts = base.floating_glass_sigma_with(false).is_some();
            let floating = base.for_floating_with(false);
            if frosts {
                assert_eq!(floating.hover_wash(), base.overlay_strong);
                assert!(floating.pressed_wash().a < 0.31);
                assert!(floating.selected_wash().a < 0.31);
            } else {
                assert_eq!(floating.hover_wash(), base.surface_hover);
                assert_eq!(floating.pressed_wash(), base.surface_active);
                assert_eq!(floating.selected_wash(), base.surface_selected);
            }
            // Fills, edges and the frost keep their own rules.
            assert_eq!(
                floating.card_fill(base.surface_elevated),
                base.card_fill(base.surface_elevated)
            );
            assert_eq!(floating.hairline(), base.hairline());
            assert_eq!(floating.glass_sigma(), base.glass_sigma());

            let reduced = base.for_floating_with(true);
            assert_eq!(
                reduced.hover_wash(),
                base.surface_hover,
                "reduce transparency keeps it opaque"
            );
            assert_eq!(reduced.selected_wash(), base.surface_selected);
        }
        let light = Theme::light().for_floating_with(false);
        assert_eq!(
            light.hover_wash(),
            Theme::light().surface_hover,
            "light layers never frost"
        );
    }

    /// A control's wash follows the surface under it: the palette's own step
    /// while that surface is opaque, ink at alpha once the wallpaper shows
    /// through it — and always one visible step from rest to pressed.
    #[test]
    fn a_control_wash_follows_the_surface_under_it() {
        for base in [Theme::dark(), Theme::light()] {
            assert_eq!(
                base.hover_wash(),
                base.surface_hover,
                "an opaque surface keeps the palette's hover step"
            );
            assert_eq!(base.pressed_wash(), base.surface_active);

            let glass = base.with_wallpaper(SurfaceTreatment {
                active: true,
                ..SurfaceTreatment::OPAQUE
            });
            assert_eq!(
                glass.hover_wash(),
                glass.overlay_strong,
                "over the wallpaper the hover is the palette's ink wash"
            );
            assert_eq!(
                glass.hover_wash().h,
                glass.text_primary.h,
                "a wash is the ink role, never a surface step"
            );
            // A state is never a slab: pressing deepens the wash and stays
            // translucent, so the image still reads through the control.
            assert!(
                glass.pressed_wash().a > glass.hover_wash().a,
                "pressed must be visible against hover"
            );
            assert!(
                glass.pressed_wash().a < 0.31,
                "pressed must stay a wash, got {}",
                glass.pressed_wash().a
            );
            // The setting alone decides the frost; the fill rule does not
            // change when the renderer cannot blur.
            let unfrosted = base.with_wallpaper(SurfaceTreatment {
                active: true,
                glass: false,
                ..SurfaceTreatment::OPAQUE
            });
            assert_eq!(unfrosted.glass_sigma(), None);
            assert_eq!(unfrosted.hover_wash(), glass.hover_wash());
        }
    }

    #[test]
    fn palettes_differ() {
        let dark = Theme::dark();
        let light = Theme::light();
        assert_ne!(dark.background, light.background);
        assert_ne!(dark.text_primary, light.text_primary);
        assert_eq!(dark.theme_id, ThemeId::OrbitAzure);
        assert_eq!(light.theme_id, ThemeId::OrbitAzureLight);
        // Every palette is distinct from the default.
        for id in ThemeId::ALL {
            assert_eq!(Theme::for_id(id).theme_id, id);
        }
        // Orbit is dark; Orbit Light is light.
        for id in ThemeId::ALL {
            assert_eq!(Theme::for_id(id).mode, id.appearance());
        }
    }
}
