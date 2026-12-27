//! Reading a picked picture with Windows' own codecs (the Windows Imaging
//! Component) and writing it back as a JPEG, for the new tab page's
//! background (`newtab_picture`, which checks the file before it comes here).
//!
//! These run on a worker thread, never the UI one, and each call joins that
//! thread to COM and leaves it again.

use crate::newtab_picture::{Bgr, Kind, Problem};

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::newtab_picture::{fit, within_limits};
    use windows::Win32::Foundation::{E_FAIL, E_OUTOFMEMORY};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_ContainerFormatWebp,
        GUID_VendorMicrosoft, GUID_VendorMicrosoftBuiltIn, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppPBGRA,
        IWICBitmapDecoder, IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
        WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IStream,
        STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::core::{Error, Interface, Result};

    /// This thread's membership of COM, left when dropped.
    struct Apartment(bool);

    impl Apartment {
        fn join() -> Self {
            // SAFETY: no reserved pointer. A thread already in another kind
            // of apartment keeps it (an error, and nothing to leave).
            let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self(joined.is_ok())
        }
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: balances the CoInitializeEx of `join` (S_FALSE
                // included), on the same thread: the value stays in the
                // function that made it, which declares it before any COM
                // object is made, so it is dropped after all of them.
                unsafe { CoUninitialize() };
            }
        }
    }

    fn factory() -> Result<IWICImagingFactory> {
        // SAFETY: an in-process class of Windows'; no outer object.
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
    }

    /// Whether `decoder` is Windows' own. The vendor `CreateDecoder` is given
    /// is only what it prefers: another maker's codec for the type is handed
    /// out when that one is missing.
    fn is_windows_own(decoder: &IWICBitmapDecoder) -> Result<bool> {
        // SAFETY: an owned decoder on this thread; no arguments but the ones
        // the wrappers make.
        let vendor = unsafe { decoder.GetDecoderInfo()?.GetVendorGUID()? };
        Ok(vendor == GUID_VendorMicrosoft || vendor == GUID_VendorMicrosoftBuiltIn)
    }

    /// The picture in `bytes`, which `newtab_picture::check` said is a
    /// `kind`, on white, no side over `max_side`.
    pub fn decode_picture(bytes: &[u8], kind: Kind, max_side: u32) -> std::result::Result<Bgr, Problem> {
        let _com = Apartment::join();
        read(bytes, kind, max_side).unwrap_or_else(|e| {
            log!("Windows cannot read the picked picture: {e}");
            Err(Problem::NotAPicture)
        })
    }

    fn read(bytes: &[u8], kind: Kind, max_side: u32) -> Result<std::result::Result<Bgr, Problem>> {
        let factory = factory()?;
        // SAFETY: the stream takes its own copy of `bytes`.
        let stream = unsafe { SHCreateMemStream(Some(bytes)) }.ok_or_else(|| Error::from(E_OUTOFMEMORY))?;
        // Only a codec of the type the bytes were checked as, and only
        // Windows' own: the decoder is made for that container, not guessed
        // from the data.
        let container = match kind {
            Kind::Png => GUID_ContainerFormatPng,
            Kind::Jpeg => GUID_ContainerFormatJpeg,
            Kind::Webp => GUID_ContainerFormatWebp,
        };
        // SAFETY: owned interfaces on this thread; the GUIDs and the two out
        // parameters are locals or statics of the types the calls take.
        let decoder = unsafe { factory.CreateDecoder(&container, &GUID_VendorMicrosoftBuiltIn)? };
        // (Before it is given a byte of the file.)
        if !is_windows_own(&decoder)? {
            log!("no codec of Windows' own for the picked picture");
            return Ok(Err(Problem::NotAPicture));
        }
        // SAFETY: as above.
        let (frame, width, height) = unsafe {
            decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let (mut width, mut height) = (0, 0);
            frame.GetSize(&mut width, &mut height)?;
            (frame, width, height)
        };
        // Again, on what the codec is about to decode.
        if let Err(problem) = within_limits(width, height) {
            return Ok(Err(problem));
        }
        let (to_width, to_height) = fit(width, height, max_side);
        // (Both at most `max_side`, a few thousand: no overflow.)
        let stride = to_width.saturating_mul(4);
        let mut premultiplied = vec![0u8; (stride as usize).saturating_mul(to_height as usize)];
        // SAFETY: owned interfaces on this thread; the pixel format is a
        // static; `CopyPixels` is told the buffer's length by the slice and
        // fails if the whole picture at `stride` does not fit in it.
        unsafe {
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let source: IWICBitmapSource = if (to_width, to_height) == (width, height) {
                converter.cast()?
            } else {
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&converter, to_width, to_height, WICBitmapInterpolationModeFant)?;
                scaler.cast()?
            };
            source.CopyPixels(std::ptr::null(), stride, &mut premultiplied)?;
        }
        // Over white: with the colour already multiplied by the alpha, the
        // white that shows through is what the alpha leaves.
        let mut pixels = Vec::with_capacity(premultiplied.len() / 4 * 3);
        for &[b, g, r, a] in premultiplied.as_chunks::<4>().0 {
            let white = 255 - a;
            pixels.extend_from_slice(&[b.saturating_add(white), g.saturating_add(white), r.saturating_add(white)]);
        }
        Ok(Bgr::new(to_width, to_height, pixels).ok_or(Problem::NotAPicture))
    }

    /// `picture` made smaller, so that neither side is over `max_side`.
    pub fn scale_picture(picture: &Bgr, max_side: u32) -> std::result::Result<Bgr, Problem> {
        let _com = Apartment::join();
        scale(picture, max_side).unwrap_or_else(|e| {
            log!("Windows cannot scale the new tab picture: {e}");
            Err(Problem::NotSaved)
        })
    }

    fn scale(picture: &Bgr, max_side: u32) -> Result<std::result::Result<Bgr, Problem>> {
        let factory = factory()?;
        let (width, height) = fit(picture.width(), picture.height(), max_side);
        // (Neither side is longer than the picture's, whose bytes are in
        // memory: no overflow.)
        let stride = width.saturating_mul(3);
        let mut pixels = vec![0u8; (stride as usize).saturating_mul(height as usize)];
        // SAFETY: owned interfaces on this thread; the pixel format is a
        // static; the bitmap takes its own copy of the pixels, whose length
        // the slice tells and `Bgr` holds to three bytes a pixel;
        // `CopyPixels` is told the buffer's length by the slice and fails if
        // the whole picture at `stride` does not fit in it.
        unsafe {
            let whole = factory.CreateBitmapFromMemory(
                picture.width(),
                picture.height(),
                &GUID_WICPixelFormat24bppBGR,
                picture.width().saturating_mul(3),
                picture.pixels(),
            )?;
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&whole, width, height, WICBitmapInterpolationModeFant)?;
            // The buffer is laid out for three bytes a pixel.
            if scaler.GetPixelFormat()? != GUID_WICPixelFormat24bppBGR {
                return Err(Error::from(E_FAIL));
            }
            scaler.CopyPixels(std::ptr::null(), stride, &mut pixels)?;
        }
        Ok(Bgr::new(width, height, pixels).ok_or(Problem::NotSaved))
    }

    /// `picture` as a JPEG.
    pub fn encode_jpeg(picture: &Bgr) -> std::result::Result<Vec<u8>, Problem> {
        let _com = Apartment::join();
        write(picture).map_err(|e| {
            log!("Windows cannot write the new tab picture: {e}");
            Problem::NotSaved
        })
    }

    fn write(picture: &Bgr) -> Result<Vec<u8>> {
        let factory = factory()?;
        // SAFETY: an empty stream of its own, which grows as it is written.
        let stream = unsafe { SHCreateMemStream(None) }.ok_or_else(|| Error::from(E_OUTOFMEMORY))?;
        // SAFETY: owned interfaces on this thread; every out parameter is a
        // local of the type written; `WritePixels` is told the buffer's
        // length by the slice, which `Bgr` holds to three bytes a pixel.
        unsafe {
            let encoder = factory.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut options) = (None, None);
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or_else(|| Error::from(E_FAIL))?;
            frame.Initialize(options.as_ref())?;
            frame.SetSize(picture.width(), picture.height())?;
            let mut format = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format)?;
            // The encoder answers with what it will take.
            if format != GUID_WICPixelFormat24bppBGR {
                return Err(Error::from(E_FAIL));
            }
            frame.WritePixels(picture.height(), picture.width().saturating_mul(3), picture.pixels())?;
            frame.Commit()?;
            encoder.Commit()?;
        }
        contents(&stream)
    }

    /// Everything written to the memory stream `stream`.
    fn contents(stream: &IStream) -> Result<Vec<u8>> {
        let mut stat = STATSTG::default();
        // SAFETY: an owned stream on this thread; `stat` is a local of the
        // type written, and STATFLAG_NONAME leaves no string to free.
        unsafe {
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
        }
        // (A picture encoded here is at most a few megabytes.)
        let length = u32::try_from(stat.cbSize).map_err(|_| Error::from(E_FAIL))?;
        let mut bytes = vec![0u8; length as usize];
        let mut read = 0u32;
        // SAFETY: `bytes` has room for the `length` bytes asked for and
        // `read` is a local; both outlive the call.
        unsafe { stream.Read(bytes.as_mut_ptr().cast(), length, Some(&mut read)).ok()? };
        if read != length {
            return Err(Error::from(E_FAIL));
        }
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn decode_picture(_: &[u8], _: Kind, _: u32) -> std::result::Result<Bgr, Problem> {
        Err(Problem::NotAPicture)
    }

    pub fn scale_picture(_: &Bgr, _: u32) -> std::result::Result<Bgr, Problem> {
        Err(Problem::NotSaved)
    }

    pub fn encode_jpeg(_: &Bgr) -> std::result::Result<Vec<u8>, Problem> {
        Err(Problem::NotSaved)
    }
}

