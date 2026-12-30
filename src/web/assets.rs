//! Embedded frontend asset serving with immutable hashed URLs (SPEC-08.R4).
//!
//! `htmx.min.js`, `@alpinejs/csp` (CSP build, no `unsafe-eval`), `app.css`,
//! `app.js`, and the brand `logo.svg` are compiled into the binary via
//! `include_bytes!`. No external CDN is ever referenced by templates.

use std::sync::OnceLock;

use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

const HTMX_JS: &[u8] = include_bytes!("../../assets/htmx.min.js");
const ALPINE_CSP_JS: &[u8] = include_bytes!("../../assets/alpine-csp.min.js");
const APP_CSS: &[u8] = include_bytes!("../../assets/app.css");
const APP_JS: &[u8] = include_bytes!("../../assets/app.js");
const LOGO_SVG: &[u8] = include_bytes!("../../assets/logo.svg");

/// Immutable asset cache policy (SPEC-08.R4).
pub const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";

/// Asset URLs embedded into templates.
#[derive(Debug, Clone)]
pub struct AssetUrls {
    pub htmx: String,
    pub alpine: String,
    pub css: String,
    pub js: String,
    pub logo: String,
}

struct Asset {
    file: &'static str,
    bytes: &'static [u8],
    content_type: &'static str,
}

fn assets() -> [Asset; 5] {
    [
        Asset {
            file: "htmx.min.js",
            bytes: HTMX_JS,
            content_type: "application/javascript; charset=utf-8",
        },
        Asset {
            file: "alpine-csp.min.js",
            bytes: ALPINE_CSP_JS,
            content_type: "application/javascript; charset=utf-8",
        },
        Asset {
            file: "app.css",
            bytes: APP_CSS,
            content_type: "text/css; charset=utf-8",
        },
        Asset {
            file: "app.js",
            bytes: APP_JS,
            content_type: "application/javascript; charset=utf-8",
        },
        Asset {
            file: "logo.svg",
            bytes: LOGO_SVG,
            content_type: "image/svg+xml",
        },
    ]
}

fn hash_short(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    hex::encode(&digest[..8])
}

fn build_asset_urls() -> AssetUrls {
    let list = assets();
    let find = |name: &str| -> String {
        let asset = list
            .iter()
            .find(|a| a.file == name)
            .expect("embedded asset exists");
        format!("/assets/{}/{}", hash_short(asset.bytes), asset.file)
    };
    AssetUrls {
        htmx: find("htmx.min.js"),
        alpine: find("alpine-csp.min.js"),
        css: find("app.css"),
        js: find("app.js"),
        logo: find("logo.svg"),
    }
}

/// Cached hashed asset URLs for template rendering.
pub fn asset_urls() -> AssetUrls {
    static URLS: OnceLock<AssetUrls> = OnceLock::new();
    URLS.get_or_init(build_asset_urls).clone()
}

/// `GET /assets/:hash/:file` handler.
pub async fn serve_asset(Path((hash, file)): Path<(String, String)>) -> Response {
    let Some(asset) = assets().into_iter().find(|a| a.file == file) else {
        return (StatusCode::NOT_FOUND, "asset not found").into_response();
    };
    let expected = hash_short(asset.bytes);
    if hash != expected {
        return (StatusCode::NOT_FOUND, "asset not found").into_response();
    }
    let mut response = Response::new(Body::from(asset.bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(asset.content_type),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(IMMUTABLE_CACHE),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_urls_are_hashed_and_assets_embedded() {
        let urls = asset_urls();
        assert!(urls.css.starts_with("/assets/"));
        assert!(urls.css.ends_with("/app.css"));
        assert!(urls.htmx.ends_with("/htmx.min.js"));
        assert!(urls.alpine.ends_with("/alpine-csp.min.js"));
        assert!(urls.js.ends_with("/app.js"));
        assert!(urls.logo.starts_with("/assets/"));
        assert!(urls.logo.ends_with("/logo.svg"));
        let logo = std::str::from_utf8(LOGO_SVG).unwrap();
        assert!(logo.contains("<svg"));
        let alpine = std::str::from_utf8(ALPINE_CSP_JS).unwrap();
        assert!(alpine.len() > 1000);
        // CSP build must not rely on unsafe-eval.
        assert!(!alpine.contains("new Function"));
    }
}
