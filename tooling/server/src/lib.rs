mod answers;
mod api;
mod covers;
mod edits;
mod lists;
mod pages;
mod requests;
mod shelf;
mod sitemap;
#[cfg(test)]
mod tests;

pub use edits::undo as undo_edits;
pub use requests::write_requests;
pub use sitemap::write_sitemap;

use arc_swap::ArcSwapOption;
use axum::{
    Extension, Router,
    extract::{FromRequestParts, Path, Request, State},
    http::{HeaderValue, StatusCode, header, request::Parts},
    middleware::{Next, from_fn_with_state},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use bookinfo::offline::{
    Library,
    books::Books,
    facts::Facts,
    library::newest_catalogue,
    translations::{self, Translations},
};
use covers::Covers;
use edits::Changes;
use shelf::Shelf;
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io,
    path::{self, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{task::spawn_blocking, time::sleep};

const CHECK_INTERVAL: Duration = Duration::from_secs(60);
const MAX_PAGE: usize = 50;
const NOT_FOUND: &str = include_str!("../static/404.html");
const PAGE_CACHE: &str = "public, max-age=3600, s-maxage=604800, \
    stale-while-revalidate=604800, stale-if-error=2592000";
/// Edits cannot clear the lists they change from the cache, so those stay for an hour.
const API_CACHE: &str = "public, max-age=3600, s-maxage=3600, \
    stale-while-revalidate=86400, stale-if-error=2592000";
const SITEMAP_CACHE: &str = "public, max-age=600, s-maxage=86400";

/// Where the site finds its data and keeps its covers.
#[derive(Clone)]
pub struct Directories {
    /// Contains `catalogue-<date>/books.bin.000`, … and `books.json`.
    pub catalogues: PathBuf,
    /// Contains `facts.jsonl`, `translations/`, `sitemap.xml` and `sitemap/`.
    pub data: PathBuf,
    pub covers: PathBuf,
}

struct Site {
    directories: Directories,
    shelf: ArcSwapOption<Shelf>,
    covers: Covers,
    edits: edits::Edits,
}

/// The current data, the same for a whole request.
#[derive(Clone)]
struct Loaded(Arc<Shelf>);

impl<S: Send + Sync> FromRequestParts<S> for Loaded {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Loaded, Response> {
        let loaded = parts.extensions.get::<Loaded>().cloned();
        loaded.ok_or_else(|| StatusCode::SERVICE_UNAVAILABLE.into_response())
    }
}

/// The templated pages and the API. Everything else is in `static/`.
pub fn router(directories: Directories) -> Router {
    let covers = Covers::new(directories.covers.clone());
    let edits = edits::Edits::new();
    let site =
        Arc::new(Site { directories, shelf: ArcSwapOption::empty(), covers, edits });
    let mut loader = Loader::default();
    loader.load(&site);
    tokio::spawn(keep_updated(site.clone(), loader));
    tokio::spawn(edits::keep_exits(site.clone()));

    let old_sitemap = |Path(file): Path<String>| async move {
        Redirect::permanent(&format!("/sitemap/{file}"))
    };
    Router::new()
        .merge(api::router())
        .route("/s", get(pages::search))
        .route("/b/{*path}", get(pages::book_or_cover))
        .route("/a/{*path}", get(pages::author_or_photo))
        .route("/series/{*path}", get(pages::series))
        .route("/n/{id}", get(pages::new_book))
        .route("/l/{*path}", get(pages::language))
        .route("/isbn/{isbn}", get(pages::isbn))
        .route("/random", get(pages::random))
        .layer(from_fn_with_state(site.clone(), prepare))
        .merge(edits::router())
        .route("/sitemap.xml", get(sitemap_index))
        .route("/sitemap/{file}", get(sitemap))
        .route("/books", get(|| async { Redirect::permanent("/") }))
        .route(
            "/books/sitemap.xml",
            get(|| async { Redirect::permanent("/sitemap.xml") }),
        )
        .route("/books/sitemap/{file}", get(old_sitemap))
        .layer(Extension(site))
}

/// Redirects to the one address of a page, answers known versions, and hands the request
/// the current data.
async fn prepare(
    State(site): State<Arc<Site>>,
    mut request: Request,
    next: Next,
) -> Response {
    let uri = request.uri();
    let wanted = address(uri.path(), uri.query().unwrap_or_default());
    if uri.path_and_query().is_none_or(|given| given.as_str() != wanted) {
        return cached(moved(wanted));
    }
    let Some(shelf) = site.shelf.load_full() else {
        let is_api = uri.path().starts_with("/api/");
        let message = "The catalogue is loading, try again in a minute.";
        return match is_api {
            true => api::Error::unavailable().into_response(),
            false => (StatusCode::SERVICE_UNAVAILABLE, message).into_response(),
        };
    };

    let is_api = uri.path().starts_with("/api/") || uri.path() == "/suggest";
    let version = format!("W/\"{:x}\"", shelf.version);
    let known = request.headers().get(header::IF_NONE_MATCH);
    let known = known.and_then(|known| known.to_str().ok()).unwrap_or_default();
    if known.split(',').any(|known| known.trim() == version) {
        let etag = [(header::ETAG, version)];
        return cached((StatusCode::NOT_MODIFIED, etag).into_response());
    }
    request.extensions_mut().insert(Loaded(shelf));
    let mut response = next.run(request).await;
    if response.headers().contains_key(header::CACHE_CONTROL) {
        return response;
    }
    if response.status() == StatusCode::OK {
        let version = HeaderValue::from_str(&version).expect("version is a header");
        response.headers_mut().insert(header::ETAG, version);
    }
    let status = response.status();
    if !status.is_success() && !status.is_redirection() {
        return response;
    }
    if is_api {
        let policy = HeaderValue::from_static(API_CACHE);
        response.headers_mut().insert(header::CACHE_CONTROL, policy);
        return response;
    }
    cached(response)
}

fn cached(mut response: Response) -> Response {
    let policy = HeaderValue::from_static(PAGE_CACHE);
    response.headers_mut().insert(header::CACHE_CONTROL, policy);
    response
}

/// The address of a page without leading zeros, trailing slashes and parameters it does
/// not know, so that every page has one entry in Cloudflare's cache.
fn address(path: &str, query: &str) -> String {
    let is_isbn = path.starts_with("/isbn/") || path.starts_with("/api/v1/isbn/");
    let path = path.trim_end_matches('/');
    let segments = path.split('/').map(|segment| {
        let is_number = segment.bytes().all(|byte| byte.is_ascii_digit());
        match segment.trim_start_matches('0') {
            "" if is_number && !segment.is_empty() => "0",
            number if is_number && !is_isbn => number,
            _ => segment,
        }
    });
    let path = segments.collect::<Vec<_>>().join("/");
    let known: &[&str] = match path.as_str() {
        "/s" => &["q", "p"],
        "/random" => &[],
        _ if path.starts_with("/b/") || path.starts_with("/isbn/") => &[],
        _ if path.starts_with("/api/") || path == "/suggest" => &[
            "q",
            "page",
            "cursor",
            "limit",
            "language",
            "ids",
            "isbns",
            "author",
            "tag",
            "year_from",
            "year_to",
            "cover",
            "sort",
        ],
        _ => &["p"],
    };
    let parameters = query.split('&').filter(|parameter| {
        let name = parameter.split('=').next().unwrap_or_default();
        known.contains(&name) && *parameter != "p=0"
    });
    let query = parameters.collect::<Vec<_>>().join("&");
    if query.is_empty() { path } else { format!("{path}?{query}") }
}

fn moved(target: String) -> Response {
    (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, target)]).into_response()
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, Html(NOT_FOUND)).into_response()
}

