//! The image editor operations wp_create_image_subsizes uses: the
//! dimension arithmetic (image_resize_dimensions, wp_constrain_dimensions)
//! is exact; pixels are resampled with the `image` crate, so the bytes of
//! generated files differ from Imagick's (SPEC §2.3).
use crate::MediaError;
use crate::filename::{extension, filename_stem};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Allowed Imagick resize filters in `WP_Image_Editor_Imagick::thumbnail_image()`.
pub const ALLOWED_IMAGICK_FILTERS: &[&str] = &[
    "FILTER_POINT",
    "FILTER_BOX",
    "FILTER_TRIANGLE",
    "FILTER_HERMITE",
    "FILTER_HANNING",
    "FILTER_HAMMING",
    "FILTER_BLACKMAN",
    "FILTER_GAUSSIAN",
    "FILTER_QUADRATIC",
    "FILTER_CUBIC",
    "FILTER_CATROM",
    "FILTER_MITCHELL",
    "FILTER_LANCZOS",
    "FILTER_BESSEL",
    "FILTER_SINC",
];

/// Profiles preserved by `WP_Image_Editor_Imagick::strip_meta()`.
pub const PROTECTED_IMAGE_PROFILES: &[&str] = &["icc", "icm", "iptc", "exif", "xmp"];

/// Horizontal crop alignment in `image_resize_dimensions()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XCrop {
    Left,
    Center,
    Right,
}

impl XCrop {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }
}

/// Vertical crop alignment in `image_resize_dimensions()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YCrop {
    Top,
    Center,
    Bottom,
}

impl YCrop {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Center => "center",
            Self::Bottom => "bottom",
        }
    }
}

/// The `$crop` argument to `image_resize_dimensions()` / `add_image_size()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crop {
    None,
    Center,
    Position(XCrop, YCrop),
}

impl Crop {
    pub fn from_bool(crop: bool) -> Self {
        if crop { Self::Center } else { Self::None }
    }

    pub fn is_cropped(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// One registered intermediate size (wp_get_registered_image_subsizes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubSize {
    pub name: String,
    pub width: i64,
    pub height: i64,
    pub crop: Crop,
}

/// wp_constrain_dimensions without its filter.
pub fn constrain_dimensions(
    width: i64,
    height: i64,
    max_width: i64,
    max_height: i64,
) -> (i64, i64) {
    if max_width == 0 && max_height == 0 {
        return (width, height);
    }
    let (mut width_ratio, mut height_ratio) = (1.0_f64, 1.0_f64);
    let (mut did_width, mut did_height) = (false, false);
    if max_width > 0 && width > 0 && width > max_width {
        width_ratio = max_width as f64 / width as f64;
        did_width = true;
    }
    if max_height > 0 && height > 0 && height > max_height {
        height_ratio = max_height as f64 / height as f64;
        did_height = true;
    }
    let smaller = width_ratio.min(height_ratio);
    let larger = width_ratio.max(height_ratio);
    let ratio = if (width as f64 * larger).round() as i64 > max_width
        || (height as f64 * larger).round() as i64 > max_height
    {
        smaller
    } else {
        larger
    };
    let mut w = ((width as f64 * ratio).round() as i64).max(1);
    let mut h = ((height as f64 * ratio).round() as i64).max(1);
    if did_width && w == max_width - 1 {
        w = max_width;
    }
    if did_height && h == max_height - 1 {
        h = max_height;
    }
    (w, h)
}

/// `wp_expand_dimensions( $example_width, $example_height, $max_width, $max_height )`.
pub fn wp_expand_dimensions(
    example_width: i64,
    example_height: i64,
    max_width: i64,
    max_height: i64,
) -> (i64, i64) {
    constrain_dimensions(
        example_width.saturating_mul(1_000_000),
        example_height.saturating_mul(1_000_000),
        max_width,
        max_height,
    )
}

/// The result of image_resize_dimensions: source origin and crop size, and
/// the destination size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dimensions {
    pub src_x: i64,
    pub src_y: i64,
    pub dst_w: i64,
    pub dst_h: i64,
    pub src_w: i64,
    pub src_h: i64,
}

/// image_resize_dimensions with a boolean (centre) crop and no filters.
pub fn resize_dimensions(
    orig_w: i64,
    orig_h: i64,
    dest_w: i64,
    dest_h: i64,
    crop: bool,
) -> Option<Dimensions> {
    resize_dimensions_crop(orig_w, orig_h, dest_w, dest_h, Crop::from_bool(crop))
}

/// image_resize_dimensions with boolean or positional crop and no filters.
pub fn resize_dimensions_crop(
    orig_w: i64,
    orig_h: i64,
    dest_w: i64,
    dest_h: i64,
    crop: Crop,
) -> Option<Dimensions> {
    if orig_w <= 0 || orig_h <= 0 || (dest_w <= 0 && dest_h <= 0) {
        return None;
    }
    if dest_h == 0 {
        if orig_w < dest_w {
            return None;
        }
    } else if dest_w == 0 {
        if orig_h < dest_h {
            return None;
        }
    } else if orig_w < dest_w && orig_h < dest_h {
        return None;
    }
    let (new_w, new_h, crop_w, crop_h, s_x, s_y);
    match crop {
        Crop::None => {
            crop_w = orig_w;
            crop_h = orig_h;
            s_x = 0;
            s_y = 0;
            (new_w, new_h) = constrain_dimensions(orig_w, orig_h, dest_w, dest_h);
        }
        Crop::Center | Crop::Position(_, _) => {
            let aspect = orig_w as f64 / orig_h as f64;
            let mut w = dest_w.min(orig_w);
            let mut h = dest_h.min(orig_h);
            if w == 0 {
                w = (h as f64 * aspect).round() as i64;
            }
            if h == 0 {
                h = (w as f64 / aspect).round() as i64;
            }
            let size_ratio = (w as f64 / orig_w as f64).max(h as f64 / orig_h as f64);
            let cw = (w as f64 / size_ratio).round();
            let ch = (h as f64 / size_ratio).round();
            new_w = w;
            new_h = h;
            crop_w = cw as i64;
            crop_h = ch as i64;
            let (x_pos, y_pos) = match crop {
                Crop::Position(x, y) => (x, y),
                _ => (XCrop::Center, YCrop::Center),
            };
            s_x = match x_pos {
                XCrop::Left => 0,
                XCrop::Right => orig_w - crop_w,
                XCrop::Center => ((orig_w as f64 - cw) / 2.0).floor() as i64,
            };
            s_y = match y_pos {
                YCrop::Top => 0,
                YCrop::Bottom => orig_h - crop_h,
                YCrop::Center => ((orig_h as f64 - ch) / 2.0).floor() as i64,
            };
        }
    }
    // wp_fuzzy_number_match with a precision of 1.
    if (new_w - orig_w).abs() <= 1 && (new_h - orig_h).abs() <= 1 {
        return None;
    }
    Some(Dimensions {
        src_x: s_x,
        src_y: s_y,
        dst_w: new_w,
        dst_h: new_h,
        src_w: crop_w,
        src_h: crop_h,
    })
}

