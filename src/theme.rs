//! The theme colour and the corner shape of Taser's own surfaces: the strip,
//! the overlay, the settings page, the reader view, the new tab page and the
//! error page.
//!
//! `ui/input.css` holds the default (neutral) palette, the same values as
//! `LIGHT` and `DARK` here. A colour theme is made from one seed: every role
//! keeps the relative luminance of its neutral value and only takes the
//! seed's hue, so the contrast of the neutral palette holds for every seed.
//! The accent takes the seed's own strength, with its luminance held in a
//! range that reads on every surface. The sweep test below proves both.

use std::sync::{PoisonError, RwLock};

use serde::{Deserialize, Serialize};

/// An sRGB colour, written `#rrggbb`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    /// `#rrggbb` and nothing else: no short form, no alpha, no names.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        Some(Self([r, g, b]))
    }

    pub fn hex(self) -> String {
        let [r, g, b] = self.0;
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// For a window's or a webview's background.
    pub fn rgba(self) -> (u8, u8, u8, u8) {
        let [r, g, b] = self.0;
        (r, g, b, 0xff)
    }

    fn linear(self) -> [f64; 3] {
        self.0.map(|c| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        })
    }

    /// WCAG relative luminance.
    fn luminance(self) -> f64 {
        luminance(self.linear())
    }

    /// Whether white text stands out from this colour more than black does
    /// (WCAG contrast; the better of the two is never under 4.5:1).
    pub fn takes_light_text(self) -> bool {
        let y = self.luminance();
        1.05 / (y + 0.05) > (y + 0.05) / 0.05
    }
}

impl Default for Rgb {
    /// The own colour before one is picked.
    fn default() -> Self {
        Look::DEFAULT.own
    }
}

impl TryFrom<String> for Rgb {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("not a #rrggbb colour")
    }
}

impl From<Rgb> for String {
    fn from(colour: Rgb) -> String {
        colour.hex()
    }
}

/// The theme colour: the neutral palette, a ready one, the user's own, or the
/// one of the new tab page's background.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeId {
    #[default]
    Default,
    Blue,
    Green,
    Teal,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Custom,
    /// Follows the background (`Look::background`).
    Background,
}

impl ThemeId {
    pub const ALL: [ThemeId; 11] = [
        ThemeId::Default,
        ThemeId::Blue,
        ThemeId::Green,
        ThemeId::Teal,
        ThemeId::Purple,
        ThemeId::Pink,
        ThemeId::Red,
        ThemeId::Orange,
        ThemeId::Yellow,
        ThemeId::Custom,
        ThemeId::Background,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ThemeId::Default => "default",
            ThemeId::Blue => "blue",
            ThemeId::Green => "green",
            ThemeId::Teal => "teal",
            ThemeId::Purple => "purple",
            ThemeId::Pink => "pink",
            ThemeId::Red => "red",
            ThemeId::Orange => "orange",
            ThemeId::Yellow => "yellow",
            ThemeId::Custom => "custom",
            ThemeId::Background => "background",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    /// A ready theme's colour; `None` for the others.
    pub fn preset(self) -> Option<Rgb> {
        match self {
            ThemeId::Default | ThemeId::Custom | ThemeId::Background => None,
            ThemeId::Blue => Some(Rgb([0x25, 0x63, 0xeb])),
            ThemeId::Green => Some(Rgb([0x16, 0xa3, 0x4a])),
            ThemeId::Teal => Some(Rgb([0x0d, 0x94, 0x88])),
            ThemeId::Purple => Some(Rgb([0x93, 0x33, 0xea])),
            ThemeId::Pink => Some(Rgb([0xdb, 0x27, 0x77])),
            ThemeId::Red => Some(Rgb([0xdc, 0x26, 0x26])),
            ThemeId::Orange => Some(Rgb([0xea, 0x58, 0x0c])),
            ThemeId::Yellow => Some(Rgb([0xea, 0xb3, 0x08])),
        }
    }
}

/// How round the corners of Taser's controls are.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    Square,
    #[default]
    Normal,
    Round,
}