pub use imp::*;

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;
    use crate::newtab_picture::tests::real_png;

    /// A clear pixel shows white, not black, in a JPEG.
    #[test]
    fn transparency_is_put_on_white() {
        let picture = decode_picture(&real_png(4, 4, [0, 0, 0, 0]), Kind::Png, 2560).unwrap();
        assert_eq!((picture.width(), picture.height()), (4, 4));
        assert!(picture.pixels().iter().all(|&b| b == 255));
    }

    /// A 1x1 lossless WebP. Windows has its WebP decoder as a component of
    /// its own, which a server may lack: then the file is refused.
    #[test]
    fn a_webp_is_decoded_or_refused() {
        let webp: &[u8] = b"RIFF\x1a\0\0\0WEBPVP8L\x0d\0\0\0\x2f\0\0\0\x10\x07\x10\x11\x11\x88\x88\xfe\x07\0";
        assert!(crate::newtab_picture::check(webp).is_ok());
        match decode_picture(webp, Kind::Webp, 2560) {
            Ok(picture) => assert_eq!((picture.width(), picture.height()), (1, 1)),
            Err(problem) => assert_eq!(problem, Problem::NotAPicture),
        }
    }

    /// The smaller copy is the decoded picture scaled, its channels in place.
    #[test]
    fn a_decoded_picture_is_scaled_without_reading_the_file_again() {
        let pixels = [10u8, 20, 30].repeat(100 * 50);
        let picture = Bgr::new(100, 50, pixels).unwrap();
        let small = scale_picture(&picture, 10).unwrap();
        assert_eq!((small.width(), small.height()), (10, 5));
        assert!(small.pixels().chunks(3).all(|p| p == [10, 20, 30]), "{:?}", &small.pixels()[..6]);
    }
}
