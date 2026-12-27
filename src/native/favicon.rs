//! Tab favicons. WebView2 fetches and decodes the page's icon and hands it
//! back re-encoded as PNG; only that PNG, checked and size-capped, reaches
//! the UI, as a `data:` URL it may only use as an `<img src>`. The icon's
//! own URL (FaviconUri) never leaves this module: the UI would have to load
//! it, from the network, in the profile it shares with the pages.

use super::Proxy;
use crate::tabs::TabId;
use wry::WebView;

/// Largest icon accepted (the PNG WebView2 re-encodes, before base64).
pub const MAX_ICON_BYTES: usize = 32 * 1024;

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Largest icon side accepted, in pixels. A tiny PNG can still declare a
/// huge image (it compresses well), and the UI would decode it in full.
pub const MAX_ICON_SIDE: u32 = 256;

/// Signature, then the IHDR chunk: length, type, data (13 bytes), CRC.
const PNG_HEADER_LEN: usize = 8 + 4 + 4 + 13 + 4;

/// Width and height from the IHDR chunk, which must come first.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < PNG_HEADER_LEN || !bytes.starts_with(&PNG_MAGIC) || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    Some((be(16), be(20)))
}

/// What every icon `data:` URL starts with (the only shape the UI accepts).
pub const PNG_DATA_PREFIX: &str = "data:image/png;base64,";

/// `data:image/png;base64,...` for a PNG of at most `MAX_ICON_BYTES` and at
/// most `MAX_ICON_SIDE` pixels a side, else None. The UI accepts nothing but
/// this exact shape (see strip.js).
pub fn png_data_url(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_ICON_BYTES {
        return None;
    }
    let (w, h) = png_size(bytes)?;
    if !(1..=MAX_ICON_SIDE).contains(&w) || !(1..=MAX_ICON_SIDE).contains(&h) {
        return None;
    }
    let mut s = String::with_capacity(PNG_DATA_PREFIX.len() + bytes.len().div_ceil(3) * 4);
    s.push_str(PNG_DATA_PREFIX);
    push_base64(&mut s, bytes);
    Some(s)
}

/// Standard base64 with padding (RFC 4648 section 4).
pub fn push_base64(out: &mut String, bytes: &[u8]) {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
}

/// Whose icon a tab's icon URL is. For a moment after a new page opens
/// WebView2 still gives the icon URL of the page before; a load that completes
/// in that moment would put the old site's icon under the new site's name.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
struct IconOwner {
    url: String,
    site: String,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl IconOwner {
    /// WebView2 gives `url` as the icon of a page of `site`. True if the icon
    /// may be remembered for `site`: the URL is a new one, or was this site's
    /// already. One first seen on another site is either left over from it or
    /// shared with it, which look the same here, so it is not remembered.
    fn may_keep(&mut self, url: &str, site: &str) -> bool {
        if self.url != url {
            *self = Self { url: url.to_string(), site: site.to_string() };
        }
        self.site == site
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::{PageEvent, UserEvent};
    use crate::native::capture::read_capped;
    use crate::url::is_web_url;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::core::{BOOL, Interface, PWSTR};
    use wry::WebViewExtWindows;

    /// The site (see `history::site_of`) to remember the icon of the page in
    /// `wv` for, if the page has one: it is a web page and WebView2 has an
    /// icon URL for it (FaviconUri is empty for about:blank and for pages that
    /// link no icon and have no `/favicon.ico`). Empty if the icon may be
    /// another site's (see `IconOwner`). The icon's URL is only compared,
    /// never passed on.
    fn own_icon_site(wv: &ICoreWebView2_15, owner: &RefCell<IconOwner>) -> Option<String> {
        let read = |get: &dyn Fn(&mut PWSTR) -> windows::core::Result<()>| {
            let mut s = PWSTR::null();
            get(&mut s).map(|_| take_pwstr(s)).unwrap_or_default()
        };
        // SAFETY: UI thread, owned interfaces, out parameters (module docs):
        // `read` passes a PWSTR local and hands it to `take_pwstr` once.
        let source = read(&|s| unsafe { wv.Source(s) });
        // SAFETY: as for Source just above.
        let icon = read(&|s| unsafe { wv.FaviconUri(s) });
        let site = crate::history::site_of(&source);
        let keep = owner.borrow_mut().may_keep(&icon, site);
        (is_web_url(&source) && !icon.is_empty()).then(|| if keep { site.to_string() } else { String::new() })
    }

    /// Asks WebView2 for the current icon. Only the newest request's answer
    /// counts (`latest`), so a slow answer for the previous page can never
    /// overwrite the next page's icon.
    ///
    /// GetFavicon never says "none": for a page without an icon (about:blank,
    /// a site with no `/favicon.ico`) it answers with WebView2's generic
    /// placeholder, a valid PNG. That is not the page's icon, so a page
    /// without one of its own gets None and GetFavicon is not asked at all.
    fn request(wv: &ICoreWebView2, tab: TabId, proxy: &Proxy, latest: &Rc<Cell<u64>>, owner: &RefCell<IconOwner>) {
        let Ok(wv) = wv.cast::<ICoreWebView2_15>() else { return };
        let me = latest.get() + 1;
        latest.set(me);
        let Some(site) = own_icon_site(&wv, owner) else {
            let _ = proxy.send_event(UserEvent::Page(tab, PageEvent::Favicon { icon: None, site: String::new() }));
            return;
        };
        let (p, latest) = (proxy.clone(), latest.clone());
        let done = GetFaviconCompletedHandler::create(Box::new(move |hr, stream| {
            if latest.get() != me {
                return Ok(());
            }
            let icon = match (hr, stream) {
                (Ok(()), Some(s)) => read_capped(&s, MAX_ICON_BYTES).and_then(|b| png_data_url(&b)),
                _ => None,
            };
            let _ = p.send_event(UserEvent::Page(tab, PageEvent::Favicon { icon, site: site.clone() }));
            Ok(())
        }));
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs).
        unsafe {
            let _ = wv.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &done);
        }
    }

