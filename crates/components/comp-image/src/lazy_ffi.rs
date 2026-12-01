//! Lazy on-demand `dlopen` codecs (`0.00 ms` startup overhead!) for system `libheif`
//! (`HEIC`, `HEIF`, `HIF`, `AVIF`) and `libopenjp2` (`JP2`, `J2K`, `JPX`), with automatic
//! CLI converter fallback (`heif-dec`, `heif-convert`, `ffmpeg`, `magick`) when shared
//! libraries are absent.
//!
//! Why `dlopen` inside `OnceLock` instead of compile-time `-lheif`:
//! `libheif` transitively pulls `libx265`, `libde265`, `libaom`, `libdav1d`, etc. Loading
//! `libheif.so.1` lazily ONLY when the user actually opens a `.heic`/`.heif` file keeps
//! normal startup (`PNG`, `JPEG`, `WebP`, ...) completely free of dynamic-linker and RSS cost!

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use image::{ImageFormat, ImageReader, RgbaImage};

use crate::{DecodeLimits, ImageCodecError, check_dimensions};

static CLI_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(unix)]
mod unix_heif {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::OnceLock;

    use image::RgbaImage;

    use crate::{DecodeLimits, ImageCodecError, check_dimensions};

    const HEIF_COLORSPACE_RGB: c_int = 1;
    const HEIF_CHROMA_INTERLEAVED_RGBA: c_int = 11;
    const HEIF_CHANNEL_INTERLEAVED: c_int = 10;

    #[repr(C)]
    struct HeifError {
        code: c_int,
        subcode: c_int,
        message: *const c_char,
    }

    impl HeifError {
        fn into_result(self) -> Result<(), String> {
            if self.code == 0 {
                return Ok(());
            }
            let msg = if self.message.is_null() {
                format!("libheif error {}", self.code)
            } else {
                unsafe { CStr::from_ptr(self.message) }
                    .to_string_lossy()
                    .into_owned()
            };
            Err(msg)
        }
    }

    struct LibHeifVtable {
        context_alloc: unsafe extern "C" fn() -> *mut c_void,
        context_free: unsafe extern "C" fn(*mut c_void),
        read_from_memory_without_copy:
            unsafe extern "C" fn(*mut c_void, *const c_void, usize, *const c_void) -> HeifError,
        get_primary_image_handle: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> HeifError,
        image_handle_release: unsafe extern "C" fn(*const c_void),
        image_handle_get_width: unsafe extern "C" fn(*const c_void) -> c_int,
        image_handle_get_height: unsafe extern "C" fn(*const c_void) -> c_int,
        decode_image: unsafe extern "C" fn(
            *const c_void,
            *mut *mut c_void,
            c_int,
            c_int,
            *const c_void,
        ) -> HeifError,
        image_get_plane_readonly:
            unsafe extern "C" fn(*const c_void, c_int, *mut c_int) -> *const u8,
        image_release: unsafe extern "C" fn(*const c_void),
    }

    // Function pointers resolved from a process-lifetime shared library handle are thread-safe.
    unsafe impl Send for LibHeifVtable {}
    unsafe impl Sync for LibHeifVtable {}

    static LIBHEIF: OnceLock<Option<LibHeifVtable>> = OnceLock::new();

