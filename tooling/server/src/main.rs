mod docs;
mod gate;
mod http;
mod images;
mod lab;
mod library;
mod pages;
mod release;
mod stores;
#[cfg(test)]
mod tests;
mod translated;
mod v1;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, Uri};
use axum::middleware::{from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use builder::libraries::is_open_library;
use http::{NO_STORE, with_cache};
use images::{Images, Outcome, Shape, author_url, book_sources};
use library::{Library, Member};
use sha2::{Digest, Sha256};
use std::path::{Path as FilePath, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::Semaphore;

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub mod assets {
    pub struct Asset {
        pub name: &'static str,
        pub content_type: &'static str,
        pub plain: &'static [u8],
        pub brotli: &'static [u8],
    }

    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

const REFRESH: Duration = Duration::from_secs(1800);
const LOCAL_REFRESH: Duration = Duration::from_secs(60);
const CONCURRENT_QUERIES: usize = 16;
const FOUND: &str = "public, max-age=31536000, immutable";
const MISSING: &str = "public, max-age=86400, s-maxage=604800";

pub struct App {
    library: RwLock<Option<Arc<Library>>>,
    images: Images,
    queries: Semaphore,
    lab: RwLock<Arc<lab::Lab>>,
    translated: RwLock<Arc<translated::Translated>>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn short_hash(text: &str) -> String {
    hex(&Sha256::digest(text)[..4])
}

impl App {
    pub fn new(library: Option<Library>, images: Images) -> App {
        App {
            library: RwLock::new(library.map(Arc::new)),
            images,
            queries: Semaphore::new(CONCURRENT_QUERIES),
            lab: RwLock::default(),
            translated: RwLock::default(),
        }
    }

    pub fn library(&self) -> Option<Arc<Library>> {
        self.library.read().expect("library").clone()
    }

    fn replace(&self, library: Library) {
        *self.library.write().expect("library") = Some(Arc::new(library));
    }

    pub fn lab(&self) -> Arc<lab::Lab> {
        self.lab.read().expect("lab").clone()
    }

    pub fn replace_lab(&self, lab: lab::Lab) {
        *self.lab.write().expect("lab") = Arc::new(lab);
    }

    pub fn translated(&self) -> Arc<translated::Translated> {
        self.translated.read().expect("translated").clone()
    }

    pub fn replace_translated(&self, translated: translated::Translated) {
        *self.translated.write().expect("translated") = Arc::new(translated);
    }

    pub fn etag(&self, uri: &Uri) -> Option<String> {
        let library = self.library()?;
        let (release, built) = (&library.release, &library.version);
        let path = uri.path_and_query().map_or("", |path| path.as_str());
        let (lab, translated) = (&self.lab().version, &self.translated().version);
        let build = assets::BUILD;
        let version = short_hash(&format!("{build}{release}{built}{lab}{translated}"));
        Some(format!("\"{version}{}\"", short_hash(path)))
    }
}

pub async fn blocking<T: Send + 'static>(
    app: &App,
    task: impl FnOnce(&Library) -> T + Send + 'static,
) -> Option<T> {
    let library = app.library()?;
    let _slot = app.queries.acquire().await.expect("query semaphore");
    tokio::task::spawn_blocking(move || task(&library)).await.ok()
}

fn number(text: &str) -> Option<u32> {
    let value: u32 = text.parse().ok()?;
    (value.to_string() == text).then_some(value)
}

fn width(file: &str, shape: Shape) -> Option<u32> {
    let width = number(file.strip_suffix(".avif")?)?;
    shape.widths().contains(&width).then_some(width)
}

async fn image(app: &App, sources: &[Vec<String>], shape: Shape, width: u32) -> Response {
    match app.images.get(sources, shape, width).await {
        Outcome::Found(bytes) => {
            let headers = [(axum::http::header::CONTENT_TYPE, "image/avif")];
            with_cache((headers, bytes).into_response(), FOUND)
        }
        Outcome::Missing => with_cache(StatusCode::NOT_FOUND.into_response(), MISSING),
        Outcome::Unavailable => {
            with_cache(StatusCode::SERVICE_UNAVAILABLE.into_response(), NO_STORE)
        }
    }
}

fn invalid() -> Response {
    with_cache(StatusCode::NOT_FOUND.into_response(), NO_STORE)
}

async fn book_image(
    State(app): State<Arc<App>>,
    Path((work, code, file)): Path<(String, String, String)>,
) -> Response {
    let (Some(work), Some(width)) = (number(&work), width(&file, Shape::Book)) else {
        return invalid();
    };
    let found = blocking(&app, move |library| {
        let language = library.language(&code)?;
        let member = Member { language, work };
        Some(book_sources(&library.book(member)?, &library.isbns(member)))
    });
    match found.await {
        None => with_cache(StatusCode::SERVICE_UNAVAILABLE.into_response(), NO_STORE),
        Some(None) => with_cache(StatusCode::NOT_FOUND.into_response(), MISSING),
        Some(Some(sources)) => image(&app, &sources, Shape::Book, width).await,
    }
}

async fn author_file(
    State(app): State<Arc<App>>,
    Path((author, file)): Path<(String, String)>,
    query: Query<pages::Params>,
) -> Response {
    if !file.ends_with(".avif") {
        return pages::author(State(app), Path(vec![author, file]), query).await;
    }
    let (Some(author), Some(width)) = (number(&author), width(&file, Shape::Author))
    else {
        return invalid();
    };
    if author == 0 || !is_open_library(author) {
        return invalid();
    }
    image(&app, &[vec![author_url(author)]], Shape::Author, width).await
}

async fn health(State(app): State<Arc<App>>) -> Response {
    let response = match app.library() {
        Some(library) => library.release.clone().into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    with_cache(response, NO_STORE)
}

async fn missing(uri: Uri) -> Response {
    if uri.path().starts_with("/api/") {
        return v1::fallback().await.into_response();
    }
    pages::not_found()
}

async fn old_sitemap(Path(file): Path<String>) -> Redirect {
    Redirect::permanent(&format!("/sitemap/{file}"))
}

pub fn router(app: Arc<App>) -> Router {
    let content = Router::new()
        .route("/", get(pages::home))
        .route("/books", get(|| async { Redirect::permanent("/") }))
        .route("/sitemap.xml", get(pages::sitemaps))
        .route("/sitemap/{file}", get(pages::sitemap))
        .route(
            "/books/sitemap.xml",
            get(|| async { Redirect::permanent("/sitemap.xml") }),
        )
        .route("/books/sitemap/{file}", get(old_sitemap))
        .route("/api", get(pages::api))
        .route("/lost-books", get(pages::lost_books))
        .route("/s", get(pages::search))
        .route("/b/{work}", get(pages::book))
        .route("/b/{work}/{language}", get(pages::book))
        .route("/b/{work}/{language}/{file}", get(book_image))
        .route("/a/{author}", get(pages::author))
        .route("/a/{author}/{file}", get(author_file))
        .route("/series/{id}", get(pages::series))
        .route("/series/{id}/{language}", get(pages::series))
        .route("/l/{language}", get(pages::catalogue))
        .route("/isbn/{isbn}", get(pages::isbn))
        .route("/random", get(pages::random))
        .route("/suggest", get(v1::suggest))
        .route("/api/v1/search", get(v1::search))
        .route("/api/v1/suggest", get(v1::suggest))
        .route("/api/v1/works", get(v1::works))
        .route("/api/v1/works/{id}", get(v1::work))
        .route("/api/v1/similar/{id}", get(v1::similar))
        .route("/api/v1/recommend", get(v1::recommend))
        .route("/api/v1/random", get(v1::random))
        .route("/api/v1/authors", get(v1::authors))
        .route("/api/v1/authors/{id}", get(v1::author))
        .route("/api/v1/authors/{id}/works", get(v1::author_works))
        .route("/api/v1/series", get(v1::series_search))
        .route("/api/v1/series/{id}", get(v1::series))
        .route("/api/v1/isbn", get(v1::isbns))
        .route("/api/v1/isbn/{isbn}", get(v1::isbn))
        .route("/api/v1/isbn/{isbn}/check", get(v1::isbn_check))
        .route("/api/v1/languages", get(v1::languages))
        .route("/api/v1/tags", get(v1::tags))
        .route("/api/v1/catalogue/{language}", get(v1::catalogue))
        .fallback(missing)
        .layer(from_fn_with_state(app.clone(), http::cached))
        .layer(from_fn(http::canonical));
    let open = Router::new()
        .route("/health", get(health))
        .route("/s/{name}", get(http::asset))
        .route("/robots.txt", get(http::robots))
        .route("/docs", get(docs::page))
        .route("/openapi.json", get(docs::spec));
    content.merge(open).with_state(app).merge(gate::routes()).layer(from_fn(http::harden))
}

async fn open(path: PathBuf) -> Result<Library, String> {
    let opened = tokio::task::spawn_blocking(move || Library::open(&path)).await;
    opened.map_err(|error| error.to_string())?
}

async fn refresh(app: &App, data: &FilePath) -> Result<(), String> {
    let client = release::client()?;
    let library = app.library();
    let current = library.as_ref().map(|library| library.release.as_str());
    let web = library.as_ref().is_some_and(|library| !library.version.is_empty());
    let Some(published) = release::newer(&client, current, web).await? else {
        return Ok(());
    };
    let (installed, next) = (data.join("catalogue"), data.join("next"));
    release::mirror(&client, &published, &installed, &next).await?;
    app.replace(open(next.clone()).await?);
    let _ = tokio::fs::remove_dir_all(&installed).await;
    tokio::fs::rename(&next, &installed).await.map_err(|error| error.to_string())?;
    eprintln!("serving catalogue {}", published.release);
    Ok(())
}

async fn serve_installed(app: &App, data: &FilePath) {
    let installed = data.join("catalogue");
    let usable = ["manifest.json", library::WEB];
    if !usable.iter().any(|name| installed.join(name).exists()) {
        return;
    }
    match open(installed).await {
        Ok(library) => {
            eprintln!("serving installed catalogue {}", library.release);
            app.replace(library);
        }
        Err(error) => eprintln!("installed catalogue unusable: {error}"),
    }
}

async fn keep_current(app: Arc<App>, data: PathBuf) {
    serve_installed(&app, &data).await;
    loop {
        if let Err(error) = refresh(&app, &data).await {
            eprintln!("release check failed: {error}");
        }
        tokio::time::sleep(REFRESH).await;
    }
}

async fn keep_local(app: Arc<App>, data: PathBuf, path: PathBuf) {
    let mut loaded = None;
    loop {
        let modified = std::fs::metadata(&path).and_then(|meta| meta.modified()).ok();
        if modified.is_some() && modified != loaded {
            loaded = modified;
            match open(path.clone()).await {
                Ok(library) => {
                    eprintln!("serving {} {}", path.display(), library.release);
                    app.replace(library);
                }
                Err(error) => eprintln!("website database unusable: {error}"),
            }
        }
        if app.library().is_none() {
            serve_installed(&app, &data).await;
        }
        tokio::time::sleep(LOCAL_REFRESH).await;
    }
}

fn variable<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default)
}

async fn shutdown() {
    let kind = tokio::signal::unix::SignalKind::terminate();
    let mut terminate = tokio::signal::unix::signal(kind).expect("signal handler");
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[tokio::main]
async fn main() {
    let data = PathBuf::from(variable("SHELF_DATA", "data".to_string()));
    let app = Arc::new(App::new(None, Images::new(data.join("images"))));
    #[cfg(feature = "campaign")]
    if std::env::var_os("LAB_DB").is_some() {
        tokio::spawn(shelf_campaign::campaign());
    }
    if let Some(path) = lab::path(&data) {
        tokio::spawn(lab::keep_current(app.clone(), path));
    }
    if let Some(path) = translated::path(&data) {
        let queue = translated::queue_path();
        tokio::spawn(translated::keep_current(app.clone(), path, queue));
    }
    match std::env::var("SHELF_WEB").ok().filter(|path| !path.is_empty()) {
        Some(path) => tokio::spawn(keep_local(app.clone(), data, PathBuf::from(path))),
        None => tokio::spawn(keep_current(app.clone(), data)),
    };
    let router = router(app);
    if let Ok(address) = std::env::var("SHELF_LISTEN") {
        let listener = tokio::net::TcpListener::bind(&address).await.expect("bind");
        eprintln!("listening on http://{address}");
        let serving = axum::serve(listener, router).with_graceful_shutdown(shutdown());
        return serving.await.expect("serve");
    }
    let socket = listenfd::ListenFd::from_env()
        .take_unix_listener(0)
        .expect("socket")
        .expect("systemd socket on fd 3");
    socket.set_nonblocking(true).expect("nonblocking socket");
    let listener = tokio::net::UnixListener::from_std(socket).expect("unix listener");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await
        .expect("serve");
}
