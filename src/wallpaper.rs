//! The ready wallpapers, and the image behind the window: which one it is,
//! and how the strip and the new tab page get it.
//!
//! The wallpapers are drawn by `assets/make_wallpapers.py` and built into the
//! program. They are the only SVG Taser shows as a background (a picked
//! picture may not be one, `newtab_picture`), and they are only ever drawn as
//! images, never put into a page as markup.
//!
//! The strip loads the image from its own origin (`/wall/…`, `ui`); content
//! tabs cannot reach that origin. The new tab page, which is written into a
//! blank tab, gets it as a `data:` URL (`newtab`).

use std::borrow::Cow;
use std::sync::{Arc, PoisonError, RwLock};

use serde::{Deserialize, Serialize};

use crate::i18n;
use crate::theme::Rgb;

/// One of the ready wallpapers.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Wallpaper {
    #[default]
    Aurora,
    Dunes,
    Peaks,
    Waves,
    Night,
    Sunset,
    Forest,
    Ocean,
    Blossom,
    Neon,
    Mono,
    Paper,
}

/// What a wallpaper's `data:` URL starts with.
pub const DATA_PREFIX: &str = "data:image/svg+xml;base64,";

impl Wallpaper {
    /// In the order the gallery shows them.
    pub const ALL: [Self; 12] = [
        Self::Aurora,
        Self::Dunes,
        Self::Peaks,
        Self::Waves,
        Self::Night,
        Self::Sunset,
        Self::Forest,
        Self::Ocean,
        Self::Blossom,
        Self::Neon,
        Self::Mono,
        Self::Paper,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Aurora => "aurora",
            Self::Dunes => "dunes",
            Self::Peaks => "peaks",
            Self::Waves => "waves",
            Self::Night => "night",
            Self::Sunset => "sunset",
            Self::Forest => "forest",
            Self::Ocean => "ocean",
            Self::Blossom => "blossom",
            Self::Neon => "neon",
            Self::Mono => "mono",
            Self::Paper => "paper",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.id() == id)
    }

    /// Its translated name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Aurora => i18n::t("settings.wallpaper.aurora"),
            Self::Dunes => i18n::t("settings.wallpaper.dunes"),
            Self::Peaks => i18n::t("settings.wallpaper.peaks"),
            Self::Waves => i18n::t("settings.wallpaper.waves"),
            Self::Night => i18n::t("settings.wallpaper.night"),
            Self::Sunset => i18n::t("settings.wallpaper.sunset"),
            Self::Forest => i18n::t("settings.wallpaper.forest"),
            Self::Ocean => i18n::t("settings.wallpaper.ocean"),
            Self::Blossom => i18n::t("settings.wallpaper.blossom"),
            Self::Neon => i18n::t("settings.wallpaper.neon"),
            Self::Mono => i18n::t("settings.wallpaper.mono"),
            Self::Paper => i18n::t("settings.wallpaper.paper"),
        }
    }

    /// The colour the theme "match the background" is made from.
    pub fn seed(self) -> Rgb {
        match self {
            Self::Aurora => Rgb([0x23, 0xb5, 0x8f]),
            Self::Dunes => Rgb([0xc9, 0x74, 0x3f]),
            Self::Peaks => Rgb([0x58, 0x7c, 0x9d]),
            Self::Waves => Rgb([0x2f, 0x86, 0xee]),
            Self::Night => Rgb([0x6b, 0x5b, 0xd6]),
            Self::Sunset => Rgb([0xd9, 0x57, 0x7a]),
            Self::Forest => Rgb([0x43, 0x7a, 0x66]),
            Self::Ocean => Rgb([0x0a, 0x7f, 0xa6]),
            Self::Blossom => Rgb([0xec, 0x75, 0x99]),
            Self::Neon => Rgb([0xd4, 0x3f, 0xb0]),
            Self::Mono => Rgb([0x7a, 0x7e, 0x87]),
            Self::Paper => Rgb([0x53, 0x71, 0x6a]),
        }
    }

    /// Whether what the new tab page writes on it is white, not black: chosen
    /// by looking at each behind the page, where the small labels are first.
    pub fn light_text(self) -> bool {
        match self {
            Self::Dunes | Self::Peaks | Self::Blossom | Self::Paper => false,
            Self::Aurora
            | Self::Waves
            | Self::Night
            | Self::Sunset
            | Self::Forest
            | Self::Ocean
            | Self::Neon
            | Self::Mono => true,
        }
    }

    pub fn svg(self) -> &'static str {
        match self {
            Self::Aurora => include_str!("../assets/wallpapers/aurora.svg"),
            Self::Dunes => include_str!("../assets/wallpapers/dunes.svg"),
            Self::Peaks => include_str!("../assets/wallpapers/peaks.svg"),
            Self::Waves => include_str!("../assets/wallpapers/waves.svg"),
            Self::Night => include_str!("../assets/wallpapers/night.svg"),
            Self::Sunset => include_str!("../assets/wallpapers/sunset.svg"),
            Self::Forest => include_str!("../assets/wallpapers/forest.svg"),
            Self::Ocean => include_str!("../assets/wallpapers/ocean.svg"),
            Self::Blossom => include_str!("../assets/wallpapers/blossom.svg"),
            Self::Neon => include_str!("../assets/wallpapers/neon.svg"),
            Self::Mono => include_str!("../assets/wallpapers/mono.svg"),
            Self::Paper => include_str!("../assets/wallpapers/paper.svg"),
        }
    }

    /// The wallpaper as a `data:` URL, for the new tab page.
    pub fn data_url(self) -> String {
        let mut url = String::from(DATA_PREFIX);
        crate::native::push_base64(&mut url, self.svg().as_bytes());
        url
    }
}