/// image_make_intermediate_size( $file, $width, $height, $crop ): resizes
/// an image file on disk and writes the generated sub-size beside it.
/// Returns `Ok(None)` when `$width` and `$height` are zero, the source file
/// cannot be loaded as a supported image, or `image_resize_dimensions`
/// refuses the target dimensions.
pub fn image_make_intermediate_size(
    file: &Path,
    width: i64,
    height: i64,
    crop: Crop,
) -> Result<Option<Saved>, MediaError> {
    if width == 0 && height == 0 {
        return Ok(None);
    }
    let Ok(data) = std::fs::read(file) else {
        return Ok(None);
    };
    let Ok(Some(size)) = crate::image::getimagesize(&data) else {
        return Ok(None);
    };
    let Ok(editor) = Editor::load(file, &data, size.mime) else {
        return Ok(None);
    };
    let Some(dims) = resize_dimensions_crop(editor.width(), editor.height(), width, height, crop)
    else {
        return Ok(None);
    };
    let image = editor.resized(dims);
    let path = editor.generate_filename(&format!("{}x{}", dims.dst_w, dims.dst_h));
    editor.save(&image, &path).map(Some)
}

/// Default `wp_get_image_editor_output_format()` mappings (WP 6.7+).
pub const DEFAULT_OUTPUT_FORMAT: &[(&str, &str)] = &[
    ("image/heic", "image/jpeg"),
    ("image/heif", "image/jpeg"),
    ("image/heic-sequence", "image/jpeg"),
    ("image/heif-sequence", "image/jpeg"),
];

/// `wp_get_image_editor_output_format( $filename, $mime_type )` without the
/// `image_editor_output_format` filter.
pub fn wp_get_image_editor_output_format(
    _filename: Option<&str>,
    _mime_type: Option<&str>,
) -> &'static [(&'static str, &'static str)] {
    DEFAULT_OUTPUT_FORMAT
}

/// `wp_get_image_encode_quality( $mime_type, $size, $default_quality )`
/// without the `wp_editor_set_quality` / `jpeg_quality` filters.
pub fn wp_get_image_encode_quality(mime_type: &str, default_quality: Option<i64>) -> i64 {
    let default_quality = default_quality.unwrap_or(match mime_type {
        "image/webp" => 86,
        _ => 82,
    });
    let mut quality = default_quality;
    if !(0..=100).contains(&quality) {
        quality = default_quality;
    }
    if quality == 0 {
        quality = 1;
    }
    quality
}

/// A loaded image (WP_Image_Editor for one attached file).
pub struct Editor {
    file: PathBuf,
    size: Option<(i64, i64)>,
    mime: &'static str,
    output_mime_type: Option<&'static str>,
    default_mime_type: &'static str,
    quality: Option<i64>,
    default_quality: i64,
    image: ::image::DynamicImage,
    profiles: BTreeMap<String, Vec<u8>>,
    resolution: Option<(u32, u32)>,
    bit_depth: u32,
    progressive: bool,
    pdf_alpha_removed: bool,
    imagick_options: BTreeMap<String, String>,
}

/// The metadata make_subsize returns ( file, width, height, mime-type,
/// filesize ).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub path: PathBuf,
    pub file: Vec<u8>,
    pub width: i64,
    pub height: i64,
    pub mime: &'static str,
    pub filesize: i64,
}

/// `wp_image_editor_supports( array( 'mime_type' => $mime ) )` /
/// `_wp_image_editor_choose()` / `WP_Image_Editor::supports_mime_type()`.
pub fn supports_mime_type(mime: &str) -> bool {
    matches!(
        mime,
        "image/jpeg" | "image/png" | "image/gif" | "image/webp"
    )
}

/// `wp_show_heic_upload_error( $plupload_settings )` (`wp-includes/media.php`).
///
/// In WordPress 7.2 this checks `wp_image_editor_supports( array( 'mime_type' => 'image/heic' ) )`
/// and assigns to an unused local `$plupload_init['heic_upload_error'] = true`,
/// returning `$plupload_settings` unchanged.
pub fn wp_show_heic_upload_error<T>(plupload_settings: T) -> T {
    let _ = supports_mime_type("image/heic");
    plupload_settings
}

/// `wp_get_image_editor( $path )`: reads the file, detects its MIME type,
/// and loads an `Editor`.
pub fn open(path: &Path) -> Result<Editor, MediaError> {
    let data = std::fs::read(path).map_err(|e| MediaError::Io(e.to_string()))?;
    let Some(size) = crate::image::getimagesize(&data)? else {
        return Err(MediaError::Io("image_no_editor".into()));
    };
    if !supports_mime_type(size.mime) {
        return Err(MediaError::Io("image_no_editor".into()));
    }
    Editor::load(path, &data, size.mime)
}

/// PHP `pathinfo( $path, PATHINFO_DIRNAME )` + `PATHINFO_EXTENSION` +
/// `wp_basename( $path, ".$ext" )` for `WP_Image_Editor::get_output_format()`.
fn split_path_dir_stem_ext(filename: &str) -> (String, String, String) {
    let trimmed = filename.trim_end_matches('/');
    let (dir, base) = match trimmed.rfind('/') {
        Some(0) => ("/".to_string(), &trimmed[1..]),
        Some(pos) => (trimmed[..pos].to_string(), &trimmed[pos + 1..]),
        None => (".".to_string(), trimmed),
    };
    let (stem, ext) = match base.rfind('.') {
        Some(dot) => (&base[..dot], &base[dot + 1..]),
        None => (base, ""),
    };
    (dir, stem.to_string(), ext.to_string())
}

const MAX_DECODE_DIMENSION: u32 = 16_384;
const MAX_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
const MAX_RESIZE_DIMENSION: i64 = 16_384;
const MAX_RESIZE_PIXELS: i64 = 64_000_000;

fn load_image_bounded(data: &[u8]) -> Result<::image::DynamicImage, MediaError> {
    let mut reader = ::image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| MediaError::Io(e.to_string()))?;
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);
    reader.decode().map_err(|e| MediaError::Io(e.to_string()))
}

fn validate_resize_target(w: i64, h: i64) -> Result<(u32, u32), MediaError> {
    if w <= 0
        || h <= 0
        || w > MAX_RESIZE_DIMENSION
        || h > MAX_RESIZE_DIMENSION
        || w.saturating_mul(h) > MAX_RESIZE_PIXELS
    {
        return Err(MediaError::Io("image_resize_dimensions_exceeded".into()));
    }
    Ok((w as u32, h as u32))
}

impl Editor {
    /// `WP_Image_Editor::test()` for the built-in Rust image editor.
    pub fn test() -> bool {
        true
    }

    pub fn load(file: &Path, data: &[u8], mime: &'static str) -> Result<Self, MediaError> {
        let image = load_image_bounded(data)?;
        let size = Some((i64::from(image.width()), i64::from(image.height())));
        Ok(Self {
            file: file.to_path_buf(),
            size,
            mime,
            output_mime_type: None,
            default_mime_type: "image/jpeg",
            quality: None,
            default_quality: 82,
            image,
            profiles: BTreeMap::new(),
            resolution: None,
            bit_depth: 8,
            progressive: false,
            pdf_alpha_removed: false,
            imagick_options: BTreeMap::new(),
        })
    }

