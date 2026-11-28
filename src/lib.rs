//! Transport-free core: decode bounded images, analyze colors, render PNGs.
//! The browser WASM layer (`wasm`) is a thin adapter over this module; all
//! product rules and messages live here. Native `cargo test` exercises the
//! same rules; the shipped product is browser-only (Cloudflare Workers static
//! hosting, no server-side API).

pub mod color;

mod wasm;

use std::io::Cursor;

use image::{ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage};

pub const MAX_UPLOAD: usize = 20 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 16_000_000;
pub const DECODE_BUDGET: u64 = 128 * 1024 * 1024;

/// Core failure without transport semantics; the WASM layer maps variants to
/// JS exceptions and reuses the same messages.
#[derive(Debug)]
pub enum CoreError {
    /// Bad input: unrecognized, unsupported, oversized, corrupt, or transparent.
    Invalid(String),
    /// Upload exceeds `MAX_UPLOAD`.
    TooLarge,
    /// Processing failed despite valid input.
    Internal(String),
}

impl CoreError {
    pub fn message(&self) -> &str {
        match self {
            Self::Invalid(message) | Self::Internal(message) => message,
            Self::TooLarge => "图片不能超过 20 MiB。",
        }
    }
}

pub fn check_dimensions(width: u32, height: u32) -> Result<(), CoreError> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(CoreError::Invalid(
            "图片尺寸须大于零，且不超过 1600 万像素。".into(),
        ));
    }
    Ok(())
}

pub fn analyze_bytes(bytes: &[u8]) -> Result<color::Analysis, CoreError> {
    if bytes.len() > MAX_UPLOAD {
        return Err(CoreError::TooLarge);
    }
    let format = image::guess_format(bytes)
        .map_err(|_| CoreError::Invalid("无法识别图片。请使用 PNG、JPEG、WebP 或 GIF。".into()))?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(CoreError::Invalid(
            "暂时只支持 PNG、JPEG、WebP 和 GIF。".into(),
        ));
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(DECODE_BUDGET);
    let decoder = bounded_decoder(bytes, format, limits)?;
    let image = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| CoreError::Invalid("无法解码图片，文件可能损坏或超出解码内存预算。".into()))?;
    color::analyze_image(&image).map_err(|message| CoreError::Invalid(message.into()))
}

pub fn bounded_decoder(
    bytes: &[u8],
    format: ImageFormat,
    mut limits: image::Limits,
) -> Result<impl ImageDecoder + '_, CoreError> {
    // Apply the allocation budget before parsing metadata, not just pixels.
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| CoreError::Invalid("无法读取图片，文件可能损坏或超出解码内存预算。".into()))?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;
    // Match ImageReader::decode: reserve the output buffer before handing the
    // remaining budget to the codec. from_decoder does not do this itself.
    limits
        .reserve(decoder.total_bytes())
        .map_err(|_| CoreError::Invalid("图片像素缓冲区超出解码内存预算。".into()))?;
    decoder
        .set_limits(limits)
        .map_err(|_| CoreError::Invalid("图片超出解码内存预算。".into()))?;
    Ok(decoder)
}

pub fn render_png(width: u32, height: u32, color: [u8; 3]) -> Result<Vec<u8>, CoreError> {
    check_dimensions(width, height)?;
    let image = RgbImage::from_pixel(width, height, Rgb(color));
    let mut output = Cursor::new(Vec::new());
    image
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| CoreError::Internal("无法生成 PNG，请重试。".into()))?;
    Ok(output.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_are_bounded_without_overflow() {
        assert!(check_dimensions(4000, 4000).is_ok());
        assert!(check_dimensions(u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn every_advertised_image_format_decodes() {
        let image =
            image::DynamicImage::ImageRgb8(RgbImage::from_pixel(3, 2, Rgb([160, 130, 110])));
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Gif,
        ] {
            let mut encoded = Cursor::new(Vec::new());
            image.write_to(&mut encoded, format).unwrap();
            let analysis = analyze_bytes(encoded.get_ref()).unwrap();
            assert_eq!((analysis.width, analysis.height), (3, 2));
            // JPEG is lossy; the other formats preserve this single-color input.
            for (actual, expected) in analysis.average.rgb.into_iter().zip([160_u8, 130, 110]) {
                assert!(
                    actual.abs_diff(expected) <= 2,
                    "{format:?}: {actual} != {expected}"
                );
            }
        }
    }

    #[test]
    fn unsupported_format_is_rejected() {
        let error = analyze_bytes(b"BM unsupported BMP image").unwrap_err();
        assert!(error.message().contains("暂时只支持"));
    }

    #[test]
    fn oversized_upload_is_rejected() {
        let error = analyze_bytes(&vec![0_u8; MAX_UPLOAD + 1]).unwrap_err();
        assert!(matches!(error, CoreError::TooLarge));
    }

    #[test]
    fn oversized_image_header_is_rejected_before_decoding() {
        let mut png = render_png(1, 1, [0, 0, 0]).unwrap();
        // PNG's first chunk is IHDR. Update width and its CRC, but leave the
        // tiny image data intact: the size check must run before pixel decoding.
        png[16..20].copy_from_slice(&16_000_001_u32.to_be_bytes());
        let mut crc = u32::MAX;
        for &byte in &png[12..29] {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        let error = analyze_bytes(&png).unwrap_err();
        assert!(error.message().contains("1600 万像素"));
    }

    #[test]
    fn animated_gif_uses_only_the_first_frame() {
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for rgba in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        2,
                        1,
                        image::Rgba(rgba),
                    )))
                    .unwrap();
            }
        }
        assert_eq!(analyze_bytes(&gif).unwrap().average.rgb, [255, 0, 0]);
    }

    #[test]
    fn sixteen_bit_png_preserves_low_alpha_weights() {
        let image = image::ImageBuffer::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([65535_u16, 0, 0, 1])
            } else {
                image::Rgba([0_u16, 0, 65535, 2])
            }
        });
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).unwrap();
        let analysis = analyze_bytes(png.get_ref()).unwrap();
        assert_eq!(analysis.average.rgb, [156, 0, 213]);
    }

    #[test]
    fn compressed_png_metadata_is_bounded_during_initial_parse() {
        use image::ImageEncoder;
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(vec![0; 8192]).unwrap();
        encoder
            .write_image(&[0, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        for (budget, expected_profile) in [(4096, false), (65536, true)] {
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(budget);
            let mut decoder = bounded_decoder(&png, ImageFormat::Png, limits).unwrap();
            // png intentionally discards ancillary ICC metadata when it exceeds
            // its budget instead of rejecting otherwise valid image pixels.
            assert_eq!(decoder.icc_profile().unwrap().is_some(), expected_profile);
        }
    }

    #[test]
    fn output_buffer_must_fit_the_decode_budget() {
        let png = render_png(1, 1, [0, 0, 0]).unwrap();
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(2);
        assert!(bounded_decoder(&png, ImageFormat::Png, limits).is_err());
    }

    #[test]
    fn transparent_image_is_rejected_with_the_shared_message() {
        let image = image::RgbaImage::new(1, 1);
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).unwrap();
        let error = analyze_bytes(png.get_ref()).unwrap_err();
        assert!(error.message().contains("完全透明"));
    }
}
