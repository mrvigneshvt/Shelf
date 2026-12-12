use crate::http::{CACHE_LONG, with_cache};
use axum::http::header;
use axum::response::{Html, IntoResponse, Response};
use std::sync::LazyLock;

const SPEC: &str = include_str!("../openapi.json");
static PAGE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "<!doctype html><html lang=en><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width,initial-scale=1\">\
<title>Shelf Book API reference: free JSON API for books, authors and ISBNs</title>\
<meta name=description content=\"OpenAPI reference of the free Shelf book API: search, \
works, ISBN lookup, series, authors, similar books and covers. No API key.\">\
<link rel=canonical href=https://shlf.bid/docs><link rel=icon href={icon}>\
<link rel=stylesheet href={style}>\
<style>.swagger-ui .opblock-get .opblock-summary-method{{background:#1d65a6}}\
.swagger-ui .info .title small.version-stamp{{background:#3b6e00}}\
.swagger-ui .info a{{color:#1a5fb4}}\
.swagger-ui .opblock-summary-path{{padding-block:4px}}\
.swagger-ui .scheme-container{{display:none}}</style>\
<div id=swagger-ui><noscript><h1>Shelf Book API reference</h1>\
<p>Free JSON book API. Overview and endpoints: <a href=/api>shlf.bid/api</a>, \
spec: <a href=/openapi.json>openapi.json</a>, \
<a href=/api#clients>official clients</a>.</p></noscript></div>\
<script src={bundle} defer></script><script src={script} defer></script>",
        icon = crate::assets::FAVICON,
        style = crate::assets::SWAGGER_STYLE,
        bundle = crate::assets::SWAGGER_BUNDLE,
        script = crate::assets::SCRIPT,
    )
});

pub async fn page() -> Response {
    with_cache(Html(PAGE.as_str()).into_response(), CACHE_LONG)
}

pub async fn spec() -> Response {
    let headers = [(header::CONTENT_TYPE, "application/json")];
    with_cache((headers, SPEC).into_response(), CACHE_LONG)
}
