//! Average in linear sRGB, then rotate the perceptual OKLCH hue by 180°.
//! Transparent pixels contribute in proportion to their alpha, without a matte.

use image::{DynamicImage, ImageBuffer, Pixel};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Color {
    pub hex: String,
    pub rgb: [u8; 3],
    pub lightness: f64,
    pub chroma: f64,
    pub hue: f64,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Analysis {
    pub width: u32,
    pub height: u32,
    pub average: Color,
    pub complement: Color,
    pub gamut_adjusted: bool,
}

fn linearize(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(value: f64) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let encoded = if value <= 0.0031308 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

fn to_oklch([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let lightness = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let chroma = a.hypot(b);
    // Matrix round-off must not give neutral grays a spurious hue.
    if chroma < 1e-7 {
        [lightness, 0.0, 0.0]
    } else {
        [lightness, chroma, b.atan2(a).to_degrees().rem_euclid(360.0)]
    }
}

fn to_linear([lightness, chroma, hue]: [f64; 3]) -> [f64; 3] {
    let a = chroma * hue.to_radians().cos();
    let b = chroma * hue.to_radians().sin();
    let l = (lightness + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (lightness - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (lightness - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ]
}

fn in_gamut(rgb: [f64; 3]) -> bool {
    rgb.iter()
        .all(|&value| (-1e-7..=1.0 + 1e-7).contains(&value))
}

fn color(rgb: [f64; 3], [lightness, chroma, hue]: [f64; 3]) -> Color {
    let rgb = rgb.map(encode);
    Color {
        hex: format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]),
        rgb,
        lightness,
        chroma,
        hue,
    }
}

pub(crate) trait Sample {
    fn normalized(self) -> f64;
}

impl Sample for u8 {
    fn normalized(self) -> f64 {
        f64::from(self) / 255.0
    }
}

impl Sample for u16 {
    fn normalized(self) -> f64 {
        f64::from(self) / 65535.0
    }
}

impl Sample for f32 {
    fn normalized(self) -> f64 {
        f64::from(self).clamp(0.0, 1.0)
    }
}

fn analyze<P>(image: &ImageBuffer<P, Vec<P::Subpixel>>) -> Result<Analysis, &'static str>
where
    P: Pixel,
    P::Subpixel: Sample,
{
    let mut sum = [0.0; 3];
    let mut weight = 0.0;
    for pixel in image.pixels() {
        let pixel = pixel.to_rgba();
        let alpha = pixel[3].normalized();
        for channel in 0..3 {
            sum[channel] += linearize(pixel[channel].normalized()) * alpha;
        }
        weight += alpha;
    }
    if weight == 0.0 {
        return Err("这张图片完全透明，没有可计算的颜色。");
    }
    let average_rgb = sum.map(|value| value / weight);
    let average_lch = to_oklch(average_rgb);
    let [lightness, chroma, hue] = average_lch;
    let complementary_hue = if chroma == 0.0 {
        0.0
    } else {
        (hue + 180.0).rem_euclid(360.0)
    };
    let mut complement_lch = [lightness, chroma, complementary_hue];
    let gamut_adjusted = !in_gamut(to_linear(complement_lch));
    if gamut_adjusted {
        // Reduce only chroma: clipping RGB would also change hue and lightness.
        let mut lower = 0.0;
        let mut upper = chroma;
        for _ in 0..32 {
            let middle = (lower + upper) / 2.0;
            if in_gamut(to_linear([lightness, middle, complementary_hue])) {
                lower = middle;
            } else {
                upper = middle;
            }
        }
        complement_lch[1] = lower;
    }
    Ok(Analysis {
        width: image.width(),
        height: image.height(),
        average: color(average_rgb, average_lch),
        complement: color(to_linear(complement_lch), complement_lch),
        gamut_adjusted,
    })
}

pub fn analyze_image(image: &DynamicImage) -> Result<Analysis, &'static str> {
    // Keep the decoder's channel and alpha precision until the final result.
    // Iteration does not allocate another full-size image buffer.
    match image {
        DynamicImage::ImageLuma8(image) => analyze(image),
        DynamicImage::ImageLumaA8(image) => analyze(image),
        DynamicImage::ImageRgb8(image) => analyze(image),
        DynamicImage::ImageRgba8(image) => analyze(image),
        DynamicImage::ImageLuma16(image) => analyze(image),
        DynamicImage::ImageLumaA16(image) => analyze(image),
        DynamicImage::ImageRgb16(image) => analyze(image),
        DynamicImage::ImageRgba16(image) => analyze(image),
        DynamicImage::ImageRgb32F(image) => analyze(image),
        DynamicImage::ImageRgba32F(image) => analyze(image),
        _ => Err("暂不支持这张图片的像素格式，请先转换为标准 sRGB PNG。"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn averages_in_linear_light_not_encoded_rgb() {
        let image = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255, 255, 255, 255])
            }
        });
        let result = analyze(&image).unwrap();
        assert_eq!(result.average.rgb, [188; 3]);
        assert_eq!(result.complement.rgb, [188; 3]);
        assert_eq!(result.average.chroma, 0.0);
        assert!(!result.gamut_adjusted);
    }

    #[test]
    fn alpha_weights_colors_and_ignores_hidden_rgb() {
        let image = RgbaImage::from_fn(3, 1, |x, _| match x {
            0 => Rgba([255, 0, 0, 255]),
            1 => Rgba([0, 0, 255, 128]),
            _ => Rgba([0, 255, 0, 0]),
        });
        let result = analyze(&image).unwrap();
        assert_eq!(result.average.rgb, [213, 0, 156]);
    }

    #[test]
    fn transparent_image_has_no_average() {
        assert!(analyze(&RgbaImage::new(1, 1)).is_err());
    }

    #[test]
    fn complement_retains_lightness_and_rotates_hue() {
        let result = analyze(&RgbaImage::from_pixel(1, 1, Rgba([160, 130, 110, 255]))).unwrap();
        assert_eq!(result.average.rgb, [160, 130, 110]);
        assert_eq!(result.average.lightness, result.complement.lightness);
        assert!((result.average.chroma - result.complement.chroma).abs() < 1e-10);
        assert!((result.complement.hue - (result.average.hue + 180.0) % 360.0).abs() < 1e-10);
        assert!(!result.gamut_adjusted);
    }

    #[test]
    fn saturated_colors_reduce_chroma_to_fit_gamut() {
        let result = analyze(&RgbaImage::from_pixel(1, 1, Rgba([255, 0, 0, 255]))).unwrap();
        assert!(result.gamut_adjusted);
        assert!(result.complement.chroma < result.average.chroma);
        assert_eq!(result.average.lightness, result.complement.lightness);
        assert!(in_gamut(to_linear([
            result.complement.lightness,
            result.complement.chroma,
            result.complement.hue
        ])));
    }

    #[test]
    fn black_white_and_neutral_gray_remain_neutral() {
        for value in [0, 64, 128, 255] {
            let result = analyze(&RgbaImage::from_pixel(
                1,
                1,
                Rgba([value, value, value, 255]),
            ))
            .unwrap();
            assert_eq!(result.complement.rgb, [value; 3]);
        }
    }

    #[test]
    fn srgb_round_trip() {
        for value in 0..=255 {
            assert_eq!(encode(linearize(f64::from(value) / 255.0)), value);
        }
    }
}
