use crate::App;
use crate::assets::ASSETS;
use axum::Json;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use std::sync::Arc;

pub const NO_STORE: &str = "no-store";
pub const CACHE_LONG: &str = "public, max-age=3600, s-maxage=604800, \
stale-while-revalidate=604800, stale-if-error=2592000";
pub const CACHE_DAILY: &str = "public, max-age=600, s-maxage=86400, \
stale-while-revalidate=86400, stale-if-error=604800";
const CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";
const POLICY: &str = "default-src 'none'; \
style-src 'self' 'unsafe-inline'; script-src 'self'; \
img-src 'self' data:; font-src 'self'; connect-src 'self'; \
base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
const QUERY_KEYS: [&str; 5] = ["q", "p", "page", "limit", "language"];
const API_KEYS: [&str; 8] =
    ["ids", "isbns", "author", "tag", "year_from", "year_to", "cover", "sort"];
const EXPOSED: &str = "ETag, Retry-After";
const ROBOTS: &str = "User-agent: GPTBot\n\
    User-agent: ClaudeBot\n\
    User-agent: meta-externalagent\n\
    User-agent: CCBot\n\
    User-agent: Bytespider\n\
    User-agent: AhrefsBot\n\
    Disallow: /\n\n\
    User-agent: *\n\
    Content-Signal: search=yes, ai-train=no\n\
    Disallow: /api/\nDisallow: /s?\nDisallow: /random\nDisallow: /suggest\n\n\
    Sitemap: https://shlf.bid/sitemap.xml\n";

pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(
        status: StatusCode,
        code: &'static str,
        message: impl Into<String>,
    ) -> ApiError {
        ApiError { status, code, message: message.into() }
    }

    pub fn not_found(what: &str) -> ApiError {
        ApiError::new(StatusCode::NOT_FOUND, "not_found", format!("{what} not found"))
    }

    pub fn invalid(message: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::BAD_REQUEST, "invalid_parameter", message)
    }

    pub fn unavailable() -> ApiError {
        let message = "Catalogue is loading";
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let error = json!({"error": {"code": self.code, "message": self.message}});
        (self.status, Json(error)).into_response()
    }
}

pub fn is_image(path: &str) -> bool {
    let routed = ["/a/", "/b/"].iter().any(|prefix| path.starts_with(prefix));
    routed && path.ends_with(".avif")
}

fn canonical_path(path: &str) -> String {
    let path = format!("/{}", path.trim_start_matches('/'));
    if ["/isbn/", "/api/v1/isbn/"].iter().any(|prefix| path.starts_with(prefix)) {
        return path;
    }
    let segments = path.split('/').map(|segment| {
        let padded = segment.len() > 1
            && segment.starts_with('0')
            && segment.bytes().all(|byte| byte.is_ascii_digit());
        let trimmed = segment.trim_start_matches('0');
        match padded {
            true if trimmed.is_empty() => "0",
            true => trimmed,
            false => segment,
        }
    });
    let joined = segments.collect::<Vec<_>>().join("/");
    match joined.trim_end_matches('/') {
        "" => "/".to_string(),
        trimmed => trimmed.to_string(),
    }
}

fn page_keys(path: &str) -> &'static [&'static str] {
    let listed = ["/a/", "/series/", "/l/"].iter().any(|prefix| path.starts_with(prefix));
    match path {
        "/s" => &["q", "p"],
        _ if listed => &["p"],
        _ => &[],
    }
}

fn canonical_query(path: &str, query: &str) -> String {
    let api = path.starts_with("/api/") || path == "/suggest";
    let known = |pair: &&str| {
        let key = pair.split('=').next().unwrap_or("");
        match api {
            true => QUERY_KEYS.contains(&key) || API_KEYS.contains(&key),
            false => page_keys(path).contains(&key) && *pair != "p=0",
        }
    };
    query.split('&').filter(known).collect::<Vec<_>>().join("&")
}

pub async fn canonical(request: Request, next: Next) -> Response {
    let uri = request.uri();
    let path = canonical_path(uri.path());
    let query = canonical_query(&path, uri.query().unwrap_or_default());
    let target = if query.is_empty() { path } else { format!("{path}?{query}") };
    if uri.path_and_query().is_some_and(|original| original.as_str() == target) {
        return next.run(request).await;
    }
    let mut response =
        (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, target)]).into_response();
    label(&mut response, CACHE_LONG, None);
    response
}

fn is_shared(path: &str) -> bool {
    path.starts_with("/api/v1/") || path == "/openapi.json" || is_image(path)
}

pub async fn harden(request: Request, next: Next) -> Response {
    let shared = is_shared(request.uri().path());
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if shared {
        let any = HeaderValue::from_static("*");
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, any);
        let exposed = HeaderValue::from_static(EXPOSED);
        headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, exposed);
    }
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

pub async fn cached(
    State(app): State<Arc<App>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let fresh = is_image(path) || path.ends_with("/random");
    if !matches!(*request.method(), Method::GET | Method::HEAD) || fresh {
        return next.run(request).await;
    }
    let etag = app.etag(request.uri());
    if etag.as_ref().is_some_and(|etag| matches_etag(request.headers(), etag)) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        label(&mut response, CACHE_LONG, etag.as_deref());
        return response;
    }
    let mut response = next.run(request).await;
    if response.headers().contains_key(header::CACHE_CONTROL) {
        return response;
    }
    let status = response.status();
    match status {
        StatusCode::OK => label(&mut response, CACHE_LONG, etag.as_deref()),
        _ if status.is_redirection() => label(&mut response, CACHE_LONG, None),
        _ => label(&mut response, NO_STORE, None),
    }
    response
}

fn matches_etag(headers: &HeaderMap, etag: &str) -> bool {
    let Some(value) =
        headers.get(header::IF_NONE_MATCH).and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    value.trim() == "*"
        || value
            .split(',')
            .any(|candidate| candidate.trim().trim_start_matches("W/") == etag)
}

pub fn label(response: &mut Response, policy: &'static str, etag: Option<&str>) {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    if let Some(value) = etag.and_then(|etag| HeaderValue::from_str(etag).ok()) {
        headers.insert(header::ETAG, value);
    }
}

pub fn with_cache(mut response: Response, policy: &'static str) -> Response {
    label(&mut response, policy, None);
    response
}

pub async fn asset(Path(name): Path<String>, headers: HeaderMap) -> Response {
    let Some(asset) = ASSETS.iter().find(|asset| asset.name == name) else {
        return with_cache(StatusCode::NOT_FOUND.into_response(), NO_STORE);
    };
    let accepts_brotli = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(',').any(|part| part.trim().starts_with("br")));
    let (body, encoding) =
        if accepts_brotli { (asset.brotli, Some("br")) } else { (asset.plain, None) };
    let mut response = Response::new(axum::body::Body::from(body));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE_IMMUTABLE));
    headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    if let Some(encoding) = encoding {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }
    response
}

pub async fn robots() -> Response {
    with_cache(ROBOTS.into_response(), CACHE_LONG)
}