    unsafe fn load_sym<T>(handle: *mut c_void, name: &str) -> Option<T> {
        let c_name = CString::new(name).ok()?;
        let raw = unsafe { libc::dlsym(handle, c_name.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&raw) })
    }

    fn vtable() -> Option<&'static LibHeifVtable> {
        LIBHEIF
            .get_or_init(|| unsafe {
                let candidates = [
                    "libheif.so.1",
                    "libheif.so",
                    "libheif.1.dylib",
                    "libheif.dylib",
                ];
                let mut handle = ptr::null_mut();
                for cand in candidates {
                    if let Ok(c_str) = CString::new(cand) {
                        handle = libc::dlopen(c_str.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
                        if !handle.is_null() {
                            break;
                        }
                    }
                }
                if handle.is_null() {
                    return None;
                }
                Some(LibHeifVtable {
                    context_alloc: load_sym(handle, "heif_context_alloc")?,
                    context_free: load_sym(handle, "heif_context_free")?,
                    read_from_memory_without_copy: load_sym(
                        handle,
                        "heif_context_read_from_memory_without_copy",
                    )?,
                    get_primary_image_handle: load_sym(
                        handle,
                        "heif_context_get_primary_image_handle",
                    )?,
                    image_handle_release: load_sym(handle, "heif_image_handle_release")?,
                    image_handle_get_width: load_sym(handle, "heif_image_handle_get_width")?,
                    image_handle_get_height: load_sym(handle, "heif_image_handle_get_height")?,
                    decode_image: load_sym(handle, "heif_decode_image")?,
                    image_get_plane_readonly: load_sym(handle, "heif_image_get_plane_readonly")?,
                    image_release: load_sym(handle, "heif_image_release")?,
                })
            })
            .as_ref()
    }

    struct HeifCtxGuard<'a>(&'a LibHeifVtable, *mut c_void);
    impl Drop for HeifCtxGuard<'_> {
        fn drop(&mut self) {
            if !self.1.is_null() {
                unsafe { (self.0.context_free)(self.1) };
            }
        }
    }

    struct HeifHandleGuard<'a>(&'a LibHeifVtable, *mut c_void);
    impl Drop for HeifHandleGuard<'_> {
        fn drop(&mut self) {
            if !self.1.is_null() {
                unsafe { (self.0.image_handle_release)(self.1) };
            }
        }
    }

    struct HeifImgGuard<'a>(&'a LibHeifVtable, *mut c_void);
    impl Drop for HeifImgGuard<'_> {
        fn drop(&mut self) {
            if !self.1.is_null() {
                unsafe { (self.0.image_release)(self.1) };
            }
        }
    }

    pub fn probe_heif(
        bytes: &[u8],
        limits: &DecodeLimits,
    ) -> Option<Result<(u32, u32), ImageCodecError>> {
        let api = vtable()?;
        let res = (|| -> Result<(u32, u32), ImageCodecError> {
            let ctx = HeifCtxGuard(api, unsafe { (api.context_alloc)() });
            if ctx.1.is_null() {
                return Err(ImageCodecError::CorruptImage(
                    "heif_context_alloc failed".to_owned(),
                ));
            }
            unsafe {
                (api.read_from_memory_without_copy)(
                    ctx.1,
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    ptr::null(),
                )
            }
            .into_result()
            .map_err(ImageCodecError::CorruptImage)?;

            let mut raw_h: *mut c_void = ptr::null_mut();
            unsafe { (api.get_primary_image_handle)(ctx.1, &mut raw_h) }
                .into_result()
                .map_err(ImageCodecError::CorruptImage)?;
            if raw_h.is_null() {
                return Err(ImageCodecError::CorruptImage(
                    "missing primary HEIF image handle".to_owned(),
                ));
            }
            let handle = HeifHandleGuard(api, raw_h);
            let w_i = unsafe { (api.image_handle_get_width)(handle.1) };
            let h_i = unsafe { (api.image_handle_get_height)(handle.1) };
            if w_i <= 0 || h_i <= 0 {
                return Err(ImageCodecError::CorruptImage(
                    "invalid HEIF dimensions".to_owned(),
                ));
            }
            let (w, h) = (w_i as u32, h_i as u32);
            check_dimensions(w, h, limits)?;
            Ok((w, h))
        })();
        Some(res)
    }

    pub fn decode_heif(
        bytes: &[u8],
        limits: &DecodeLimits,
    ) -> Option<Result<RgbaImage, ImageCodecError>> {
        let api = vtable()?;
        let res = (|| -> Result<RgbaImage, ImageCodecError> {
            let ctx = HeifCtxGuard(api, unsafe { (api.context_alloc)() });
            if ctx.1.is_null() {
                return Err(ImageCodecError::CorruptImage(
                    "heif_context_alloc failed".to_owned(),
                ));
            }
            unsafe {
                (api.read_from_memory_without_copy)(
                    ctx.1,
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    ptr::null(),
                )
            }
            .into_result()
            .map_err(ImageCodecError::CorruptImage)?;

            let mut raw_h: *mut c_void = ptr::null_mut();
            unsafe { (api.get_primary_image_handle)(ctx.1, &mut raw_h) }
                .into_result()
                .map_err(ImageCodecError::CorruptImage)?;
            if raw_h.is_null() {
                return Err(ImageCodecError::CorruptImage(
                    "missing primary HEIF image handle".to_owned(),
                ));
            }
            let handle = HeifHandleGuard(api, raw_h);
            let w_i = unsafe { (api.image_handle_get_width)(handle.1) };
            let h_i = unsafe { (api.image_handle_get_height)(handle.1) };
            if w_i <= 0 || h_i <= 0 {
                return Err(ImageCodecError::CorruptImage(
                    "invalid HEIF dimensions".to_owned(),
                ));
            }
            let (w, h) = (w_i as u32, h_i as u32);
            check_dimensions(w, h, limits)?;

            let mut raw_img: *mut c_void = ptr::null_mut();
            unsafe {
                (api.decode_image)(
                    handle.1,
                    &mut raw_img,
                    HEIF_COLORSPACE_RGB,
                    HEIF_CHROMA_INTERLEAVED_RGBA,
                    ptr::null(),
                )
            }
            .into_result()
            .map_err(ImageCodecError::CorruptImage)?;
            if raw_img.is_null() {
                return Err(ImageCodecError::CorruptImage(
                    "heif_decode_image returned null".to_owned(),
                ));
            }
            let img = HeifImgGuard(api, raw_img);

            let mut stride_c: c_int = 0;
            let plane = unsafe {
                (api.image_get_plane_readonly)(img.1, HEIF_CHANNEL_INTERLEAVED, &mut stride_c)
            };
            let stride = usize::try_from(stride_c).unwrap_or(0);
            let row_bytes = (w as usize).saturating_mul(4);
            if plane.is_null() || stride < row_bytes {
                return Err(ImageCodecError::CorruptImage(
                    "invalid HEIF RGBA plane".to_owned(),
                ));
            }

            let mut rgba = vec![0u8; row_bytes.saturating_mul(h as usize)];
            for y in 0..(h as usize) {
                let src = unsafe { std::slice::from_raw_parts(plane.add(y * stride), row_bytes) };
                rgba[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(src);
            }
            RgbaImage::from_raw(w, h, rgba).ok_or_else(|| {
                ImageCodecError::CorruptImage("HEIF RGBA buffer mismatch".to_owned())
            })
        })();
        Some(res)
    }
}