/// The wallpapers as the settings page's gallery takes them: id and
/// translated name.
pub fn choices() -> Vec<(&'static str, &'static str)> {
    Wallpaper::ALL.iter().map(|w| (w.id(), w.name())).collect()
}

/// The image behind the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    Art(Wallpaper),
    /// The user's own picture; its number tells one from the next
    /// (`newtab_look::State::picture`).
    Picture(u32),
}

impl Backdrop {
    /// Where the strip's page loads it from.
    pub fn src(self) -> String {
        match self {
            Self::Art(wallpaper) => format!("/wall/{}.svg", wallpaper.id()),
            // (The number makes a new picture a new address: the old one is
            // not shown from what the page holds.)
            Self::Picture(number) => format!("/wall/picture.jpg?n={number}"),
        }
    }
}

/// The user's picture as the strip is served it: the JPEG Taser keeps
/// (`newtab_picture`). Here because the resource handler has no way to the
/// app's state.
static PICTURE: RwLock<Option<Arc<[u8]>>> = RwLock::new(None);

/// Sets what `/wall/picture.jpg` gives; None: nothing.
pub fn set_picture(jpeg: Option<Arc<[u8]>>) {
    // Written whole, so a poisoned lock still holds a good value.
    *PICTURE.write().unwrap_or_else(PoisonError::into_inner) = jpeg;
}

/// The bytes and type behind `path` (no query) of the UI's origin.
pub fn asset(path: &str) -> Option<(Cow<'static, [u8]>, &'static str)> {
    let name = path.strip_prefix("/wall/")?;
    if name == "picture.jpg" {
        let picture = PICTURE.read().unwrap_or_else(PoisonError::into_inner);
        return picture.as_deref().map(|jpeg| (Cow::Owned(jpeg.to_vec()), "image/jpeg"));
    }
    let wallpaper = Wallpaper::from_id(name.strip_suffix(".svg")?)?;
    Some((Cow::Borrowed(wallpaper.svg().as_bytes()), "image/svg+xml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_go_there_and_back_and_anything_else_is_refused() {
        for wallpaper in Wallpaper::ALL {
            assert_eq!(Wallpaper::from_id(wallpaper.id()), Some(wallpaper));
            assert_eq!(serde_json::to_value(wallpaper).unwrap(), wallpaper.id());
        }
        for bad in ["", "Aurora", "aurora.svg", "../aurora", "picture"] {
            assert_eq!(Wallpaper::from_id(bad), None, "{bad:?}");
        }
    }

    /// They are images and nothing else: no script, no handler, nothing that
    /// loads from elsewhere. Drawn the same way by the strip and the page, so
    /// their two halves line up.
    #[test]
    fn the_art_is_inert_svg_that_covers_and_centres() {
        for wallpaper in Wallpaper::ALL {
            let svg = wallpaper.svg();
            let id = wallpaper.id();
            assert!(svg.starts_with("<svg "), "{id}");
            assert!(svg.contains(r#"viewBox="0 0 2560 1440""#), "{id}");
            assert!(svg.contains(r#"preserveAspectRatio="xMidYMid slice""#), "{id}");
            let lower = svg.to_ascii_lowercase();
            for bad in ["<script", "<foreignobject", "<image", " on", "@import"] {
                assert!(!lower.contains(bad), "{id} has {bad}");
            }
            // Every reference is to a shape of the same file.
            for (any, own) in [("href=", "href=\"#"), ("url(", "url(#")] {
                assert_eq!(lower.matches(any).count(), lower.matches(own).count(), "{id}: {any}");
            }
            assert!(svg.len() < 64 * 1024, "{id} is {} bytes", svg.len());
        }
    }

    #[test]
    fn only_the_twelve_wallpapers_and_the_kept_picture_are_served() {
        for wallpaper in Wallpaper::ALL {
            let src = Backdrop::Art(wallpaper).src();
            let (body, mime) = asset(&src).expect("served");
            assert_eq!((&*body, mime), (wallpaper.svg().as_bytes(), "image/svg+xml"));
        }
        assert_eq!(Backdrop::Picture(3).src(), "/wall/picture.jpg?n=3");
        for bad in ["/wall/", "/wall/x.svg", "/wall/aurora", "/wall/aurora.png", "/wall/../app.css", "/aurora.svg"] {
            assert!(asset(bad).is_none(), "{bad}");
        }
        set_picture(Some(Arc::from(&b"jpeg"[..])));
        let (body, mime) = asset("/wall/picture.jpg").expect("served");
        assert_eq!((&*body, mime), (&b"jpeg"[..], "image/jpeg"));
        set_picture(None);
        assert!(asset("/wall/picture.jpg").is_none());
    }
}
