mod color;

use std::{io::Cursor, sync::Arc};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, State,
        rejection::{BytesRejection, JsonRejection},
    },
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use image::{ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

const MAX_UPLOAD: usize = 20 * 1024 * 1024;
const MAX_PIXELS: u64 = 16_000_000;
type Capacity = Arc<Semaphore>;
type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug)]
struct ApiError(StatusCode, String);

impl ApiError {
    fn invalid(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, message.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct ErrorBody {
            error: String,
        }
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}

fn check_dimensions(width: u32, height: u32) -> ApiResult<()> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(ApiError::invalid(
            "图片尺寸须大于零，且不超过 1600 万像素。",
        ));
    }
    Ok(())
}

fn analyze_bytes(bytes: &[u8]) -> ApiResult<color::Analysis> {
    let format = image::guess_format(bytes)
        .map_err(|_| ApiError::invalid("无法识别图片。请使用 PNG、JPEG、WebP 或 GIF。"))?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(ApiError::invalid("暂时只支持 PNG、JPEG、WebP 和 GIF。"));
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    let decoder = bounded_decoder(bytes, format, limits)?;
    let image = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| ApiError::invalid("无法解码图片，文件可能损坏或超出解码内存预算。"))?;
    color::analyze_image(&image).map_err(ApiError::invalid)
}

fn bounded_decoder(
    bytes: &[u8],
    format: ImageFormat,
    mut limits: image::Limits,
) -> ApiResult<impl ImageDecoder + '_> {
    // Apply the allocation budget before parsing metadata, not just pixels.
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| ApiError::invalid("无法读取图片，文件可能损坏或超出解码内存预算。"))?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;
    // Match ImageReader::decode: reserve the output buffer before handing the
    // remaining budget to the codec. from_decoder does not do this itself.
    limits
        .reserve(decoder.total_bytes())
        .map_err(|_| ApiError::invalid("图片像素缓冲区超出解码内存预算。"))?;
    decoder
        .set_limits(limits)
        .map_err(|_| ApiError::invalid("图片超出解码内存预算。"))?;
    Ok(decoder)
}

async fn analyze(
    State(capacity): State<Capacity>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<color::Analysis>> {
    let bytes = body.map_err(|_| {
        ApiError(
            StatusCode::PAYLOAD_TOO_LARGE,
            "图片不能超过 20 MiB。".into(),
        )
    })?;
    let permit = capacity.try_acquire_owned().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "正在处理其他图片，请稍后重试。".into(),
        )
    })?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        analyze_bytes(&bytes).map(Json)
    })
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "图片处理失败，请重试。".into(),
        )
    })?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenderRequest {
    width: u32,
    height: u32,
    color: [u8; 3],
}

fn render_png(request: RenderRequest) -> ApiResult<Vec<u8>> {
    check_dimensions(request.width, request.height)?;
    let image = RgbImage::from_pixel(request.width, request.height, Rgb(request.color));
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::Png).map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "无法生成 PNG，请重试。".into(),
        )
    })?;
    Ok(output.into_inner())
}

async fn render(
    State(capacity): State<Capacity>,
    request: Result<Json<RenderRequest>, JsonRejection>,
) -> ApiResult<Response> {
    let Json(request) = request.map_err(|_| ApiError::invalid("下载参数无效，请重新载入图片。"))?;
    check_dimensions(request.width, request.height)?;
    let permit = capacity.try_acquire_owned().map_err(|_| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "正在处理其他图片，请稍后重试。".into(),
        )
    })?;
    let png = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        render_png(request)
    })
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "PNG 生成失败，请重试。".into(),
        )
    })??;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"complement.png\"",
            ),
        ],
        png,
    )
        .into_response())
}

fn app() -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route("/api/analyze", post(analyze))
        .route("/api/render", post(render))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD))
        .with_state(Arc::new(Semaphore::new(2)))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    println!("补色画室已启动：http://127.0.0.1:3000");
    axum::serve(listener, app())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    async fn post(path: &str, body: impl Into<Body>, content_type: &str) -> Response {
        app()
            .oneshot(
                Request::post(path)
                    .header(header::CONTENT_TYPE, content_type)
                    .body(body.into())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn analyze_and_download_end_to_end() {
        let png = render_png(RenderRequest {
            width: 3,
            height: 2,
            color: [160, 130, 110],
        })
        .unwrap();
        let response = post("/api/analyze", png, "image/png").await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), MAX_UPLOAD).await.unwrap();
        let analysis: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(analysis["width"], 3);
        assert_eq!(analysis["height"], 2);
        assert_eq!(analysis["average"]["hex"], "#A0826E");
        let color: [u8; 3] = serde_json::from_value(analysis["complement"]["rgb"].clone()).unwrap();
        let body = serde_json::json!({ "width": 3, "height": 2, "color": color }).to_string();
        let response = post("/api/render", body, "application/json").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        let bytes = to_bytes(response.into_body(), MAX_UPLOAD).await.unwrap();
        let image = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(image.dimensions(), (3, 2));
        assert!(image.pixels().all(|pixel| pixel.0 == color));
    }

    #[tokio::test]
    async fn invalid_and_oversized_uploads_return_json_errors() {
        for (bytes, status) in [
            (vec![0_u8; 10], StatusCode::BAD_REQUEST),
            (vec![0_u8; MAX_UPLOAD + 1], StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            let response = post("/api/analyze", bytes, "image/png").await;
            assert_eq!(response.status(), status);
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            assert!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["error"].is_string()
            );
        }
    }

    #[tokio::test]
    async fn invalid_render_requests_are_rejected() {
        for body in [
            r#"{"width":0,"height":1,"color":[0,0,0]}"#,
            r#"{"width":4001,"height":4000,"color":[0,0,0]}"#,
            r#"{"width":1,"height":1,"color":[256,0,0]}"#,
            "{}",
        ] {
            assert_eq!(
                post("/api/render", body, "application/json").await.status(),
                StatusCode::BAD_REQUEST
            );
        }
    }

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
        assert!(error.1.contains("暂时只支持"));
    }

    #[test]
    fn oversized_image_header_is_rejected_before_decoding() {
        let mut png = render_png(RenderRequest {
            width: 1,
            height: 1,
            color: [0, 0, 0],
        })
        .unwrap();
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
        assert!(error.1.contains("1600 万像素"));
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
        let png = render_png(RenderRequest {
            width: 1,
            height: 1,
            color: [0, 0, 0],
        })
        .unwrap();
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(2);
        assert!(bounded_decoder(&png, ImageFormat::Png, limits).is_err());
    }

    #[tokio::test]
    async fn capacity_limit_rejects_work_without_queuing() {
        let capacity = Arc::new(Semaphore::new(0));
        let result = analyze(State(capacity), Ok(Bytes::from_static(b"image"))).await;
        assert_eq!(result.unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn saturated_and_transparent_images_follow_color_rules() {
        for (rgba, expected_status) in [
            ([255, 0, 0, 255], StatusCode::OK),
            ([255, 0, 0, 0], StatusCode::BAD_REQUEST),
        ] {
            let image = image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba));
            let mut png = Cursor::new(Vec::new());
            image.write_to(&mut png, ImageFormat::Png).unwrap();
            let response = post("/api/analyze", png.into_inner(), "image/png").await;
            assert_eq!(response.status(), expected_status);
            if expected_status == StatusCode::OK {
                let bytes = to_bytes(response.into_body(), MAX_UPLOAD).await.unwrap();
                let analysis: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(analysis["gamut_adjusted"], true);
            }
        }
    }
}