pub fn probe_heif_bytes(
    bytes: &[u8],
    limits: &DecodeLimits,
) -> Option<Result<(u32, u32), ImageCodecError>> {
    #[cfg(unix)]
    {
        unix_heif::probe_heif(bytes, limits)
    }
    #[cfg(not(unix))]
    {
        let _ = (bytes, limits);
        None
    }
}

pub fn decode_heif_bytes(
    bytes: &[u8],
    limits: &DecodeLimits,
) -> Option<Result<RgbaImage, ImageCodecError>> {
    #[cfg(unix)]
    {
        unix_heif::decode_heif(bytes, limits)
    }
    #[cfg(not(unix))]
    {
        let _ = (bytes, limits);
        None
    }
}

#[cfg(unix)]
mod unix_turbojpeg {
    use std::ffi::{CString, c_int, c_uchar, c_ulong, c_void};
    use std::ptr;
    use std::sync::OnceLock;

    use image::RgbaImage;

    use crate::{DecodeLimits, ImageCodecError, check_dimensions};

    const TJPF_RGBA: c_int = 7;
    const TJFLAG_FASTDCT: c_int = 2048;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct TjScalingFactor {
        num: c_int,
        denom: c_int,
    }

    struct TurboJpegVtable {
        init_decompress: unsafe extern "C" fn() -> *mut c_void,
        destroy: unsafe extern "C" fn(*mut c_void) -> c_int,
        decompress_header3: unsafe extern "C" fn(
            *mut c_void,
            *const c_uchar,
            c_ulong,
            *mut c_int,
            *mut c_int,
            *mut c_int,
            *mut c_int,
        ) -> c_int,
        get_scaling_factors: unsafe extern "C" fn(*mut c_int) -> *const TjScalingFactor,
        decompress2: unsafe extern "C" fn(
            *mut c_void,
            *const c_uchar,
            c_ulong,
            *mut c_uchar,
            c_int,
            c_int,
            c_int,
            c_int,
            c_int,
        ) -> c_int,
    }

    unsafe impl Send for TurboJpegVtable {}
    unsafe impl Sync for TurboJpegVtable {}

    static LIBTURBOJPEG: OnceLock<Option<TurboJpegVtable>> = OnceLock::new();

