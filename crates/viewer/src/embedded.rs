use axum::body::Body;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
struct FrontendAssets;

/// Serve built frontend assets embedded in the binary, with SPA fallback to `index.html`.
pub async fn serve_embedded(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    let requested = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    if let Some(file) = FrontendAssets::get(requested) {
        return asset_response(requested, file.data.into_owned());
    }

    // Do not mask missing static bundle files with index.html.
    if requested.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }

    if let Some(index) = FrontendAssets::get("index.html") {
        return asset_response("index.html", index.data.into_owned());
    }

    StatusCode::NOT_FOUND.into_response()
}

fn asset_response(path: &str, bytes: Vec<u8>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache_control = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::CACHE_CONTROL, cache_control)
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_frontend_contains_index_html() {
        assert_eq!(crate::FRONTEND_DIST_REL, "../../frontend/dist");
        assert!(
            FrontendAssets::get("index.html").is_some(),
            "embedded frontend/dist must contain index.html"
        );
    }
}
