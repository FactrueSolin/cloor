//! Browser WASM exports: a thin adapter over the core, no business logic.
//! Errors become JS exceptions carrying the same messages as the HTTP API.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn analyze(bytes: &[u8]) -> Result<JsValue, JsValue> {
    let analysis =
        crate::analyze_bytes(bytes).map_err(|error| JsValue::from_str(error.message()))?;
    serde_wasm_bindgen::to_value(&analysis).map_err(|error| JsValue::from_str(&error.to_string()))
}

#[wasm_bindgen]
pub fn render_png(width: u32, height: u32, r: u8, g: u8, b: u8) -> Result<Vec<u8>, JsValue> {
    crate::render_png(width, height, [r, g, b]).map_err(|error| JsValue::from_str(error.message()))
}

// Parity tests run only on the wasm target (wasm-bindgen-test is a
// wasm32-only dev-dependency); native `cargo test` covers the core rules.
#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use crate::color::Analysis;
    use std::io::Cursor;
    use wasm_bindgen_test::*;

    fn analyze_value(bytes: &[u8]) -> Analysis {
        serde_wasm_bindgen::from_value(analyze(bytes).unwrap()).unwrap()
    }

    fn png_of(image: &image::DynamicImage) -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        png.into_inner()
    }

    // Expected values below are the native Rust results; WASM must match them.
    #[wasm_bindgen_test]
    fn sixteen_bit_low_alpha_matches_native_result() {
        let image = image::ImageBuffer::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([65535_u16, 0, 0, 1])
            } else {
                image::Rgba([0_u16, 0, 65535, 2])
            }
        });
        let png = png_of(&image::DynamicImage::ImageRgba16(image));
        let analysis = analyze_value(&png);
        assert_eq!(analysis.average.rgb, [156, 0, 213]);
        assert_eq!(analysis.average.hex, "#9C00D5");
        assert_eq!((analysis.width, analysis.height), (2, 1));
    }

    #[wasm_bindgen_test]
    fn alpha_weighting_matches_native_result() {
        let image = image::RgbaImage::from_fn(3, 1, |x, _| match x {
            0 => image::Rgba([255, 0, 0, 255]),
            1 => image::Rgba([0, 0, 255, 128]),
            _ => image::Rgba([0, 255, 0, 0]),
        });
        let analysis = analyze_value(&png_of(&image::DynamicImage::ImageRgba8(image)));
        assert_eq!(analysis.average.rgb, [213, 0, 156]);
    }

    #[wasm_bindgen_test]
    fn transparent_image_rejects_with_shared_message() {
        let png = png_of(&image::DynamicImage::ImageRgba8(image::RgbaImage::new(
            1, 1,
        )));
        let error = analyze(&png).unwrap_err();
        assert!(error.as_string().unwrap().contains("完全透明"));
    }

    #[wasm_bindgen_test]
    fn saturated_red_flags_gamut_adjustment() {
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        let analysis = analyze_value(&png_of(&image::DynamicImage::ImageRgba8(image)));
        assert!(analysis.gamut_adjusted);
        assert!(analysis.complement.chroma < analysis.average.chroma);
        assert_eq!(analysis.average.lightness, analysis.complement.lightness);
    }

    #[wasm_bindgen_test]
    fn neutral_gray_stays_neutral() {
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([128, 128, 128, 255]));
        let analysis = analyze_value(&png_of(&image::DynamicImage::ImageRgba8(image)));
        assert_eq!(analysis.complement.rgb, [128; 3]);
        assert!(!analysis.gamut_adjusted);
    }

    #[wasm_bindgen_test]
    fn oversized_upload_rejects_with_shared_message() {
        let error = analyze(&vec![0_u8; crate::MAX_UPLOAD + 1]).unwrap_err();
        assert!(error.as_string().unwrap().contains("20 MiB"));
    }

    #[wasm_bindgen_test]
    fn render_png_matches_native_pixels_and_dimensions() {
        let color = [160_u8, 130, 110];
        let png = render_png(3, 2, color[0], color[1], color[2]).unwrap();
        assert_eq!(png, crate::render_png(3, 2, color).unwrap());
        let image = image::load_from_memory(&png).unwrap().into_rgb8();
        assert_eq!(image.dimensions(), (3, 2));
        assert!(image.pixels().all(|pixel| pixel.0 == color));
    }

    #[wasm_bindgen_test]
    fn render_png_rejects_invalid_dimensions() {
        let error = render_png(0, 1, 0, 0, 0).unwrap_err();
        assert!(error.as_string().unwrap().contains("1600 万像素"));
    }
}