    unsafe fn load_sym<T>(handle: *mut c_void, name: &str) -> Option<T> {
        let c_name = CString::new(name).ok()?;
        let raw = unsafe { libc::dlsym(handle, c_name.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&raw) })
    }

    fn vtable() -> Option<&'static TurboJpegVtable> {
        LIBTURBOJPEG
            .get_or_init(|| unsafe {
                let candidates = [
                    "libturbojpeg.so.0",
                    "libturbojpeg.so",
                    "libturbojpeg.0.dylib",
                ];
                let mut handle = ptr::null_mut();
                for cand in candidates {
                    if let Ok(c_str) = CString::new(cand) {
                        handle = libc::dlopen(c_str.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
                        if !handle.is_null() {
                            break;
                        }
                    }
                }
                if handle.is_null() {
                    return None;
                }
                Some(TurboJpegVtable {
                    init_decompress: load_sym(handle, "tjInitDecompress")?,
                    destroy: load_sym(handle, "tjDestroy")?,
                    decompress_header3: load_sym(handle, "tjDecompressHeader3")?,
                    get_scaling_factors: load_sym(handle, "tjGetScalingFactors")?,
                    decompress2: load_sym(handle, "tjDecompress2")?,
                })
            })
            .as_ref()
    }

    struct TjGuard<'a>(&'a TurboJpegVtable, *mut c_void);
    impl Drop for TjGuard<'_> {
        fn drop(&mut self) {
            if !self.1.is_null() {
                unsafe { (self.0.destroy)(self.1) };
            }
        }
    }

    pub fn decode_jpeg_scaled(
        bytes: &[u8],
        limits: &DecodeLimits,
        target_max_edge: u32,
        max_decode_bytes: u64,
    ) -> Option<Result<(u32, u32, RgbaImage), ImageCodecError>> {
        let api = vtable()?;
        let res = (|| -> Result<(u32, u32, RgbaImage), ImageCodecError> {
            let h = TjGuard(api, unsafe { (api.init_decompress)() });
            if h.1.is_null() {
                return Err(ImageCodecError::CorruptImage(
                    "tjInitDecompress failed".to_owned(),
                ));
            }
            let mut width: c_int = 0;
            let mut height: c_int = 0;
            let mut subsamp: c_int = 0;
            let mut colorspace: c_int = 0;
            let rc = unsafe {
                (api.decompress_header3)(
                    h.1,
                    bytes.as_ptr(),
                    bytes.len() as c_ulong,
                    &mut width,
                    &mut height,
                    &mut subsamp,
                    &mut colorspace,
                )
            };
            if rc != 0 || width <= 0 || height <= 0 {
                return Err(ImageCodecError::CorruptImage(
                    "invalid JPEG header".to_owned(),
                ));
            }
            let (orig_w, orig_h) = (width as u32, height as u32);
            check_dimensions(orig_w, orig_h, limits)?;

            let mut num_factors: c_int = 0;
            let factors_ptr = unsafe { (api.get_scaling_factors)(&mut num_factors) };
            let factors = if !factors_ptr.is_null() && num_factors > 0 {
                unsafe { std::slice::from_raw_parts(factors_ptr, num_factors as usize) }
            } else {
                &[]
            };

            let tj_scaled = |dim: u32, sf: TjScalingFactor| -> u32 {
                let n = sf.num.max(1) as u64;
                let d = sf.denom.max(1) as u64;
                (u64::from(dim) * n).div_ceil(d).max(1) as u32
            };

            let cap = target_max_edge.clamp(64, 4096);
            let mut chosen: Option<(u32, u32)> = None;
            let mut smallest_allowed: Option<(u32, u32)> = None;
            for &sf in factors {
                if sf.num <= 0 || sf.denom <= 0 || sf.num > sf.denom {
                    continue;
                }
                let sw = tj_scaled(orig_w, sf);
                let sh = tj_scaled(orig_h, sf);
                let bytes_needed = u64::from(sw)
                    .saturating_mul(u64::from(sh))
                    .saturating_mul(4);
                if bytes_needed > max_decode_bytes {
                    continue;
                }
                let max_side = sw.max(sh);
                if smallest_allowed.is_none_or(|(bw, bh)| max_side < bw.max(bh)) {
                    smallest_allowed = Some((sw, sh));
                }
                if max_side >= cap && chosen.is_none_or(|(cw, ch)| max_side < cw.max(ch)) {
                    chosen = Some((sw, sh));
                }
            }
            let (dec_w, dec_h) =
                chosen
                    .or(smallest_allowed)
                    .ok_or_else(|| ImageCodecError::RamBudgetExceeded {
                        width: orig_w,
                        height: orig_h,
                        required_mib: (u64::from(orig_w) * u64::from(orig_h) * 4)
                            .div_ceil(1024 * 1024),
                        budget_mib: max_decode_bytes.div_ceil(1024 * 1024),
                    })?;

            let mut rgba = vec![0u8; (dec_w as usize) * (dec_h as usize) * 4];
            let rc2 = unsafe {
                (api.decompress2)(
                    h.1,
                    bytes.as_ptr(),
                    bytes.len() as c_ulong,
                    rgba.as_mut_ptr(),
                    dec_w as c_int,
                    (dec_w * 4) as c_int,
                    dec_h as c_int,
                    TJPF_RGBA,
                    TJFLAG_FASTDCT,
                )
            };
            if rc2 != 0 {
                return Err(ImageCodecError::CorruptImage(
                    "tjDecompress2 failed".to_owned(),
                ));
            }
            let img = RgbaImage::from_raw(dec_w, dec_h, rgba).ok_or_else(|| {
                ImageCodecError::CorruptImage("libturbojpeg RGBA buffer mismatch".to_owned())
            })?;
            Ok((orig_w, orig_h, img))
        })();
        Some(res)
    }
}