    /// Create a blank PNG image buffer (helper for tests and fixtures).
    pub fn create_blank_png(width: u32, height: u32, rgba: bool) -> Result<Vec<u8>, MediaError> {
        let img = if rgba {
            ::image::DynamicImage::new_rgba8(width, height)
        } else {
            ::image::DynamicImage::new_rgb8(width, height)
        };
        Self::encode_image(&img, "image/png", 82)
    }

    /// Create an editor handle for a file without decoding pixels (used for PDF
    /// setup / load source tests matching `WP_Image_Editor_Imagick::__construct`).
    pub fn for_path(file: &Path, mime: &'static str) -> Self {
        Self {
            file: file.to_path_buf(),
            size: None,
            mime,
            output_mime_type: None,
            default_mime_type: "image/jpeg",
            quality: None,
            default_quality: 82,
            image: ::image::DynamicImage::new_rgb8(1, 1),
            profiles: BTreeMap::new(),
            resolution: None,
            bit_depth: 8,
            progressive: false,
            pdf_alpha_removed: false,
            imagick_options: BTreeMap::new(),
        }
    }

    /// `WP_Image_Editor_Imagick::set_imagick_time_limit()` (deprecated 6.3.0).
    ///
    /// Returns `Some(0.8 * php_timeout)` when `php_timeout > 1 && php_timeout < imagick_timeout`,
    /// otherwise `None`.
    pub fn set_imagick_time_limit(php_timeout: i64, imagick_timeout: i64) -> Option<f64> {
        if php_timeout > 1 && php_timeout < imagick_timeout {
            Some(0.8_f64 * php_timeout as f64)
        } else {
            None
        }
    }