    /// Keeps the tab's icon current: fetched when the page's icon changes and
    /// when a load completes (a new page with the same icon URL raises no
    /// FaviconChanged), dropped as soon as a new document starts and whenever
    /// the page has no icon of its own (see `request`).
    /// Runtimes without ICoreWebView2_15 simply show no icons.
    pub fn attach_favicon(view: &WebView, tab: TabId, proxy: &Proxy) -> windows::core::Result<()> {
        let wv = view.webview();
        let Ok(wv15) = wv.cast::<ICoreWebView2_15>() else { return Ok(()) };
        let latest = Rc::new(Cell::new(0u64));
        let owner = Rc::new(RefCell::new(IconOwner::default()));
        let mut token = 0i64;
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs).
        unsafe {
            let (p, l, o) = (proxy.clone(), latest.clone(), owner.clone());
            wv15.add_FaviconChanged(
                &FaviconChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(wv) = wv {
                        request(&wv, tab, &p, &l, &o);
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            let (p, l, o) = (proxy.clone(), latest.clone(), owner);
            wv.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(wv) = wv {
                        request(&wv, tab, &p, &l, &o);
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            let (p, l) = (proxy.clone(), latest);
            wv.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |_, args| {
                    let mut new_doc = BOOL(0);
                    if let Some(args) = args {
                        args.IsNewDocument(&mut new_doc)?;
                    }
                    if new_doc.as_bool() {
                        // Any answer still in flight belongs to the old page.
                        l.set(l.get() + 1);
                        let _ =
                            p.send_event(UserEvent::Page(tab, PageEvent::Favicon { icon: None, site: String::new() }));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    // Reading WebView2's stream, on an in-memory one. Asking WebView2 for
    // the icon is the in-app self-test's.
    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
        use windows::Win32::UI::Shell::SHCreateMemStream;

        fn stream(bytes: &[u8]) -> IStream {
            // SAFETY: the bytes are copied into the new stream.
            unsafe { SHCreateMemStream(Some(bytes)) }.expect("a memory stream")
        }

        #[test]
        fn reads_a_whole_stream_up_to_the_cap() {
            assert_eq!(read_capped(&stream(&[]), MAX_ICON_BYTES), Some(Vec::new()));
            let full: Vec<u8> = (0..MAX_ICON_BYTES).map(|i| i as u8).collect();
            assert_eq!(read_capped(&stream(&full), MAX_ICON_BYTES), Some(full.clone()), "exactly at the cap");
            let over = vec![7u8; MAX_ICON_BYTES + 1];
            assert_eq!(read_capped(&stream(&over), MAX_ICON_BYTES), None, "one byte over");
            assert_eq!(read_capped(&stream(&vec![7u8; 4 * MAX_ICON_BYTES]), MAX_ICON_BYTES), None);
        }

        #[test]
        fn reads_from_the_start_wherever_the_stream_was() {
            let s = stream(b"0123456789");
            // SAFETY: an owned stream; the new-position out parameter is
            // left out.
            unsafe { s.Seek(4, STREAM_SEEK_SET, None) }.expect("seek");
            assert_eq!(read_capped(&s, MAX_ICON_BYTES).as_deref(), Some(&b"0123456789"[..]));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn attach_favicon(_: &WebView, _: TabId, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG signature and IHDR for a `w` x `h` image, padded to `len` bytes.
    fn png_sized(len: usize, w: u32, h: u32) -> Vec<u8> {
        let mut v = PNG_MAGIC.to_vec();
        v.extend_from_slice(&13u32.to_be_bytes());
        v.extend_from_slice(b"IHDR");
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0]);
        v.extend_from_slice(&[0; 4]); // CRC (not checked)
        assert!(len >= v.len());
        v.resize(len, 0xAB);
        v
    }

    fn png(len: usize) -> Vec<u8> {
        png_sized(len, 16, 16)
    }

    #[test]
    fn an_icon_is_not_kept_for_the_site_after_its_own() {
        let mut o = IconOwner::default();
        let icon = "https://a.com/icon.png";
        assert!(o.may_keep(icon, "a.com"));
        assert!(o.may_keep(icon, "a.com"), "the site's next page");
        // b.com has no icon; its load completes before WebView2 lets go of
        // the last one.
        assert!(!o.may_keep(icon, "b.com"));
        assert!(!o.may_keep(icon, "b.com"), "asked again");
        o.may_keep("", "b.com");
        assert!(o.may_keep("https://c.com/icon.png", "c.com"), "a new icon");
        assert!(o.may_keep(icon, "a.com"), "back on the first site");
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            let mut s = String::new();
            push_base64(&mut s, input.as_bytes());
            assert_eq!(s, want, "{input:?}");
        }
        let mut s = String::new();
        push_base64(&mut s, &[0xFB, 0xFF, 0xBF]);
        assert_eq!(s, "+/+/", "both high symbols");
    }

    #[test]
    fn accepts_only_small_pngs() {
        let ok = png_data_url(&png(PNG_HEADER_LEN)).expect("smallest accepted");
        assert!(ok.starts_with("data:image/png;base64,iVBORw0KGg"), "{ok}");
        assert!(png_data_url(&png(MAX_ICON_BYTES)).is_some(), "exactly at the cap");
        assert_eq!(png_data_url(&png(MAX_ICON_BYTES + 1)), None, "one byte over");
        assert_eq!(png_data_url(&PNG_MAGIC), None, "magic alone is no image");
        assert_eq!(png_data_url(&[]), None);
        let mut gif = b"GIF89a".to_vec();
        gif.resize(64, 0);
        assert_eq!(png_data_url(&gif), None, "not a PNG");
        let mut svg = b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec();
        svg.resize(64, b' ');
        assert_eq!(png_data_url(&svg), None, "never SVG (scriptable)");
        let mut bad = png(64);
        bad[7] = 0;
        assert_eq!(png_data_url(&bad), None, "last magic byte wrong");
        assert_eq!(png_data_url(&png(64)[..PNG_HEADER_LEN - 1]), None, "IHDR cut short");
    }

    #[test]
    fn caps_pixel_dimensions() {
        assert!(png_data_url(&png_sized(64, 1, 1)).is_some(), "1x1");
        assert!(png_data_url(&png_sized(64, 256, 256)).is_some(), "exactly at the side cap");
        assert!(png_data_url(&png_sized(64, 256, 1)).is_some(), "wide but in bounds");
        assert_eq!(png_data_url(&png_sized(64, 257, 16)), None, "too wide");
        assert_eq!(png_data_url(&png_sized(64, 16, 257)), None, "too tall");
        assert_eq!(png_data_url(&png_sized(64, 100_000, 100_000)), None, "decompression bomb");
        assert_eq!(png_data_url(&png_sized(64, u32::MAX, 16)), None, "absurd width");
        assert_eq!(png_data_url(&png_sized(64, 0, 16)), None, "zero width");
        assert_eq!(png_data_url(&png_sized(64, 16, 0)), None, "zero height");
    }

    #[test]
    fn requires_ihdr_first() {
        let mut v = png(64);
        v[12..16].copy_from_slice(b"IDAT");
        assert_eq!(png_data_url(&v), None, "another chunk first");
        let mut v = png(64);
        v[12..16].copy_from_slice(b"ihdr");
        assert_eq!(png_data_url(&v), None, "case matters");
        let mut v = PNG_MAGIC.to_vec();
        v.resize(64, 0xAB);
        assert_eq!(png_data_url(&v), None, "magic and filler, no IHDR");
    }

    #[test]
    fn data_url_has_only_base64_characters() {
        let bytes: Vec<u8> = png(PNG_HEADER_LEN).into_iter().chain((0..=255u8).cycle().take(1000)).collect();
        let url = png_data_url(&bytes).unwrap();
        let body = url.strip_prefix("data:image/png;base64,").unwrap();
        assert_eq!(body.len(), bytes.len().div_ceil(3) * 4);
        assert!(body.bytes().all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c)));
    }
}