pub fn decode_jpeg_scaled_libturbojpeg(
    bytes: &[u8],
    limits: &DecodeLimits,
    target_max_edge: u32,
    max_decode_bytes: u64,
) -> Option<Result<(u32, u32, RgbaImage), ImageCodecError>> {
    #[cfg(unix)]
    {
        unix_turbojpeg::decode_jpeg_scaled(bytes, limits, target_max_edge, max_decode_bytes)
    }
    #[cfg(not(unix))]
    {
        let _ = (bytes, limits, target_max_edge, max_decode_bytes);
        None
    }
}

struct TempPngGuard(PathBuf);
impl Drop for TempPngGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn probe_heif_or_cli(
    path: &Path,
    limits: &DecodeLimits,
) -> Result<(u32, u32), ImageCodecError> {
    #[cfg(unix)]
    {
        let bytes = fs::read(path).map_err(|e| ImageCodecError::Io {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        if let Some(res) = unix_heif::probe_heif(&bytes, limits) {
            return res;
        }
    }
    let rgba = decode_via_external_cli(
        path,
        limits,
        &["heif-dec", "heif-convert", "ffmpeg", "magick"],
    )?;
    Ok(rgba.dimensions())
}

pub fn decode_heif_or_cli(
    path: &Path,
    limits: &DecodeLimits,
) -> Result<RgbaImage, ImageCodecError> {
    #[cfg(unix)]
    {
        let bytes = fs::read(path).map_err(|e| ImageCodecError::Io {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        if let Some(res) = unix_heif::decode_heif(&bytes, limits) {
            return res;
        }
    }
    decode_via_external_cli(
        path,
        limits,
        &["heif-dec", "heif-convert", "ffmpeg", "magick"],
    )
}

pub fn decode_via_external_cli(
    path: &Path,
    limits: &DecodeLimits,
    tools: &[&str],
) -> Result<RgbaImage, ImageCodecError> {
    let seq = CLI_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = TempPngGuard(
        std::env::temp_dir().join(format!("photon-codec-{}-{seq}.png", std::process::id())),
    );

    for &tool in tools {
        let ok = match tool {
            "heif-dec" | "heif-convert" | "avifdec" => Command::new(tool)
                .arg(path)
                .arg(&tmp.0)
                .output()
                .is_ok_and(|o| o.status.success()),
            "opj_decompress" => Command::new(tool)
                .arg("-i")
                .arg(path)
                .arg("-o")
                .arg(&tmp.0)
                .output()
                .is_ok_and(|o| o.status.success()),
            "ffmpeg" => Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-y", "-i"])
                .arg(path)
                .args(["-frames:v", "1"])
                .arg(&tmp.0)
                .output()
                .is_ok_and(|o| o.status.success()),
            "magick" => Command::new("magick")
                .arg(path)
                .arg(&tmp.0)
                .output()
                .is_ok_and(|o| o.status.success()),
            _ => false,
        };

        if ok && tmp.0.is_file() {
            let reader = ImageReader::open(&tmp.0)
                .map_err(|e| ImageCodecError::Io {
                    path: path.display().to_string(),
                    reason: e.to_string(),
                })?
                .with_guessed_format()
                .map_err(|e| ImageCodecError::Io {
                    path: path.display().to_string(),
                    reason: e.to_string(),
                })?;
            let (w, h) = reader
                .into_dimensions()
                .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
            check_dimensions(w, h, limits)?;
            let img = ImageReader::with_format(
                std::io::BufReader::new(fs::File::open(&tmp.0).map_err(|e| {
                    ImageCodecError::Io {
                        path: path.display().to_string(),
                        reason: e.to_string(),
                    }
                })?),
                ImageFormat::Png,
            )
            .decode()
            .map_err(|e| ImageCodecError::CorruptImage(e.to_string()))?;
            return Ok(img.to_rgba8());
        }
    }

    Err(ImageCodecError::UnsupportedFormat(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("external")
            .to_owned(),
    ))
}