fn random_number() -> u64 {
    RandomState::new().hash_one(0)
}

async fn sitemap_index(Extension(site): Extension<Arc<Site>>) -> Response {
    xml(site.directories.data.join("sitemap.xml")).await
}

async fn sitemap(
    Extension(site): Extension<Arc<Site>>,
    Path(file): Path<String>,
) -> Response {
    if file.contains('/') || !file.ends_with(".xml") {
        return not_found();
    }
    xml(site.directories.data.join("sitemap").join(file)).await
}

async fn xml(file: PathBuf) -> Response {
    let Ok(content) = tokio::fs::read(file).await else { return not_found() };
    let headers = [
        (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
        (header::CACHE_CONTROL, SITEMAP_CACHE),
    ];
    (headers, content).into_response()
}

/// What is loaded, to notice changes.
#[derive(Default)]
struct Loader {
    catalogue: PathBuf,
    facts: [Option<SystemTime>; 2],
    translations: translations::Listing,
}

async fn keep_updated(site: Arc<Site>, mut loader: Loader) {
    loop {
        tokio::select! {
            () = sleep(CHECK_INTERVAL) => {}
            () = site.edits.added.notified() => {}
        }
        let site = site.clone();
        let task = spawn_blocking(move || {
            loader.load(&site);
            loader
        });
        match task.await {
            Ok(checked) => loader = checked,
            Err(error) => {
                eprintln!("cannot check the catalogue: {error}");
                loader = Loader::default();
            }
        }
    }
}

impl Loader {
    /// Loads what changed. Broken data keeps what is loaded.
    fn load(&mut self, site: &Site) {
        let directories = &site.directories;
        let loaded = site.shelf.load_full();
        let mut books = None;
        if let Some(newest) = newest_catalogue(&directories.catalogues)
            && newest != self.catalogue
        {
            books = logged(&newest, Books::open(&newest));
            self.catalogue = newest;
        }
        let file = directories.data.join("facts.jsonl");
        let added = directories.data.join(edits::FILE);
        let modified = [&file, &added]
            .map(|file| fs::metadata(file).and_then(|file| file.modified()).ok());
        let mut facts = None;
        if modified != self.facts {
            facts = logged(&file, with_edits(&file, &added));
            self.facts = modified;
        }
        let (facts, changes) = facts.unzip();
        let directory = directories.data.join("translations");
        let listing = translations::listing(&directory);
        let mut translations = None;
        if listing != self.translations {
            translations = Some(Translations::read(&directory, &listing));
            self.translations = listing;
        }
        if books.is_none() && facts.is_none() && translations.is_none() {
            return;
        }

        let Some(books) =
            books.map(Arc::new).or(loaded.as_ref().map(|old| old.library.books.clone()))
        else {
            *self = Loader::default();
            return;
        };
        let facts = facts.map(Arc::new).or(loaded.as_ref().map(|old| old.facts.clone()));
        let translations = translations.map(Arc::new);
        let changes = changes.map(Arc::new);
        let changes = changes.or(loaded.as_ref().map(|old| old.changes.clone()));
        let translations = translations.or(loaded.map(|old| old.translations.clone()));
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let library = Library {
            books,
            facts: facts.unwrap_or_default(),
            translations: translations.unwrap_or_default(),
        };
        let version = now.as_nanos() as u64;
        let shelf = Shelf::new(library, changes.unwrap_or_default(), version);
        site.shelf.store(Some(Arc::new(shelf)));
        eprintln!("serving {}", self.catalogue.display());
    }
}

/// What visitors changed, and the facts of the crawler with it.
fn with_edits(file: &path::Path, added: &path::Path) -> io::Result<(Facts, Changes)> {
    let changes = Changes::read(added);
    let mut facts = Facts::default();
    facts.extend(changes.facts(file)?.as_slice())?;
    Ok((facts, changes))
}

fn logged<T>(path: &path::Path, loaded: io::Result<T>) -> Option<T> {
    loaded.inspect_err(|error| eprintln!("cannot load {}: {error}", path.display())).ok()
}