impl Corners {
    pub const ALL: [Corners; 3] = [Corners::Square, Corners::Normal, Corners::Round];

    pub fn id(self) -> &'static str {
        match self {
            Corners::Square => "square",
            Corners::Normal => "normal",
            Corners::Round => "round",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    /// A panel's radius in CSS pixels: `--panel-radius`, and what the
    /// overlay's webview is clipped to.
    pub fn panel_radius(self) -> f64 {
        match self {
            Corners::Square => 0.0,
            Corners::Normal => 10.0,
            Corners::Round => 16.0,
        }
    }

    /// The radius variables of `ui/input.css`; empty for its own values.
    fn app_css(self) -> &'static str {
        match self {
            Corners::Square => {
                ":root{--radius-sm:0px;--radius-md:0px;--radius-lg:0px;--radius-xl:0px;\
                 --tab-radius:0px;--tab-foot:0px;--side-tab-radius:0px;--panel-radius:0px}"
            }
            Corners::Normal => "",
            Corners::Round => {
                ":root{--radius-sm:0.5rem;--radius-md:0.625rem;--radius-lg:1rem;--radius-xl:1.25rem;\
                 --tab-radius:14px;--tab-foot:10px;--side-tab-radius:12px;--panel-radius:16px}"
            }
        }
    }
}

/// Everything about the look that is chosen here (light or dark is
/// `settings::Appearance`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub theme: ThemeId,
    /// The own colour, kept while a ready theme is chosen.
    pub own: Rgb,
    /// The background's colour while the theme follows it, else `None`
    /// (`settings::State::look`).
    pub background: Option<Rgb>,
    pub corners: Corners,
}

/// The colours of one scheme, one for each role of `ui/input.css` and two of
/// the new tab page's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub frame: Rgb,
    pub toolbar: Rgb,
    pub field: Rgb,
    pub field_hover: Rgb,
    pub surface: Rgb,
    pub recess: Rgb,
    pub edge: Rgb,
    pub ink: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    pub accent_hover: Rgb,
    pub on_accent: Rgb,
    /// The new tab page's search box.
    pub raised: Rgb,
    /// The disc behind a site's icon on the new tab page.
    pub tile: Rgb,
}

const fn grey(v: u8) -> Rgb {
    Rgb([v, v, v])
}

const LIGHT: Palette = Palette {
    frame: grey(0xe2),
    toolbar: grey(0xf1),
    field: grey(0xe2),
    field_hover: grey(0xd4),
    surface: grey(0xff),
    recess: grey(0xf1),
    edge: grey(0x77),
    ink: grey(0x00),
    muted: grey(0x47),
    accent: grey(0x1b),
    accent_hover: grey(0x30),
    on_accent: grey(0xff),
    raised: grey(0xff),
    tile: grey(0xe2),
};

const DARK: Palette = Palette {
    frame: grey(0x11),
    toolbar: grey(0x26),
    field: grey(0x1b),
    field_hover: grey(0x11),
    surface: grey(0x26),
    recess: grey(0x1b),
    edge: grey(0x77),
    ink: grey(0xff),
    muted: grey(0x9e),
    accent: grey(0xf1),
    accent_hover: grey(0xe2),
    on_accent: grey(0x11),
    raised: grey(0x30),
    tile: grey(0x3b),
};

/// How much colour (OKLCH chroma) each neutral role takes from a vivid seed.
struct Tint {
    frame: f64,
    toolbar: f64,
    field: f64,
    field_hover: f64,
    surface: f64,
    recess: f64,
    edge: f64,
    muted: f64,
    raised: f64,
    tile: f64,
}

const LIGHT_TINT: Tint = Tint {
    frame: 0.055,
    toolbar: 0.022,
    field: 0.040,
    field_hover: 0.055,
    surface: 0.010,
    recess: 0.022,
    edge: 0.040,
    muted: 0.030,
    raised: 0.010,
    tile: 0.040,
};