    /// Resolve a filter name against `ALLOWED_IMAGICK_FILTERS`, falling back to
    /// `"FILTER_TRIANGLE"`.
    pub fn resolve_imagick_filter(filter_name: &str) -> &'static str {
        ALLOWED_IMAGICK_FILTERS
            .iter()
            .copied()
            .find(|&f| f == filter_name)
            .unwrap_or("FILTER_TRIANGLE")
    }

    /// Attach a metadata profile (e.g. `icc`, `exif`, `comment`) to this editor.
    pub fn set_profile(&mut self, name: impl Into<String>, data: Vec<u8>) {
        self.profiles.insert(name.into(), data);
    }

    /// Current metadata profiles attached to this editor.
    pub fn profiles(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.profiles
    }

    /// Current rendering resolution `(x_dpi, y_dpi)` set by `pdf_setup()`.
    pub fn resolution(&self) -> Option<(u32, u32)> {
        self.resolution
    }

    /// Current bit depth (default 8, updated by `thumbnail_image()`).
    pub fn bit_depth(&self) -> u32 {
        self.bit_depth
    }

    /// Whether progressive interlacing is currently enabled.
    pub fn progressive(&self) -> bool {
        self.progressive
    }

    /// Whether `remove_pdf_alpha_channel()` has been applied.
    pub fn pdf_alpha_removed(&self) -> bool {
        self.pdf_alpha_removed
    }

    /// Current Imagick options set during `thumbnail_image()` / `pdf_load_source()`.
    pub fn imagick_options(&self) -> &BTreeMap<String, String> {
        &self.imagick_options
    }

    /// `WP_Image_Editor_Imagick::strip_meta()`: removes all image profiles
    /// except the protected profiles (`icc`, `icm`, `iptc`, `exif`, `xmp`).
    pub fn strip_meta(&mut self) -> Result<bool, MediaError> {
        self.profiles
            .retain(|k, _| PROTECTED_IMAGE_PROFILES.contains(&k.as_str()));
        Ok(true)
    }

    /// `WP_Image_Editor_Imagick::thumbnail_image( $dst_w, $dst_h, $filter_name, $strip_meta )`
    /// with callbacks for the `image_strip_meta` and `image_max_bit_depth` filters.
    #[allow(clippy::too_many_arguments)]
    pub fn thumbnail_image_with_hooks<C, FStrip, FDepth>(
        &mut self,
        ctx: &mut C,
        dst_w: i64,
        dst_h: i64,
        filter_name: Option<&str>,
        strip_meta: bool,
        mut filter_strip_meta: FStrip,
        mut filter_max_bit_depth: FDepth,
    ) -> Result<(), MediaError>
    where
        FStrip: FnMut(&mut C, bool) -> bool,
        FDepth: FnMut(&mut C, u32, u32) -> u32,
    {
        if dst_w <= 0 || dst_h <= 0 {
            return Err(MediaError::Io("image_resize_error".into()));
        }
        let resolved_filter =
            Self::resolve_imagick_filter(filter_name.unwrap_or("FILTER_TRIANGLE"));
        if filter_strip_meta(ctx, strip_meta) {
            let _ = self.strip_meta();
        }
        let filter_type = match resolved_filter {
            "FILTER_POINT" => ::image::imageops::FilterType::Nearest,
            "FILTER_GAUSSIAN" => ::image::imageops::FilterType::Gaussian,
            "FILTER_CATROM" | "FILTER_CUBIC" | "FILTER_MITCHELL" => {
                ::image::imageops::FilterType::CatmullRom
            }
            "FILTER_LANCZOS" | "FILTER_SINC" => ::image::imageops::FilterType::Lanczos3,
            _ => ::image::imageops::FilterType::Triangle,
        };
        let (tw, th) = validate_resize_target(dst_w, dst_h)?;
        self.image = self.image.resize_exact(tw, th, filter_type);
        if self.mime == "image/jpeg" {
            self.imagick_options
                .insert("jpeg:fancy-upsampling".into(), "off".into());
        } else if self.mime == "image/png" {
            self.imagick_options
                .insert("png:compression-filter".into(), "5".into());
            self.imagick_options
                .insert("png:compression-level".into(), "9".into());
            self.imagick_options
                .insert("png:compression-strategy".into(), "1".into());
            self.imagick_options
                .insert("png:exclude-chunk".into(), "all".into());
        }
        let orig_depth = self.bit_depth;
        let max_depth = filter_max_bit_depth(ctx, orig_depth, orig_depth);
        if max_depth > 0 {
            self.bit_depth = max_depth;
        }
        Ok(())
    }

    /// `WP_Image_Editor_Imagick::thumbnail_image( $dst_w, $dst_h, $filter_name, $strip_meta )`
    /// without external hook callbacks.
    pub fn thumbnail_image(
        &mut self,
        dst_w: i64,
        dst_h: i64,
        filter_name: Option<&str>,
        strip_meta: bool,
    ) -> Result<(), MediaError> {
        self.thumbnail_image_with_hooks(
            &mut (),
            dst_w,
            dst_h,
            filter_name,
            strip_meta,
            |_, s| s,
            |_, d, _| d,
        )
    }

    /// `WP_Image_Editor_Imagick::pdf_setup()`: sets rendering DPI to 128x128
    /// and returns `"{file}[0]"` to load only the first page.
    pub fn pdf_setup(&mut self) -> Result<String, MediaError> {
        self.resolution = Some((128, 128));
        Ok(format!("{}[0]", self.file.display()))
    }

    /// `WP_Image_Editor_Imagick::pdf_load_source()`: calls `pdf_setup()`,
    /// tries `pdf:use-cropbox` `"true"` then `"false"`, and decodes the source
    /// or returns `invalid_image`.
    pub fn pdf_load_source(&mut self) -> Result<bool, MediaError> {
        let _filename = self.pdf_setup()?;
        for use_cropbox in ["true", "false"] {
            self.imagick_options
                .insert("pdf:use-cropbox".into(), use_cropbox.to_string());
            if let Ok(bytes) = std::fs::read(&self.file)
                && let Ok(img) = load_image_bounded(&bytes)
            {
                let size = Some((i64::from(img.width()), i64::from(img.height())));
                self.image = img;
                self.size = size;
                return Ok(true);
            }
        }
        Err(MediaError::Io("invalid_image".into()))
    }

    /// `WP_Image_Editor_Imagick::remove_pdf_alpha_channel()`: removes the alpha
    /// channel from the loaded image to avoid black backgrounds.
    pub fn remove_pdf_alpha_channel(&mut self) -> Result<(), MediaError> {
        self.image = ::image::DynamicImage::ImageRgb8(self.image.to_rgb8());
        self.pdf_alpha_removed = true;
        Ok(())
    }

    pub fn width(&self) -> i64 {
        self.size
            .map(|(w, _)| w)
            .unwrap_or_else(|| i64::from(self.image.width()))
    }

    pub fn height(&self) -> i64 {
        self.size
            .map(|(_, h)| h)
            .unwrap_or_else(|| i64::from(self.image.height()))
    }

    pub fn mime(&self) -> &'static str {
        self.mime
    }

    pub fn output_mime_type(&self) -> Option<&'static str> {
        self.output_mime_type
    }

    /// `WP_Image_Editor::update_size( $width = null, $height = null )`.
    pub fn update_size(&mut self, width: Option<i64>, height: Option<i64>) -> bool {
        let w = width
            .filter(|&v| v != 0)
            .unwrap_or_else(|| i64::from(self.image.width()));
        let h = height
            .filter(|&v| v != 0)
            .unwrap_or_else(|| i64::from(self.image.height()));
        self.size = Some((w, h));
        true
    }

    /// `WP_Image_Editor::get_default_quality( $mime_type )`.
    pub fn get_default_quality(&self, mime_type: &str) -> i64 {
        match mime_type {
            "image/webp" => 86,
            _ => self.default_quality,
        }
    }

    /// `WP_Image_Editor::get_quality()`.
    pub fn get_quality(&mut self) -> i64 {
        if self.quality.is_none() {
            let _ = self.set_quality(None);
        }
        self.quality.unwrap_or(self.default_quality)
    }

    /// `WP_Image_Editor::set_quality( $quality = null, $dims = array() )`.
    pub fn set_quality(&mut self, quality: Option<i64>) -> Result<(), MediaError> {
        let mime_type = self.output_mime_type.unwrap_or(self.mime);
        let default_quality = self.get_default_quality(mime_type);
        let mut q = match quality {
            None => {
                let q = default_quality;
                if !(0..=100).contains(&q) {
                    default_quality
                } else {
                    q
                }
            }
            Some(q) => q,
        };
        if q == 0 {
            q = 1;
        }
        if (1..=100).contains(&q) {
            self.quality = Some(q);
            Ok(())
        } else {
            Err(MediaError::Io("invalid_image_quality".into()))
        }
    }

    /// `WP_Image_Editor::get_extension( $mime_type = null )`.
    pub fn get_extension(mime_type: Option<&str>) -> Option<&'static str> {
        let mime = mime_type.filter(|m| !m.is_empty())?;
        crate::mime::default_extension_for_mime_type(mime.as_bytes())
    }

    /// `WP_Image_Editor::get_mime_type( $extension = null )`.
    pub fn get_mime_type(extension: Option<&str>) -> Option<&'static str> {
        let ext = extension.filter(|e| !e.is_empty() && *e != "0")?;
        crate::mime::MIME_TYPES
            .iter()
            .find(|(key, _)| key.split('|').any(|alt| alt.eq_ignore_ascii_case(ext)))
            .map(|(_, mime)| *mime)
    }

    /// `WP_Image_Editor::get_suffix()`.
    pub fn get_suffix(&self) -> Option<String> {
        let (w, h) = self.size?;
        Some(format!("{w}x{h}"))
    }

    /// `WP_Image_Editor::get_output_format( $filename = null, $mime_type = null )`.
    /// Returns `(filename, extension, mime_type)` and updates `output_mime_type`
    /// and `quality` on conversion, matching WordPress core.
    pub fn get_output_format(
        &mut self,
        filename: Option<&str>,
        mime_type: Option<&str>,
    ) -> (Option<String>, String, &'static str) {
        let filename = filename.filter(|f| !f.is_empty());
        let requested_mime = mime_type.filter(|m| !m.is_empty());
        let mut new_ext: Option<String> = requested_mime
            .and_then(|m| Self::get_extension(Some(m)))
            .map(str::to_string);

        let (file_ext, file_mime): (String, Option<&'static str>) = if let Some(fname) = filename {
            let (_, _, ext) = split_path_dir_stem_ext(fname);
            let ext_lower = ext.to_ascii_lowercase();
            let mime = Self::get_mime_type(Some(&ext_lower));
            (ext_lower, mime)
        } else {
            let raw = self.file.to_string_lossy();
            let (_, _, ext) = split_path_dir_stem_ext(&raw);
            (ext.to_ascii_lowercase(), Some(self.mime))
        };

        let mut resolved_mime: Option<&str> = requested_mime;
        if resolved_mime.is_none() || file_mime == resolved_mime {
            resolved_mime = file_mime;
            new_ext = Some(file_ext);
        }

        let output_format = wp_get_image_editor_output_format(filename, resolved_mime);
        if let Some(m) = resolved_mime
            && let Some((_, mapped)) = output_format.iter().find(|(src, _)| *src == m)
            && supports_mime_type(mapped)
        {
            resolved_mime = Some(*mapped);
            new_ext = Self::get_extension(Some(*mapped)).map(str::to_string);
        }

        let final_mime: &'static str = match resolved_mime {
            Some("image/jpeg") => "image/jpeg",
            Some("image/png") => "image/png",
            Some("image/gif") => "image/gif",
            Some("image/webp") => "image/webp",
            _ => {
                let fallback = self.default_mime_type;
                new_ext = Self::get_extension(Some(fallback)).map(str::to_string);
                fallback
            }
        };

        let final_ext = new_ext.unwrap_or_default();
        let out_filename = match (filename, final_ext.is_empty()) {
            (Some(fname), false) => {
                let (dir, stem, _ext) = split_path_dir_stem_ext(fname);
                let dir_slash = if dir.ends_with('/') {
                    dir
                } else {
                    format!("{dir}/")
                };
                Some(format!("{dir_slash}{stem}.{final_ext}"))
            }
            (Some(fname), true) => Some(fname.to_string()),
            (None, _) => None,
        };

        if final_mime != self.mime {
            if self.output_mime_type != Some(final_mime) {
                self.output_mime_type = Some(final_mime);
            }
            let _ = self.set_quality(None);
        } else if self.output_mime_type.is_some() {
            self.output_mime_type = None;
            let _ = self.set_quality(None);
        }

        (out_filename, final_ext, final_mime)
    }

    /// WP_Image_Editor::generate_filename( $suffix ) in the file's directory.
    pub fn generate_filename(&self, suffix: &str) -> PathBuf {
        self.generate_filename_with_options(Some(suffix), None, None)
    }

    /// `WP_Image_Editor::generate_filename( $suffix = null, $dest_path = null, $extension = null )`.
    pub fn generate_filename_with_options(
        &self,
        suffix: Option<&str>,
        dest_path: Option<&Path>,
        extension_override: Option<&str>,
    ) -> PathBuf {
        let suffix_part = match suffix {
            Some("") => String::new(),
            Some(s) if s != "0" => format!("-{s}"),
            _ => format!("-{}", self.get_suffix().unwrap_or_default()),
        };
        let raw = self.file.to_string_lossy().into_owned().into_bytes();
        let ext = extension(&raw).to_ascii_lowercase();
        let name = filename_stem(&raw);
        let new_ext = match extension_override.filter(|e| !e.is_empty() && *e != "0") {
            Some(e) => e.to_ascii_lowercase().into_bytes(),
            None => ext,
        };
        let mut dir = self.file.parent().unwrap_or(Path::new(".")).to_path_buf();
        if let Some(dp) = dest_path
            && let Ok(real) = std::fs::canonicalize(dp)
        {
            dir = real;
        }
        let mut out = name.to_vec();
        out.extend_from_slice(suffix_part.as_bytes());
        out.push(b'.');
        out.extend_from_slice(&new_ext);
        dir.join(String::from_utf8_lossy(&out).into_owned())
    }

    fn resized(&self, dims: Dimensions) -> ::image::DynamicImage {
        let cropped = self.image.crop_imm(
            dims.src_x as u32,
            dims.src_y as u32,
            dims.src_w as u32,
            dims.src_h as u32,
        );
        cropped.resize_exact(
            dims.dst_w as u32,
            dims.dst_h as u32,
            ::image::imageops::FilterType::Triangle,
        )
    }

    /// Encode the given image into bytes for the target MIME type.
    fn encode_image(
        image: &::image::DynamicImage,
        mime: &'static str,
        quality: u8,
    ) -> Result<Vec<u8>, MediaError> {
        let io = |e: &dyn std::fmt::Display| MediaError::Io(e.to_string());
        let mut bytes = Vec::new();
        let cursor = &mut std::io::Cursor::new(&mut bytes);
        match mime {
            "image/jpeg" => {
                let encoder = ::image::codecs::jpeg::JpegEncoder::new_with_quality(cursor, quality);
                image
                    .to_rgb8()
                    .write_with_encoder(encoder)
                    .map_err(|e| io(&e))?;
            }
            "image/png" => image
                .write_to(cursor, ::image::ImageFormat::Png)
                .map_err(|e| io(&e))?,
            "image/gif" => image
                .write_to(cursor, ::image::ImageFormat::Gif)
                .map_err(|e| io(&e))?,
            "image/webp" => image
                .to_rgba8()
                .write_to(cursor, ::image::ImageFormat::WebP)
                .map_err(|e| io(&e))?,
            other => return Err(MediaError::Unsupported(format!("saving {other} images"))),
        }
        Ok(bytes)
    }

    /// Encode the current image to bytes in its mime format (WP_Image_Editor::stream).
    pub fn encode(&self) -> Result<Vec<u8>, MediaError> {
        Self::encode_image(&self.image, self.mime, self.effective_quality(self.mime))
    }

    /// WP_Image_Editor::resize( $max_w, $max_h, false ).
    pub fn resized_to(self, max_w: i64, max_h: i64) -> Editor {
        match resize_dimensions(self.width(), self.height(), max_w, max_h, false) {
            Some(dims) => Editor {
                image: self.resized(dims),
                ..self
            },
            None => self,
        }
    }

    fn effective_quality(&self, mime: &str) -> u8 {
        self.quality
            .unwrap_or_else(|| self.get_default_quality(mime))
            .clamp(1, 100) as u8
    }

    /// `WP_Image_Editor::make_image( $filename, $callback, $arguments )` /
    /// `WP_Image_Editor_GD::make_image()` / `WP_Image_Editor_Imagick::write_image()`:
    /// ensures the target parent directory exists (`wp_mkdir_p`), encodes the
    /// image for `mime`, and writes it to `path`.
    pub fn make_image(
        &self,
        path: &Path,
        image: &::image::DynamicImage,
        mime: &'static str,
    ) -> Result<Vec<u8>, MediaError> {
        let io = |e: &dyn std::fmt::Display| MediaError::Io(e.to_string());
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| io(&e))?;
        }
        let bytes = Self::encode_image(image, mime, self.effective_quality(mime))?;
        std::fs::write(path, &bytes).map_err(|e| io(&e))?;
        Ok(bytes)
    }

    /// `WP_Image_Editor::make_image()` stream path (`@since 7.2.0`):
    /// encodes the image and writes all bytes to `writer`, flushing the stream.
    /// Returns `Err(MediaError::Io(_))` if the image cannot be fully written or flushed.
    pub fn make_image_to_writer<W: std::io::Write>(
        &self,
        writer: &mut W,
        image: &::image::DynamicImage,
        mime: &'static str,
    ) -> Result<Vec<u8>, MediaError> {
        let io = |e: &dyn std::fmt::Display| MediaError::Io(e.to_string());
        let bytes = Self::encode_image(image, mime, self.effective_quality(mime))?;
        writer.write_all(&bytes).map_err(|e| io(&e))?;
        writer.flush().map_err(|e| io(&e))?;
        Ok(bytes)
    }

    fn save(&self, image: &::image::DynamicImage, path: &Path) -> Result<Saved, MediaError> {
        let bytes = self.make_image(path, image, self.mime)?;
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned().into_bytes())
            .unwrap_or_default();
        Ok(Saved {
            path: path.to_path_buf(),
            file,
            width: i64::from(image.width()),
            height: i64::from(image.height()),
            mime: self.mime,
            filesize: bytes.len() as i64,
        })
    }

    /// `WP_Image_Editor::save( $destfilename = null, $mime_type = null )` /
    /// `WP_Image_Editor_GD::_save()` / `WP_Image_Editor_Imagick::_save()`:
    /// resolves the output format and filename, creates parent directories via
    /// `make_image`, writes the file, and updates `self.file` and `self.mime`.
    pub fn save_with_format(
        &mut self,
        destfilename: Option<&Path>,
        mime_type: Option<&str>,
    ) -> Result<Saved, MediaError> {
        self.save_with_format_and_hooks(
            &mut (),
            destfilename,
            mime_type,
            |_, _, _| false,
            |_, p| p.to_string(),
        )
    }

    /// `WP_Image_Editor_Imagick::_save()` with callbacks for the
    /// `image_save_progressive` and `image_make_intermediate_size` filters.
    pub fn save_with_format_and_hooks<C, FProg, FInterm>(
        &mut self,
        ctx: &mut C,
        destfilename: Option<&Path>,
        mime_type: Option<&str>,
        mut filter_progressive: FProg,
        mut filter_intermediate: FInterm,
    ) -> Result<Saved, MediaError>
    where
        FProg: FnMut(&mut C, bool, &'static str) -> bool,
        FInterm: FnMut(&mut C, &str) -> String,
    {
        let (out_filename, ext, out_mime) =
            self.get_output_format(destfilename.and_then(|p| p.to_str()), mime_type);
        let path = match out_filename {
            Some(f) => PathBuf::from(f),
            None => self.generate_filename_with_options(None, None, Some(&ext)),
        };
        let orig_progressive = self.progressive;
        self.progressive = filter_progressive(ctx, false, out_mime);
        let bytes = self.make_image(&path, &self.image, out_mime)?;
        self.progressive = orig_progressive;
        let path_str = path.to_string_lossy().into_owned();
        let filtered_path = filter_intermediate(ctx, &path_str);
        let file = Path::new(&filtered_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned().into_bytes())
            .unwrap_or_default();
        self.file = path.clone();
        self.mime = out_mime;
        Ok(Saved {
            path,
            file,
            width: self.width(),
            height: self.height(),
            mime: out_mime,
            filesize: bytes.len() as i64,
        })
    }

    /// WP_Image_Editor::stream( $mime_type ): returns `(mime_type, bytes)`.
    pub fn stream(&self, mime_type: Option<&str>) -> Result<(&'static str, Vec<u8>), MediaError> {
        let mime = match mime_type.filter(|m| !m.is_empty()) {
            Some("image/jpeg") => "image/jpeg",
            Some("image/png") => "image/png",
            Some("image/gif") => "image/gif",
            Some("image/webp") => "image/webp",
            Some(_) => self.default_mime_type,
            None => self.mime,
        };
        let bytes = Self::encode_image(&self.image, mime, self.effective_quality(mime))?;
        Ok((mime, bytes))
    }

    /// WP_Image_Editor::resize( $max_w, $max_h, $crop ).
    pub fn resize(&mut self, max_w: i64, max_h: i64, crop: Crop) -> Result<(), MediaError> {
        if self.width() == max_w && self.height() == max_h {
            return Ok(());
        }
        let Some(dims) = resize_dimensions_crop(self.width(), self.height(), max_w, max_h, crop)
        else {
            return Err(MediaError::Io(
                "Could not calculate resized image dimensions".into(),
            ));
        };
        self.image = self.resized(dims);
        self.update_size(None, None);
        Ok(())
    }

    /// WP_Image_Editor::rotate( $angle ): counter-clockwise by `$angle` degrees.
    pub fn rotate(&mut self, angle: i64) -> Result<(), MediaError> {
        let cw = (-angle).rem_euclid(360);
        self.image = match cw {
            0 => return Ok(()),
            90 => self.image.rotate90(),
            180 => self.image.rotate180(),
            270 => self.image.rotate270(),
            _ => {
                return Err(MediaError::Unsupported(
                    "rotations by angles other than multiples of 90".into(),
                ));
            }
        };
        self.update_size(None, None);
        Ok(())
    }

    /// WP_Image_Editor::flip( $horz, $vert ): flip along horizontal axis
    /// (vertical mirror) for `horz`, along vertical axis (horizontal mirror)
    /// for `vert`.
    ///
    /// Matches WordPress 7.2 (`WP_Image_Editor_GD::flip`, Trac #66113): resets
    /// resolution to 96x96 DPI and disables interlacing even when neither axis
    /// is flipped, so a flip gives the same result as `rotate()`, `crop()`, and
    /// `resize()`.
    pub fn flip(&mut self, horz: bool, vert: bool) {
        self.resolution = Some((96, 96));
        self.progressive = false;
        if horz {
            self.image = self.image.flipv();
        }
        if vert {
            self.image = self.image.fliph();
        }
    }

    /// WP_Image_Editor::crop( $src_x, $src_y, $src_w, $src_h, $dst_w, $dst_h, $src_abs ).
    #[allow(clippy::too_many_arguments)]
    pub fn crop(
        &mut self,
        src_x: i64,
        src_y: i64,
        mut src_w: i64,
        mut src_h: i64,
        dst_w: Option<i64>,
        dst_h: Option<i64>,
        src_abs: bool,
    ) -> Result<(), MediaError> {
        if src_abs {
            src_w = src_w
                .checked_sub(src_x)
                .ok_or_else(|| MediaError::Io("image_crop_error".into()))?;
            src_h = src_h
                .checked_sub(src_y)
                .ok_or_else(|| MediaError::Io("image_crop_error".into()))?;
        }
        let end_x = src_x.checked_add(src_w);
        let end_y = src_y.checked_add(src_h);
        if src_x < 0
            || src_y < 0
            || src_w <= 0
            || src_h <= 0
            || end_x.is_none_or(|x| x > self.width())
            || end_y.is_none_or(|y| y > self.height())
        {
            return Err(MediaError::Io("image_crop_error".into()));
        }
        let mut image = self
            .image
            .crop_imm(src_x as u32, src_y as u32, src_w as u32, src_h as u32);
        if dst_w.is_some_and(|w| w > 0) || dst_h.is_some_and(|h| h > 0) {
            let dw = dst_w.filter(|&w| w > 0).unwrap_or(src_w);
            let dh = dst_h.filter(|&h| h > 0).unwrap_or(src_h);
            let (tw, th) = validate_resize_target(dw, dh)?;
            image = image.resize_exact(tw, th, ::image::imageops::FilterType::Triangle);
        }
        self.image = image;
        self.update_size(None, None);
        Ok(())
    }

    /// WP_Image_Editor::save( $destfilename ): writes the file and updates
    /// `self.file` so subsequent `multi_resize` derives filenames from it.
    pub fn save_in_place(&mut self, path: &Path) -> Result<Saved, MediaError> {
        let saved = self.save(&self.image, path)?;
        self.file = saved.path.clone();
        Ok(saved)
    }

    /// WP_Image_Editor::multi_resize( $sizes ): generates each sub-size from
    /// the current image without mutating it.
    pub fn multi_resize(&self, sizes: &[SubSize]) -> Result<Vec<(String, Saved)>, MediaError> {
        let mut out = Vec::new();
        for size in sizes {
            if let Some(saved) = self.make_subsize(size)? {
                out.push((size.name.clone(), saved));
            }
        }
        Ok(out)
    }

    /// WP_Image_Editor_Imagick::make_subsize: None is the WP_Error of a size
    /// that needs no resizing.
    pub fn make_subsize(&self, size: &SubSize) -> Result<Option<Saved>, MediaError> {
        if self.width() == size.width && self.height() == size.height {
            return Ok(None);
        }
        let Some(dims) = resize_dimensions_crop(
            self.width(),
            self.height(),
            size.width,
            size.height,
            size.crop,
        ) else {
            return Ok(None);
        };
        let image = self.resized(dims);
        let path = self.generate_filename(&format!("{}x{}", dims.dst_w, dims.dst_h));
        self.save(&image, &path).map(Some)
    }

    /// WP_Image_Editor::maybe_exif_rotate() with WP_Image_Editor_Imagick's
    /// flip( $horz, $vert ) (flipImage, then flopImage) and rotate( $angle )
    /// (counter-clockwise): the editor for the re-oriented image, or None
    /// for no orientation, orientation 1 or a non-JPEG (exif_read_data()
    /// reads JPEG files only).
    pub fn exif_rotated(&self, orientation: i64) -> Option<Editor> {
        if self.mime != "image/jpeg" {
            return None;
        }
        // rotate( 90 ): 90 degrees counter-clockwise.
        let ccw90 = |i: &::image::DynamicImage| i.rotate270();
        let image = match orientation {
            2 => self.image.fliph(),
            3 => self.image.flipv().fliph(),
            4 => self.image.flipv(),
            5 => ccw90(&self.image).flipv(),
            6 => self.image.rotate90(),
            7 => ccw90(&self.image).fliph(),
            8 => ccw90(&self.image),
            _ => return None,
        };
        let size = Some((i64::from(image.width()), i64::from(image.height())));
        Some(Editor {
            file: self.file.clone(),
            size,
            mime: self.mime,
            output_mime_type: self.output_mime_type,
            default_mime_type: self.default_mime_type,
            quality: self.quality,
            default_quality: self.default_quality,
            image,
            profiles: self.profiles.clone(),
            resolution: self.resolution,
            bit_depth: self.bit_depth,
            progressive: self.progressive,
            pdf_alpha_removed: self.pdf_alpha_removed,
            imagick_options: self.imagick_options.clone(),
        })
    }

    /// WP_Image_Editor_Imagick::flip( $horz, $vert ): flipImage() (top to
    /// bottom) for `horz`, then flopImage() (left to right) for `vert`.
    pub fn flipped(self, horz: bool, vert: bool) -> Editor {
        let mut image = self.image;
        if horz {
            image = image.flipv();
        }
        if vert {
            image = image.fliph();
        }
        Editor { image, ..self }
    }

    /// WP_Image_Editor_Imagick::rotate( -$degrees ): rotateImage( 360 +
    /// $degrees ), clockwise, for multiples of 90 (others refuse: Imagick
    /// grows the canvas with a transparent background).
    pub fn rotated_clockwise(self, degrees: i64) -> Result<Editor, MediaError> {
        let image = match degrees.rem_euclid(360) {
            0 => self.image,
            90 => self.image.rotate90(),
            180 => self.image.rotate180(),
            270 => self.image.rotate270(),
            _ => {
                return Err(MediaError::Unsupported(
                    "rotations by angles other than multiples of 90".into(),
                ));
            }
        };
        let size = Some((i64::from(image.width()), i64::from(image.height())));
        Ok(Editor {
            image,
            size,
            ..self
        })
    }

    /// WP_Image_Editor_Imagick::crop( $x, $y, $w, $h ) without a
    /// destination size, inside the image.
    pub fn cropped(self, x: i64, y: i64, w: i64, h: i64) -> Result<Editor, MediaError> {
        if x < 0
            || y < 0
            || w <= 0
            || h <= 0
            || x.checked_add(w).is_none_or(|ex| ex > self.width())
            || y.checked_add(h).is_none_or(|ey| ey > self.height())
        {
            return Err(MediaError::Unsupported("crops outside the image".into()));
        }
        let image = self.image.crop_imm(x as u32, y as u32, w as u32, h as u32);
        let size = Some((i64::from(image.width()), i64::from(image.height())));
        Ok(Editor {
            image,
            size,
            ..self
        })
    }

    /// save( $path ) of the current image.
    pub fn save_as(&self, path: &Path) -> Result<Saved, MediaError> {
        self.save(&self.image, path)
    }

    /// save( generate_filename( 'rotated' ) ) of a re-oriented image.
    pub fn save_rotated(&self) -> Result<Saved, MediaError> {
        let path = self.generate_filename("rotated");
        self.save(&self.image, &path)
    }

    /// The big-image threshold step: resize( $threshold, $threshold ) and
    /// save as `-scaled`. None when no resize is needed.
    /// After the resize, maybe_exif_rotate() turns the resized image by the
    /// EXIF orientation; the flag says whether it rotated.
    pub fn scale_down(
        &self,
        threshold: i64,
        orientation: i64,
    ) -> Result<Option<(Saved, bool)>, MediaError> {
        let Some(dims) =
            resize_dimensions(self.width(), self.height(), threshold, threshold, false)
        else {
            return Ok(None);
        };
        let resized_img = self.resized(dims);
        let resized = Editor {
            file: self.file.clone(),
            size: Some((
                i64::from(resized_img.width()),
                i64::from(resized_img.height()),
            )),
            mime: self.mime,
            output_mime_type: self.output_mime_type,
            default_mime_type: self.default_mime_type,
            quality: self.quality,
            default_quality: self.default_quality,
            image: resized_img,
            profiles: self.profiles.clone(),
            resolution: self.resolution,
            bit_depth: self.bit_depth,
            progressive: self.progressive,
            pdf_alpha_removed: self.pdf_alpha_removed,
            imagick_options: self.imagick_options.clone(),
        };
        let (image, rotated) = match resized.exif_rotated(orientation) {
            Some(turned) => (turned.image, true),
            None => (resized.image, false),
        };
        let path = self.generate_filename("scaled");
        self.save(&image, &path).map(|saved| Some((saved, rotated)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions() {
        assert_eq!(resize_dimensions(100, 100, 150, 150, true), None);
        let d = resize_dimensions(800, 600, 150, 150, true).unwrap();
        assert_eq!(
            (d.dst_w, d.dst_h, d.src_x, d.src_y, d.src_w, d.src_h),
            (150, 150, 100, 0, 600, 600)
        );
        let d = resize_dimensions(800, 600, 300, 300, false).unwrap();
        assert_eq!((d.dst_w, d.dst_h), (300, 225));
        assert_eq!(resize_dimensions(800, 600, 1024, 1024, false), None);
        let d = resize_dimensions(800, 600, 768, 0, false).unwrap();
        assert_eq!((d.dst_w, d.dst_h), (768, 576));
        let left_top =
            resize_dimensions_crop(800, 600, 150, 150, Crop::Position(XCrop::Left, YCrop::Top))
                .unwrap();
        assert_eq!(
            (
                left_top.src_x,
                left_top.src_y,
                left_top.src_w,
                left_top.src_h
            ),
            (0, 0, 600, 600)
        );
        let right_bottom = resize_dimensions_crop(
            800,
            600,
            150,
            150,
            Crop::Position(XCrop::Right, YCrop::Bottom),
        )
        .unwrap();
        assert_eq!(
            (
                right_bottom.src_x,
                right_bottom.src_y,
                right_bottom.src_w,
                right_bottom.src_h
            ),
            (200, 0, 600, 600)
        );
        let portrait_bottom = resize_dimensions_crop(
            600,
            800,
            150,
            150,
            Crop::Position(XCrop::Center, YCrop::Bottom),
        )
        .unwrap();
        assert_eq!(
            (
                portrait_bottom.src_x,
                portrait_bottom.src_y,
                portrait_bottom.src_w,
                portrait_bottom.src_h
            ),
            (0, 200, 600, 600)
        );
    }

    #[test]
    fn editor_operations() {
        let img = ::image::DynamicImage::new_rgb8(800, 600);
        let bytes = Editor::encode_image(&img, "image/png", 82).unwrap();
        let dir = std::env::temp_dir().join(format!("wprs-editor-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("sample.png");
        std::fs::write(&src, &bytes).unwrap();

        let mut editor = Editor::load(&src, &bytes, "image/png").unwrap();
        assert!(Editor::test());
        assert_eq!((editor.width(), editor.height()), (800, 600));
        assert_eq!(editor.get_suffix().as_deref(), Some("800x600"));
        assert_eq!(editor.get_default_quality("image/jpeg"), 82);
        assert_eq!(editor.get_default_quality("image/webp"), 86);
        assert_eq!(editor.get_quality(), 82);
        assert!(editor.set_quality(Some(0)).is_ok());
        assert_eq!(editor.get_quality(), 1);
        assert!(editor.set_quality(Some(101)).is_err());
        assert!(editor.set_quality(Some(-1)).is_err());
        assert!(editor.set_quality(None).is_ok());
        assert_eq!(editor.get_quality(), 82);
        assert_eq!(Editor::get_extension(Some("image/jpeg")), Some("jpg"));
        assert_eq!(Editor::get_extension(Some("image/webp")), Some("webp"));
        assert_eq!(Editor::get_extension(None), None);
        assert_eq!(Editor::get_mime_type(Some("jpg")), Some("image/jpeg"));
        assert_eq!(Editor::get_mime_type(Some("webp")), Some("image/webp"));
        assert_eq!(Editor::get_mime_type(None), None);

        let (fname, ext, mime) = editor.get_output_format(Some("/tmp/out.heic"), None);
        assert_eq!(
            (fname.as_deref(), ext.as_str(), mime),
            (Some("/tmp/out.jpg"), "jpg", "image/jpeg")
        );
        assert_eq!(editor.output_mime_type(), Some("image/jpeg"));
        let (_, ext2, mime2) = editor.get_output_format(None, Some("image/webp"));
        assert_eq!((ext2.as_str(), mime2), ("webp", "image/webp"));
        assert_eq!(editor.get_quality(), 86);
        // Reset back to source mime clears output_mime_type and restores quality.
        let (_, ext3, mime3) = editor.get_output_format(None, None);
        assert_eq!((ext3.as_str(), mime3), ("png", "image/png"));
        assert_eq!(editor.output_mime_type(), None);
        assert_eq!(editor.get_quality(), 82);

        assert!(editor.update_size(Some(320), Some(240)));
        assert_eq!(editor.get_suffix().as_deref(), Some("320x240"));
        assert!(editor.update_size(None, None));
        assert_eq!(editor.get_suffix().as_deref(), Some("800x600"));
        assert_eq!(
            editor.generate_filename_with_options(Some(""), None, Some("WEBP")),
            dir.join("sample.webp")
        );

        editor.rotate(90).unwrap();
        assert_eq!((editor.width(), editor.height()), (600, 800));
        editor.flip(true, true);
        assert_eq!((editor.width(), editor.height()), (600, 800));
        editor.crop(10, 20, 400, 300, None, None, false).unwrap();
        assert_eq!((editor.width(), editor.height()), (400, 300));
        editor.resize(200, 150, Crop::None).unwrap();
        assert_eq!((editor.width(), editor.height()), (200, 150));
        // Same-size resize is a no-op returning Ok(()).
        editor.resize(200, 150, Crop::None).unwrap();
        let (mime, streamed) = editor.stream(Some("image/jpeg")).unwrap();
        assert_eq!(mime, "image/jpeg");
        let streamed_info = crate::image::getimagesize(&streamed).unwrap().unwrap();
        assert_eq!((streamed_info.width, streamed_info.height), (200, 150));

        let edited = dir.join("sample-e1234567890123.png");
        let saved = editor.save_in_place(&edited).unwrap();
        assert_eq!((saved.width, saved.height), (200, 150));
        let subs = editor
            .multi_resize(&[SubSize {
                name: "thumbnail".into(),
                width: 100,
                height: 100,
                crop: Crop::Center,
            }])
            .unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].0, "thumbnail");
        assert_eq!(subs[0].1.file, b"sample-e1234567890123-100x100.png");

        // save_with_format: nested non-existent directory creation (make_image) + format conversion.
        let nested_jpg = dir.join("nested/sub/converted.png");
        let saved_jpg = editor
            .save_with_format(Some(&nested_jpg), Some("image/jpeg"))
            .unwrap();
        assert_eq!(saved_jpg.mime, "image/jpeg");
        assert_eq!(saved_jpg.file, b"converted.jpg");
        assert!(saved_jpg.path.exists());
        assert_eq!(editor.mime(), "image/jpeg");
        // stream with unsupported MIME falls back to default_mime_type (image/jpeg).
        let (fallback_mime, _) = editor.stream(Some("image/bmp")).unwrap();
        assert_eq!(fallback_mime, "image/jpeg");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mime_lookup_requires_exact_extension_and_crop_checks_overflow() {
        assert_eq!(Editor::get_mime_type(Some("g")), None);
        assert_eq!(Editor::get_mime_type(Some("jpg")), Some("image/jpeg"));

        let dir = std::env::temp_dir().join("wprs-editor-overflow-test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("tiny.png");
        let img = ::image::DynamicImage::new_rgb8(16, 16);
        let bytes = Editor::encode_image(&img, "image/png", 82).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let mut editor = Editor::load(&file, &bytes, "image/png").unwrap();
        assert!(editor.crop(i64::MAX, 0, 10, 10, None, None, false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flip_resets_resolution_and_interlace_and_stream_write_checks_errors() {
        struct FailingWriter {
            fail_on_flush: bool,
        }
        impl std::io::Write for FailingWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.fail_on_flush {
                    Ok(buf.len())
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "short stream write",
                    ))
                }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                if self.fail_on_flush {
                    Err(std::io::Error::other("stream flush failed"))
                } else {
                    Ok(())
                }
            }
        }

        let dir = std::env::temp_dir().join("wprs-editor-7-2-test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("tiny.png");
        let img = ::image::DynamicImage::new_rgb8(8, 8);
        let bytes = Editor::encode_image(&img, "image/png", 82).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let mut editor = Editor::load(&file, &bytes, "image/png").unwrap();

        editor.resolution = Some((300, 300));
        editor.progressive = true;
        // Even a no-op flip resets resolution to 96x96 and disables interlacing (Trac #66113).
        editor.flip(false, false);
        assert_eq!(editor.resolution(), Some((96, 96)));
        assert!(!editor.progressive());

        // Stream write failure and flush failure both return Err (WP 7.2 make_image).
        let mut short_w = FailingWriter {
            fail_on_flush: false,
        };
        assert!(
            editor
                .make_image_to_writer(&mut short_w, &img, "image/png")
                .is_err()
        );
        let mut flush_w = FailingWriter {
            fail_on_flush: true,
        };
        assert!(
            editor
                .make_image_to_writer(&mut flush_w, &img, "image/png")
                .is_err()
        );
        let mut ok_buf = Vec::new();
        let written = editor
            .make_image_to_writer(&mut ok_buf, &img, "image/png")
            .unwrap();
        assert_eq!(written, ok_buf);
        assert!(!written.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
