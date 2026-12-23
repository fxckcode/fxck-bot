//! The page itself, built into the binary so it needs no other files or hosts.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

macro_rules! files {
    ($($path:literal => $kind:literal),* $(,)?) => {
        const FILES: &[(&str, &str, &[u8])] = &[$((
            concat!("/", $path),
            $kind,
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/dashboard/", $path)),
        )),*];
    };
}

files! {
    "index.html" => "text/html; charset=utf-8",
    "styles.css" => "text/css; charset=utf-8",
    "fonts.css" => "text/css; charset=utf-8",
    "vendor/standalone.umd.js" => "text/javascript; charset=utf-8",
    "js/brand.js" => "text/javascript; charset=utf-8",
    "js/icons.js" => "text/javascript; charset=utf-8",
    "js/api.js" => "text/javascript; charset=utf-8",
    "js/ui.js" => "text/javascript; charset=utf-8",
    "js/pages.js" => "text/javascript; charset=utf-8",
    "js/app.js" => "text/javascript; charset=utf-8",
    "brand/mark-dark.svg" => "image/svg+xml",
    "brand/mark-light.svg" => "image/svg+xml",
    "brand/wordmark-dark.svg" => "image/svg+xml",
    "brand/wordmark-light.svg" => "image/svg+xml",
    "fonts/figtree-latin-wght-normal.woff2" => "font/woff2",
    "fonts/quicksand-latin-wght-normal.woff2" => "font/woff2",
    "fonts/jetbrains-mono-latin-wght-normal.woff2" => "font/woff2",
}

pub fn get(path: &str) -> Response {
    let path = if path == "/" { "/index.html" } else { path };
    let Some((_, kind, bytes)) = FILES.iter().find(|(name, ..)| *name == path) else {
        return (StatusCode::NOT_FOUND, "There is nothing here.").into_response();
    };
    // Checked again on each visit, so an updated bot never mixes old and new files.
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static(kind)),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
    ];
    (headers, *bytes).into_response()
}