const DARK_TINT: Tint = Tint {
    frame: 0.030,
    toolbar: 0.040,
    field: 0.035,
    field_hover: 0.030,
    surface: 0.040,
    recess: 0.035,
    edge: 0.040,
    muted: 0.025,
    raised: 0.040,
    tile: 0.040,
};

/// The chroma from which a seed gives a theme its full tint; greyer seeds
/// give less, and a grey one none.
const VIVID: f64 = 0.10;

/// Which way a channel is rounded to 8 bits, so rounding never takes
/// contrast away.
#[derive(Clone, Copy)]
enum Round {
    Lighter,
    Darker,
}

fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// A colour's OKLCH chroma and hue (radians).
fn chroma_hue(colour: Rgb) -> (f64, f64) {
    let [r, g, b] = colour.linear();
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let a = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let b = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    (a.hypot(b), b.atan2(a))
}

/// OKLCH to linear sRGB, unclamped.
fn oklch(lightness: f64, chroma: f64, hue: f64) -> [f64; 3] {
    let (a, b) = (chroma * hue.cos(), chroma * hue.sin());
    let l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s = (lightness - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
    [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    ]
}

/// The colour of the given relative luminance with the given hue, as close to
/// the wanted chroma as sRGB allows at that luminance.
fn colour_at(target: f64, chroma: f64, hue: f64, round: Round) -> Rgb {
    let lightness = target.cbrt();
    let fits = |c: f64| oklch(lightness, c, hue).iter().all(|v| (0.0..=1.0).contains(v));
    let (mut low, mut high) = (0.0, chroma);
    if fits(high) {
        low = high;
    } else {
        for _ in 0..24 {
            let mid = (low + high) / 2.0;
            if fits(mid) {
                low = mid;
            } else {
                high = mid;
            }
        }
    }
    let mut linear = oklch(lightness, low, hue).map(|v| v.clamp(0.0, 1.0));
    // OKLab lightness is not luminance once there is colour: correct it.
    let now = luminance(linear);
    if now > target {
        linear = linear.map(|v| v * target / now);
    } else if now < target && now < 1.0 {
        let towards_white = (target - now) / (1.0 - now);
        linear = linear.map(|v| v + towards_white * (1.0 - v));
    }
    Rgb(linear.map(|v| encode(v, round)))
}

/// A linear channel as 8-bit sRGB.
fn encode(linear: f64, round: Round) -> u8 {
    let v = if linear <= 0.003_130_8 { linear * 12.92 } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
    // A value that is a whole step but for the arithmetic stays that step.
    const SLACK: f64 = 1e-6;
    let v = v * 255.0;
    let v = match round {
        Round::Lighter => (v - SLACK).ceil(),
        Round::Darker => (v + SLACK).floor(),
    };
    // In 0..=255 after the clamp, so the conversion is exact.
    v.clamp(0.0, 255.0) as u8
}

impl Palette {
    /// The neutral palette tinted with `seed`, for the light or the dark
    /// scheme.
    fn tinted(seed: Rgb, dark: bool) -> Palette {
        let (neutral, tint) = if dark { (DARK, DARK_TINT) } else { (LIGHT, LIGHT_TINT) };
        // In light, surfaces are lighter than their neutral and what is drawn
        // on them darker; in dark, the other way round.
        let (back, fore) = if dark { (Round::Darker, Round::Lighter) } else { (Round::Lighter, Round::Darker) };
        let (chroma, hue) = chroma_hue(seed);
        let strength = if chroma < 0.001 { 0.0 } else { (chroma / VIVID).min(1.0) };
        let surface = |base: Rgb, tint: f64| colour_at(base.luminance(), tint * strength, hue, back);
        let drawn = |base: Rgb, tint: f64| colour_at(base.luminance(), tint * strength, hue, fore);

        let (low, high, hover) = if dark { (0.36, 0.70, 0.85) } else { (0.02, 0.10, 0.72) };
        let accent = seed.luminance().clamp(low, high);
        let chroma = if strength == 0.0 { 0.0 } else { chroma };

        Palette {
            frame: surface(neutral.frame, tint.frame),
            toolbar: surface(neutral.toolbar, tint.toolbar),
            field: surface(neutral.field, tint.field),
            field_hover: surface(neutral.field_hover, tint.field_hover),
            surface: surface(neutral.surface, tint.surface),
            recess: surface(neutral.recess, tint.recess),
            edge: drawn(neutral.edge, tint.edge),
            ink: neutral.ink,
            muted: drawn(neutral.muted, tint.muted),
            accent: colour_at(accent, chroma, hue, fore),
            accent_hover: colour_at(accent * hover, chroma, hue, fore),
            on_accent: neutral.on_accent,
            raised: surface(neutral.raised, tint.raised),
            tile: surface(neutral.tile, tint.tile),
        }
    }
}

/// `light` for both schemes' `:root`, the dark one in its media query.
fn both_schemes(light: &str, dark: &str) -> String {
    format!(":root{{{light}}}@media (prefers-color-scheme: dark){{:root{{{dark}}}}}")
}

fn variables(pairs: &[(&str, Rgb)]) -> String {
    pairs.iter().map(|(name, colour)| format!("{name}:{};", colour.hex())).collect()
}

impl Look {
    pub const DEFAULT: Look =
        Look { theme: ThemeId::Default, own: Rgb([0x33, 0x66, 0xff]), background: None, corners: Corners::Normal };

    /// The colour the theme is made from; `None` for the neutral one.
    fn seed(self) -> Option<Rgb> {
        match self.theme {
            ThemeId::Custom => Some(self.own),
            ThemeId::Background => self.background,
            other => other.preset(),
        }
    }

    pub fn palette(self, dark: bool) -> Palette {
        match self.seed() {
            Some(seed) => Palette::tinted(seed, dark),
            None if dark => DARK,
            None => LIGHT,
        }
    }

    /// The rules that restyle the pages of `xb://ui`, to come after
    /// `app.css`; empty for the default look.
    pub fn app_css(self) -> String {
        let mut css = String::new();
        if self.seed().is_some() {
            let block = |p: Palette| {
                variables(&[
                    ("--color-frame", p.frame),
                    ("--color-toolbar", p.toolbar),
                    ("--color-field", p.field),
                    ("--color-field-hover", p.field_hover),
                    ("--color-surface", p.surface),
                    ("--color-recess", p.recess),
                    ("--color-edge", p.edge),
                    ("--color-ink", p.ink),
                    ("--color-muted", p.muted),
                    ("--color-accent", p.accent),
                    ("--color-accent-hover", p.accent_hover),
                    ("--color-accent-text", p.accent),
                    ("--color-on-accent", p.on_accent),
                ])
            };
            css = both_schemes(&block(self.palette(false)), &block(self.palette(true)));
        }
        css.push_str(self.corners.app_css());
        css
    }

    /// The script that brings a page of `xb://ui` that is up to this look:
    /// its `theme.css` gives way to a sheet of the page's own, set anew each
    /// time (the CSP allows no inline style, a constructed sheet is none).
    pub fn restyle_script(self) -> String {
        // A JSON string is a JavaScript string.
        let css = serde_json::Value::String(self.app_css()).to_string();
        format!(
            "(()=>{{const d=document;d.querySelector('link[href=\"/theme.css\"]')?.remove();\
             const s=d.xbTheme??=new CSSStyleSheet();\
             if(!d.adoptedStyleSheets.includes(s))d.adoptedStyleSheets=[...d.adoptedStyleSheets,s];\
             s.replaceSync({css});}})()"
        )
    }

    /// The rules that restyle the new tab page, to come after its own; empty
    /// for the default look.
    pub fn newtab_css(self) -> String {
        let mut css = String::new();
        if self.seed().is_some() {
            let block = |p: Palette| {
                variables(&[
                    ("--page", p.toolbar),
                    ("--surface", p.raised),
                    ("--ink", p.ink),
                    ("--muted", p.muted),
                    ("--accent", p.accent),
                    ("--tile", p.tile),
                ])
            };
            css = both_schemes(&block(self.palette(false)), &block(self.palette(true)));
        }
        css.push_str(match self.corners {
            Corners::Square => "input,.tile,#xb-note,.icon{border-radius:0}",
            Corners::Normal => "",
            Corners::Round => ".tile,#xb-note{border-radius:20px}",
        });
        css
    }

    /// The same for the error page.
    pub fn error_css(self) -> String {
        let mut css = String::new();
        if self.seed().is_some() {
            let block = |p: Palette| {
                variables(&[
                    ("--page", p.toolbar),
                    ("--field", p.field),
                    ("--ink", p.ink),
                    ("--muted", p.muted),
                    ("--edge", p.edge),
                    ("--accent", p.accent),
                    ("--accent-hover", p.accent_hover),
                    ("--on-accent", p.on_accent),
                ])
            };
            css = both_schemes(&block(self.palette(false)), &block(self.palette(true)));
        }
        css.push_str(match self.corners {
            Corners::Square => "#xb-error-url,button{border-radius:0}",
            Corners::Normal => "",
            Corners::Round => "#xb-error-url,button{border-radius:16px}",
        });
        css
    }
}

static LOOK: RwLock<Look> = RwLock::new(Look::DEFAULT);

/// The look in use, for what is drawn outside the settings' reach.
pub fn current() -> Look {
    // A `Look` is written whole, so a poisoned lock still holds a good one.
    *LOOK.read().unwrap_or_else(PoisonError::into_inner)
}

pub fn set(look: Look) {
    *LOOK.write().unwrap_or_else(PoisonError::into_inner) = look;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(theme: ThemeId, own: Rgb) -> Look {
        Look { theme, own, ..Look::DEFAULT }
    }

    /// A theme that follows the background is the own colour's palette of that
    /// colour, so the sweep below covers it; with no colour it is the neutral
    /// one.
    #[test]
    fn a_theme_that_follows_the_background_is_the_palette_of_its_colour() {
        for seed in seeds() {
            let following = Look { background: Some(seed), ..look(ThemeId::Background, Look::DEFAULT.own) };
            for dark in [false, true] {
                assert_eq!(following.palette(dark), look(ThemeId::Custom, seed).palette(dark), "{}", seed.hex());
            }
        }
        let nothing = look(ThemeId::Background, Look::DEFAULT.own);
        assert_eq!((nothing.palette(false), nothing.palette(true)), (LIGHT, DARK));
        assert_eq!(nothing.app_css(), "");
    }

    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let (a, b) = (a.luminance(), b.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// `--color-hover` (5 % of black or white) composited over a surface.
    fn hovered(colour: Rgb, dark: bool) -> Rgb {
        let over = if dark { 255.0 } else { 0.0 };
        Rgb(colour.0.map(|c| {
            let c = f64::from(c);
            (c + (over - c) * 0.05).round() as u8
        }))
    }

    /// `alpha` of `top` over `under`, mixed as the engine mixes: channel by
    /// channel in sRGB.
    fn over(top: Rgb, alpha: f64, under: Rgb) -> Rgb {
        Rgb(std::array::from_fn(|i| {
            (f64::from(top.0[i]) * alpha + f64::from(under.0[i]) * (1.0 - alpha)).round() as u8
        }))
    }

    /// The hundredths after each `name` in a style sheet, the light scheme's
    /// first: `--wall-scrim: 0.49;` and `--frost: 47%;` are 49 and 47.
    fn hundredths(css: &str, name: &str, strip: fn(&str) -> &str) -> [u32; 2] {
        let found: Vec<u32> = css
            .split(&format!("{name}: "))
            .skip(1)
            .map(|rest| {
                let value = rest.split(';').next().expect("a value");
                strip(value).parse().expect("two digits")
            })
            .collect();
        found.try_into().expect("a light value and a dark one")
    }

    /// The darkest and the lightest a picture can be.
    const PIXELS: [Rgb; 2] = [grey(0x00), grey(0xff)];

    /// The least text contrast over a picture under `percent` of a theme
    /// surface: every seed's palette, over a black and a white pixel. `backs`
    /// makes what else is laid between the surface and the text.
    fn worst_over_a_picture(
        dark: bool,
        percent: u32,
        surface: fn(Palette, bool) -> Rgb,
        backs: fn(Palette, bool, Rgb) -> Vec<Rgb>,
    ) -> f64 {
        let mut worst = f64::MAX;
        let neutral = Look::DEFAULT.palette(dark);
        for p in seeds().into_iter().map(|seed| look(ThemeId::Custom, seed).palette(dark)).chain([neutral]) {
            for pixel in PIXELS {
                let under = over(surface(p, dark), f64::from(percent) / 100.0, pixel);
                for back in backs(p, dark, under) {
                    worst = worst.min(contrast(p.ink, back));
                }
            }
        }
        worst
    }

    /// The scrim over the strip's picture: the text colour, which is also the
    /// focus ring there (`ui/input.css`), keeps 4.5:1 over any pixel, on the
    /// scrim alone, under the pointer's tint and under a hovered tab's fill.
    /// And it is the least that does, so the picture shows as much as it can.
    #[test]
    fn the_strips_scrim_is_the_least_that_keeps_text_readable_over_any_pixel() {
        let scrim =
            hundredths(include_str!("../ui/input.css"), "--wall-scrim", |v| v.strip_prefix("0.").expect("below 1"));
        let surface = |p: Palette, dark: bool| if dark { p.frame } else { p.surface };
        let backs = |p: Palette, dark: bool, under: Rgb| vec![under, hovered(under, dark), over(p.toolbar, 0.6, under)];
        for (dark, percent) in [(false, scrim[0]), (true, scrim[1])] {
            let passes = worst_over_a_picture(dark, percent, surface, backs);
            assert!(passes >= 4.5, "dark {dark}: {percent}% gives {passes:.2}");
            let less = worst_over_a_picture(dark, percent - 1, surface, backs);
            assert!(less < 4.5, "dark {dark}: {}% would do ({less:.2})", percent - 1);
        }
    }

    /// Words with nothing behind them on a colour of the user's own.
    #[test]
    fn white_or_black_text_reads_on_every_colour() {
        for colour in seeds() {
            let text = if colour.takes_light_text() { grey(0xff) } else { grey(0x00) };
            assert!(contrast(text, colour) >= 4.5, "{}", colour.hex());
        }
        assert!(grey(0x00).takes_light_text() && !grey(0xff).takes_light_text());
    }

    /// The same for the new tab page's see-through surfaces over a picture or
    /// a colour, all of whose text is the text colour.
    #[test]
    fn the_new_tab_pages_frost_is_the_least_that_keeps_text_readable_over_any_pixel() {
        let frost = hundredths(crate::newtab::CSS, "--frost", |v| v.strip_suffix('%').expect("a percentage"));
        // `--surface` there is the raised colour (`newtab_css`).
        let surface = |p: Palette, _| p.raised;
        let backs = |_, _, under| vec![under];
        for (dark, percent) in [(false, frost[0]), (true, frost[1])] {
            let passes = worst_over_a_picture(dark, percent, surface, backs);
            assert!(passes >= 4.5, "dark {dark}: {percent}% gives {passes:.2}");
            let less = worst_over_a_picture(dark, percent - 1, surface, backs);
            assert!(less < 4.5, "dark {dark}: {}% would do ({less:.2})", percent - 1);
        }
    }

    /// Every way to make a theme that the sweep tries.
    fn seeds() -> Vec<Rgb> {
        let steps = [0u8, 51, 102, 153, 204, 255];
        let mut seeds = Vec::new();
        for r in steps {
            for g in steps {
                for b in steps {
                    seeds.push(Rgb([r, g, b]));
                }
            }
        }
        seeds.extend(ThemeId::ALL.into_iter().filter_map(ThemeId::preset));
        seeds.extend(["#000000", "#ffffff", "#ffff00", "#0000ff"].map(|h| Rgb::parse(h).unwrap()));
        seeds.extend([Look::DEFAULT.own, Rgb([1, 2, 3]), Rgb([254, 253, 252])]);
        seeds
    }

    #[test]
    fn every_seed_keeps_text_and_control_contrast_in_both_schemes() {
        for seed in seeds() {
            for dark in [false, true] {
                let p = look(ThemeId::Custom, seed).palette(dark);
                let surfaces = [p.frame, p.toolbar, p.field, p.field_hover, p.surface, p.recess, p.raised];
                let under_pointer = [p.frame, p.toolbar, p.field, p.surface, p.recess].map(|c| hovered(c, dark));
                let what = format!("seed {} dark {dark}", seed.hex());
                for text in [p.ink, p.muted, p.accent] {
                    for back in surfaces.into_iter().chain(under_pointer) {
                        let ratio = contrast(text, back);
                        assert!(ratio >= 4.5, "{what}: {} on {} is {ratio:.2}", text.hex(), back.hex());
                    }
                }
                // The raised box has no edge of this colour.
                for back in &surfaces[..6] {
                    let ratio = contrast(p.edge, *back);
                    assert!(ratio >= 3.0, "{what}: edge on {} is {ratio:.2}", back.hex());
                }
                for fill in [p.accent, p.accent_hover] {
                    let ratio = contrast(p.on_accent, fill);
                    assert!(ratio >= 4.5, "{what}: on-accent is {ratio:.2}");
                }
            }
        }
    }

    /// What keeps the colours that are not themed (danger, tab groups,
    /// containers) as readable as on the neutral palette.
    #[test]
    fn a_theme_never_moves_a_colour_towards_what_is_drawn_on_it() {
        const SLACK: f64 = 1e-6;
        for seed in seeds() {
            for dark in [false, true] {
                let p = look(ThemeId::Custom, seed).palette(dark);
                let n = Look::DEFAULT.palette(dark);
                let backs = [
                    (p.frame, n.frame),
                    (p.toolbar, n.toolbar),
                    (p.field, n.field),
                    (p.field_hover, n.field_hover),
                    (p.surface, n.surface),
                    (p.recess, n.recess),
                    (p.raised, n.raised),
                    (p.tile, n.tile),
                ];
                let fores = [(p.ink, n.ink), (p.muted, n.muted), (p.edge, n.edge)];
                // "Away from each other" is up in one scheme, down in the other.
                let sign = if dark { -1.0 } else { 1.0 };
                for (themed, neutral) in backs {
                    let moved = (themed.luminance() - neutral.luminance()) * sign;
                    assert!(moved >= -SLACK, "{} {dark}", seed.hex());
                }
                for (themed, neutral) in fores {
                    let moved = (neutral.luminance() - themed.luminance()) * sign;
                    assert!(moved >= -SLACK, "{} {dark}", seed.hex());
                }
            }
        }
    }

    #[test]
    fn a_colour_theme_tints_and_a_grey_seed_does_not() {
        let blue = look(ThemeId::Blue, Rgb::default());
        for dark in [false, true] {
            let p = blue.palette(dark);
            for colour in [p.frame, p.toolbar, p.accent] {
                let [r, _, b] = colour.0;
                assert!(b > r, "{} is not bluish", colour.hex());
            }
            for seed in ["#000000", "#808080", "#ffffff"] {
                let grey = look(ThemeId::Custom, Rgb::parse(seed).unwrap()).palette(dark);
                let neutral = Look::DEFAULT.palette(dark);
                assert_eq!(grey.frame, neutral.frame, "{seed}");
                assert_eq!(grey.toolbar, neutral.toolbar, "{seed}");
                assert_eq!(grey.muted, neutral.muted, "{seed}");
                let [r, g, b] = grey.accent.0;
                assert!(r == g && g == b, "{seed}: {}", grey.accent.hex());
            }
        }
    }

    #[test]
    fn the_neutral_palette_is_the_one_in_the_style_sheet() {
        let css = include_str!("../ui/input.css");
        let dark_at = css.find("@media (prefers-color-scheme: dark)").unwrap();
        let (light_css, dark_css) = css.split_at(dark_at);
        for (section, p) in [(light_css, LIGHT), (dark_css, DARK)] {
            for (name, colour) in [
                ("frame", p.frame),
                ("toolbar", p.toolbar),
                ("field", p.field),
                ("field-hover", p.field_hover),
                ("surface", p.surface),
                ("recess", p.recess),
                ("edge", p.edge),
                ("ink", p.ink),
                ("muted", p.muted),
                ("accent", p.accent),
                ("accent-hover", p.accent_hover),
                ("accent-text", p.accent),
                ("on-accent", p.on_accent),
            ] {
                let start = format!("--color-{name}: ");
                let at = section.find(&start).expect(name) + start.len();
                assert_eq!(&section[at..at + 7], colour.hex(), "{name}");
            }
        }
    }

    #[test]
    fn the_overlay_is_clipped_to_the_panels_own_radius() {
        let css = include_str!("../ui/input.css");
        for (corners, rules) in [(Corners::Normal, css), (Corners::Square, Corners::Square.app_css())] {
            let value = format!("--panel-radius:{}px", corners.panel_radius());
            assert!(rules.replace(": ", ":").contains(&value), "{value}");
        }
        assert!(Corners::Round.app_css().contains("--panel-radius:16px"));
        assert_eq!(Corners::Round.panel_radius(), 16.0);
    }

    #[test]
    fn the_default_look_adds_no_rules() {
        assert_eq!(Look::DEFAULT.app_css(), "");
        assert_eq!(Look::DEFAULT.newtab_css(), "");
        assert_eq!(Look::DEFAULT.error_css(), "");
        // An own colour that is kept but not chosen changes nothing either.
        let kept = look(ThemeId::Default, Rgb([200, 0, 0]));
        assert_eq!(kept.app_css(), "");
    }

    #[test]
    fn corners_and_colours_are_restyled_apart() {
        let square = Look { corners: Corners::Square, ..Look::DEFAULT };
        assert!(square.app_css().contains("--radius-lg:0px"));
        assert!(!square.app_css().contains("--color-"));
        assert!(square.newtab_css().contains("border-radius:0"));
        assert!(square.error_css().contains("border-radius:0"));

        let teal = look(ThemeId::Teal, Rgb::default());
        let css = teal.app_css();
        assert_eq!(css.matches("--color-frame:#").count(), 2);
        assert!(!css.contains("--radius"));
        assert_eq!(teal.newtab_css().matches("--page:#").count(), 2);
        assert_eq!(teal.error_css().matches("--on-accent:#").count(), 2);
    }

    #[test]
    fn a_colour_is_six_hex_digits_after_a_hash() {
        assert_eq!(Rgb::parse("#3366ff"), Some(Rgb([0x33, 0x66, 0xff])));
        assert_eq!(Rgb::parse("#3366FF"), Some(Rgb([0x33, 0x66, 0xff])));
        assert_eq!(Rgb([0, 10, 255]).hex(), "#000aff");
        for bad in [
            "",
            "#",
            "3366ff",
            "#36f",
            "#3366f",
            "#3366fff",
            "#3366ff80",
            "#3366fg",
            "#+366ff",
            "# 366ff",
            "#336ééf",
            "red",
            "rgb(0,0,0)",
        ] {
            assert_eq!(Rgb::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn ids_go_there_and_back() {
        for theme in ThemeId::ALL {
            assert_eq!(ThemeId::from_id(theme.id()), Some(theme));
            assert_eq!(serde_json::to_value(theme).unwrap(), theme.id());
        }
        for corners in Corners::ALL {
            assert_eq!(Corners::from_id(corners.id()), Some(corners));
            assert_eq!(serde_json::to_value(corners).unwrap(), corners.id());
        }
        assert_eq!(ThemeId::from_id("Blue"), None);
        assert_eq!(Corners::from_id(""), None);
    }
}
