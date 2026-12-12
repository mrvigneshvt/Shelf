use crate::images::{Images, key};
use crate::library::{Library, Member, WEB, isbn_key, shortened};
use crate::pages::local_title;
use crate::translated::Translated;
use crate::{App, assets, router};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use builder::dumps::Authors;
use builder::reader::isbn_of;
use builder::release::{Published, Series, merged_manifest, write_manifest};
use builder::segment::{self, Meta, Popularity, Work};
use builder::sidecar::{self, EXTRAS, Edition, Extras, Person};
use builder::works::Works;
use builder::{LANGUAGES, translations, web};
use http_body_util::BodyExt;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use tower::ServiceExt;

const RELEASE: &str = "2026-11-05";
const STONE_ISBN: &str = "9780747532699";
const GERMAN_STONE: u32 = 2_000_010;
const GERMAN_PRISONER: u32 = 2_000_011;
const SWEDISH_LATER: u32 = 2_000_020;
const ROWLING_TWIN: u32 = 103;
const COVER_URL: &str = "https://covers.openlibrary.org/b/id/300-L.jpg";
const GERMAN_COVER_KEY: u32 = 355_155_167;
const ENGLISH_BIO: &str = "British author of the Harry Potter books.";
const GERMAN_BIO: &str = "Britische Autorin, die die Bücher über Harry Potter schrieb.";

static SCRATCH: AtomicU32 = AtomicU32::new(0);

fn scratch(name: &str) -> PathBuf {
    let number = SCRATCH.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir()
        .join(format!("shelf-server-{}-{number}-{name}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn work<'a>(id: u32, title: &'a str, authors: &'a [u32], tags: &'a [u8]) -> Work<'a> {
    Work {
        id,
        title,
        subtitle: "",
        alternate: "",
        authors,
        year: 0,
        cover: 0,
        tags,
        themes: &[],
        series: None,
        description: "",
        translated: false,
        isbns: &[],
        library_cover: None,
    }
}

fn popularity(id: u32, score: f32) -> Popularity {
    Popularity { id, score, readers: 0, ratings: 0, mean_rating: 0.0, editions: 1 }
}

fn rated(id: u32, score: f32) -> Popularity {
    let found = popularity(id, score);
    Popularity {
        readers: 12_345,
        ratings: 1_500,
        mean_rating: 4.47,
        editions: 34,
        ..found
    }
}

fn tag(slug: &str) -> u8 {
    builder::tags::tag(slug)
}

fn extras(work: u32, publisher: &str) -> Extras {
    Extras {
        work,
        descriptions: vec![("fr".to_string(), "Un garçon apprend la magie.".to_string())],
        identifiers: ["ol:OL82563W", "wikidata:Q43361", "pg:1342"]
            .map(String::from)
            .to_vec(),
        titles: [
            ("ja", "ハリー・ポッターと賢者の石"),
            ("de", "harry potter und der stein der weisen"),
            ("fr", "Harry Potter à l'école des sorciers"),
            ("fr", "Harry Potter and the Philosopher's Stone"),
            ("it", "Harry Potter and the Philosopher's Stone"),
        ]
        .map(|(code, title)| (code.to_string(), title.to_string()))
        .to_vec(),
        translators: vec!["Klaus Fritz".to_string()],
        original_title: "Harry Potter and the Philosopher's Stone".to_string(),
        editions: vec![Edition {
            year: 1997,
            publisher: publisher.to_string(),
            isbn: STONE_ISBN.to_string(),
            format: 1,
            identifier: String::new(),
            cover: 300,
            language: "en".to_string(),
            price: "GBP 10.99".to_string(),
        }],
        contributors: vec![("illustrator".to_string(), "Mary GrandPré".to_string())],
    }
}

struct Language<'a> {
    code: &'a str,
    works: Vec<Work<'a>>,
    ranks: Vec<Popularity>,
    aliases: Vec<(u32, u32)>,
    extras: Vec<Extras>,
}

fn write_language(
    directory: &Path,
    language: &Language,
    authors: &Authors,
) -> Vec<Published> {
    let index = LANGUAGES.iter().position(|&code| code == language.code).unwrap();
    let meta = Meta { language: index, pack: "core", month: RELEASE, base: RELEASE };
    let core = segment::segment(&meta, &language.works, &[], authors);
    let ranks = segment::ranks(
        index,
        RELEASE,
        &language.works,
        &language.ranks,
        authors,
        &language.aliases,
    );
    let code = language.code;
    let extras = sidecar::extras_file(RELEASE, code, &language.extras);
    let files = [
        (format!("{code}-core-{RELEASE}.bin"), core),
        (format!("{code}-ranks-{RELEASE}.bin"), ranks),
        (format!("extras-{code}.bin"), extras),
    ];
    for (name, bytes) in &files {
        std::fs::write(directory.join(name), bytes).unwrap();
    }
    let published = |pack: &str, file: &str| Published {
        language: index,
        pack: pack.to_string(),
        month: RELEASE.to_string(),
        file: file.to_string(),
    };
    vec![published("core", &files[0].0), published("ranks", &files[1].0)]
}

fn write_release(directory: &Path) {
    let mut authors = Authors::default();
    authors.add(100, "J. K. Rowling");
    authors.add(101, "Frank Herbert");
    authors.add(102, "Isaac Asimov");
    authors.add(ROWLING_TWIN, "J. K. Rowling");
    let potter = Series { name: "Harry Potter".to_string(), members: vec![10, 11] };
    let german_potter = Series {
        name: "Harry-Potter-Reihe".to_string(),
        members: vec![11, GERMAN_STONE, GERMAN_PRISONER],
    };
    let swedish_potter =
        Series { name: "Harry Potter".to_string(), members: vec![10, SWEDISH_LATER] };
    let fantasy = [tag("fiction"), tag("fantasy"), tag("childrens")];
    let space = [tag("fiction"), tag("science-fiction")];
    let mut stone =
        work(10, "Harry Potter and the Philosopher's Stone", &[100], &fantasy);
    stone.year = 1997;
    stone.cover = 300;
    stone.description = "A boy learns he is a wizard.";
    stone.series = Some((&potter, 1));
    let isbns = [isbn_key(STONE_ISBN).unwrap()];
    stone.isbns = &isbns;
    let mut chamber =
        work(11, "Harry Potter and the Chamber of Secrets", &[100], &fantasy);
    chamber.series = Some((&potter, 2));
    let english_prisoner_title = "Harry Potter and the Prisoner of Azkaban";
    let english_prisoner =
        work(GERMAN_PRISONER, english_prisoner_title, &[100], &fantasy);
    let mut dune = work(12, "Dune", &[101], &space);
    dune.year = 1965;
    dune.cover = 301;
    let foundation = work(13, "Foundation", &[102], &space);
    let mut german =
        work(GERMAN_STONE, "Harry Potter und der Stein der Weisen", &[100], &fantasy);
    german.description = "Ein Junge erfährt, dass er ein Zauberer ist.";
    german.library_cover = Some((1, GERMAN_COVER_KEY));
    german.series = Some((&german_potter, 1));
    let prisoner_title = "Harry Potter und der Gefangene von Askaban";
    let mut prisoner = work(GERMAN_PRISONER, prisoner_title, &[ROWLING_TWIN], &fantasy);
    prisoner.series = Some((&german_potter, 3));
    let mut german_chamber =
        work(11, "Harry Potter und die Kammer des Schreckens", &[100], &fantasy);
    german_chamber.series = Some((&german_potter, 2));
    let mut swedish_stone = work(10, "Harry Potter och de vises sten", &[100], &fantasy);
    swedish_stone.series = Some((&swedish_potter, 1));
    let mut swedish_later = work(SWEDISH_LATER, "Nästa serie, del ett", &[100], &fantasy);
    swedish_later.series = Some((&swedish_potter, 5));
    let english = Language {
        code: "en",
        ranks: vec![
            rated(10, 900.0),
            popularity(11, 500.0),
            popularity(12, 800.0),
            popularity(13, 300.0),
        ],
        works: vec![stone, chamber, dune, foundation, english_prisoner],
        aliases: vec![(9, 12)],
        extras: vec![extras(10, "Bloomsbury")],
    };
    let german = Language {
        code: "de",
        ranks: vec![popularity(GERMAN_STONE, 400.0), popularity(GERMAN_PRISONER, 200.0)],
        works: vec![german_chamber, german, prisoner],
        aliases: Vec::new(),
        extras: vec![extras(GERMAN_STONE, "Carlsen")],
    };
    let sand = Series { name: "Sandvärlden".to_string(), members: vec![12, 13] };
    let mut swedish_dune = work(12, "Dune", &[101], &space);
    swedish_dune.series = Some((&sand, 1));
    let mut swedish_foundation = work(13, "Stiftelsen", &[102], &space);
    swedish_foundation.series = Some((&sand, 2));
    let swedish = Language {
        code: "sv",
        ranks: vec![
            popularity(10, 100.0),
            popularity(12, 20.0),
            popularity(13, 10.0),
            popularity(SWEDISH_LATER, 50.0),
        ],
        works: vec![swedish_stone, swedish_dune, swedish_foundation, swedish_later],
        aliases: Vec::new(),
        extras: Vec::new(),
    };
    let none = directory.join("none");
    for language in [&english, &german, &swedish] {
        let published = write_language(directory, language, &authors);
        let index = builder::language_index(language.code);
        write_manifest(&none, directory, index, true, &published);
    }
    let manifest = merged_manifest(directory, &["en", "de", "sv"]);
    std::fs::write(directory.join("manifest.json"), manifest).unwrap();
    let merged = |kind: &str| -> Vec<PathBuf> {
        ["en", "de", "sv"]
            .iter()
            .map(|code| directory.join(format!("{kind}-{code}.bin")))
            .collect()
    };
    let extras = sidecar::merge(EXTRAS, &merged("extras")).unwrap();
    std::fs::write(directory.join("extras.bin"), extras).unwrap();
    let rowling = Person {
        number: 100,
        bio: ENGLISH_BIO.to_string(),
        names: vec!["Joanne Rowling".to_string()],
        identifiers: vec!["viaf:116796842".to_string()],
        ..Person::default()
    };
    let people = sidecar::people_file(RELEASE, "en", &[rowling]);
    std::fs::write(directory.join("people.bin"), people).unwrap();
    let works = Works {
        languages: ["en", "de", "sv"].map(str::to_string).to_vec(),
        works: vec![
            (10, vec![(0, 10), (1, GERMAN_STONE), (2, 10)]),
            (11, vec![(0, 11), (1, 11)]),
        ],
        aliases: vec![(5, 10)],
        authors: vec![(ROWLING_TWIN, 100)],
    };
    std::fs::write(directory.join("works.bin"), works.encode()).unwrap();
}

fn release() -> &'static Path {
    static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let directory = scratch("release");
        write_release(&directory);
        directory
    })
}

fn app_with(library: Option<Library>, images: &Path) -> Router {
    let app = App::new(library, Images::new(images.to_path_buf()));
    router(Arc::new(app))
}

/// The website database of the fixture release, with a German bio for Rowling.
fn database() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        let directory = scratch("web");
        let bios = BTreeMap::from([(100, GERMAN_BIO.to_string())]);
        std::fs::write(directory.join("bios-de.bin"), translations::file(&bios)).unwrap();
        web::build(release(), &directory.join(WEB), &directory).unwrap();
        directory.join(WEB)
    })
}

fn release_app() -> Router {
    app_with(Some(Library::open(release()).expect("fixture")), &scratch("images"))
}

fn app() -> Router {
    app_with(Some(Library::open(database()).expect("fixture")), &scratch("images"))
}

async fn send(app: &Router, request: Request<Body>) -> Response<Body> {
    app.clone().oneshot(request).await.expect("response")
}

async fn text_of(response: Response<Body>) -> String {
    let bytes = response.into_body().collect().await.expect("body").to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).expect("request")
}

fn header_of(response: &Response<Body>, name: header::HeaderName) -> &str {
    response.headers().get(name).and_then(|value| value.to_str().ok()).unwrap_or_default()
}

async fn page(app: &Router, uri: &str) -> String {
    let response = send(app, get(uri)).await;
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    text_of(response).await
}

async fn json(app: &Router, uri: &str) -> serde_json::Value {
    let response = send(app, get(uri)).await;
    assert_eq!(header_of(&response, header::CONTENT_TYPE), "application/json", "{uri}");
    serde_json::from_str(&text_of(response).await).expect("json")
}

async fn redirect(app: &Router, uri: &str) -> (StatusCode, String) {
    let response = send(app, get(uri)).await;
    (response.status(), header_of(&response, header::LOCATION).to_string())
}

#[test]
fn isbns_become_segment_keys() {
    assert_eq!(isbn_key("978-0-7475-3269-9"), isbn_key("0747532699"));
    assert_eq!(isbn_of(isbn_key(STONE_ISBN).unwrap()), STONE_ISBN);
    assert!(isbn_key("9780747532698").is_none() && isbn_key("074753269X").is_none());
    assert!(isbn_key("1984").is_none() && isbn_key("dune").is_none());
    assert!(isbn_key("9791032305690").is_some());
}

#[tokio::test]
async fn long_queries_are_cut_before_searching() {
    let long = "ü harry ".repeat(500);
    assert_eq!(shortened(&long).chars().count(), 200);
    assert_eq!(shortened("dune"), "dune");
    let app = app();
    let uri = format!("/s?q={}", "dune+".repeat(2000));
    assert_eq!(send(&app, get(&uri)).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_api_is_open_and_old_tokens_are_ignored() {
    let app = app();
    for open in ["/", "/b/10", "/a/100/en", "/health", "/robots.txt", assets::THEME] {
        assert_eq!(send(&app, get(open)).await.status(), StatusCode::OK, "{open}");
    }
    assert_eq!(send(&app, get("/api/v1/search?q=dune")).await.status(), StatusCode::OK);
    let challenge = send(&app, get("/api/pow")).await;
    assert_eq!(header_of(&challenge, header::CACHE_CONTROL), "no-store");
    let challenge: serde_json::Value =
        serde_json::from_str(&text_of(challenge).await).unwrap();
    assert_eq!((challenge["d"].clone(), challenge["k"].clone()), (0.into(), 1.into()));
    assert_eq!(challenge["c"].as_str().unwrap().len(), 48);
    let answer = Request::post("/api/pow").body(Body::from(r#"{"c":"00","n":[1]}"#));
    let issued = send(&app, answer.unwrap()).await;
    assert_eq!(issued.status(), StatusCode::OK);
    assert_eq!(header_of(&issued, header::CACHE_CONTROL), "no-store");
    let issued: serde_json::Value = serde_json::from_str(&text_of(issued).await).unwrap();
    let token = issued["t"].as_str().unwrap();
    for authorization in [format!("Bearer {token}"), "Bearer forged".to_string()] {
        let request = Request::get("/api/v1/languages")
            .header(header::AUTHORIZATION, authorization)
            .header("x-tor-gate", "passed")
            .body(Body::empty())
            .unwrap();
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(header::WWW_AUTHENTICATE).is_none());
    }
}

#[tokio::test]
async fn shared_responses_allow_any_origin() {
    let app = app();
    for shared in ["/api/v1/languages", "/api/v1/works/999", "/openapi.json"] {
        let response = send(&app, get(shared)).await;
        assert_eq!(header_of(&response, header::ACCESS_CONTROL_ALLOW_ORIGIN), "*");
        let exposed = header_of(&response, header::ACCESS_CONTROL_EXPOSE_HEADERS);
        assert!(exposed.contains("ETag"), "{shared}");
    }
    let image = send(&app, get("/b/13/en/160.avif")).await;
    assert_eq!(header_of(&image, header::ACCESS_CONTROL_ALLOW_ORIGIN), "*");
    let page = send(&app, get("/b/10")).await;
    assert!(page.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
}

#[tokio::test]
async fn browsers_get_suggestions_without_a_token() {
    let app = app();
    let response = send(&app, get("/suggest?q=dun")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let suggested: serde_json::Value =
        serde_json::from_str(&text_of(response).await).expect("json");
    assert_eq!(suggested["suggestions"][0]["label"], "Dune");
    let request = Request::post("/api/turnstile").body(Body::from("token"));
    let removed = send(&app, request.unwrap()).await;
    assert!(!removed.status().is_success());
    assert!(removed.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn docs_serve_swagger_and_the_openapi_spec() {
    let app = app();
    let page = text_of(send(&app, get("/docs")).await).await;
    assert!(page.contains("swagger-ui-bundle.js") && page.contains(assets::SCRIPT));
    assert_eq!(page.matches("integrity=sha384-").count(), 2);
    assert_eq!(page.matches("crossorigin=anonymous").count(), 2);
    let spec = send(&app, get("/openapi.json")).await;
    assert_eq!(header_of(&spec, header::CONTENT_TYPE), "application/json");
    let spec: serde_json::Value = serde_json::from_str(&text_of(spec).await).unwrap();
    let paths = spec["paths"].as_object().expect("paths");
    assert!(paths.contains_key("/api/pow") && spec.get("security").is_none());
    for route in paths.keys().filter(|route| route.starts_with("/api/v1/")) {
        let uri = route
            .replace("authors/{id}", "authors/100")
            .replace("{id}", "10")
            .replace("{isbn}", STONE_ISBN)
            .replace("{language}", "en");
        let uri = format!("{uri}?ids=10&isbns={STONE_ISBN}");
        let response = send(&app, get(&uri)).await;
        assert_eq!(response.status(), StatusCode::OK, "{route}");
    }
}

#[tokio::test]
async fn responses_carry_the_cache_table() {
    let app = app();
    let book = send(&app, get("/b/10")).await;
    assert_eq!(
        header_of(&book, header::CACHE_CONTROL),
        "public, max-age=3600, s-maxage=604800, stale-while-revalidate=604800, stale-if-error=2592000"
    );
    assert!(book.headers().get(header::SET_COOKIE).is_none());
    let etag = header_of(&book, header::ETAG).to_string();
    assert!(etag.starts_with('"'));
    let conditional = Request::get("/b/10")
        .header(header::IF_NONE_MATCH, format!("W/{etag}"))
        .body(Body::empty())
        .unwrap();
    let unchanged = send(&app, conditional).await;
    assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(header_of(&unchanged, header::ETAG), etag);
    let other = send(&app, get("/b/12")).await;
    assert_ne!(header_of(&other, header::ETAG), etag);
    let home = send(&app, get("/")).await;
    assert_eq!(
        header_of(&home, header::CACHE_CONTROL),
        "public, max-age=600, s-maxage=86400, stale-while-revalidate=86400, stale-if-error=604800"
    );
    assert!(home.headers().get(header::ETAG).is_none());
    let random = send(&app, get("/random")).await;
    assert_eq!(random.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_of(&random, header::CACHE_CONTROL), "no-store");
    for missing in ["/b/999", "/nowhere", "/api/v1/works/999"] {
        let response = send(&app, get(missing)).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(header_of(&response, header::CACHE_CONTROL), "no-store", "{missing}");
    }
    for probe in ["/.env", "/wp-login.php", "/s/missing.js"] {
        let response = send(&app, get(probe)).await;
        assert_eq!(header_of(&response, header::CACHE_CONTROL), "no-store", "{probe}");
    }
    let api = send(&app, get("/api/v1/works/10")).await;
    assert_eq!(api.status(), StatusCode::OK);
    assert_eq!(
        header_of(&api, header::CACHE_CONTROL),
        "public, max-age=3600, s-maxage=604800, stale-while-revalidate=604800, stale-if-error=2592000"
    );
    let random = send(&app, get("/api/v1/random")).await;
    assert_eq!(random.status(), StatusCode::OK);
    assert_eq!(header_of(&random, header::CACHE_CONTROL), "no-store");
    assert!(random.headers().get(header::ETAG).is_none());
    let challenge = send(&app, get("/api/pow")).await;
    assert_eq!(header_of(&challenge, header::CACHE_CONTROL), "no-store");
    let robots = send(&app, get("/robots.txt")).await;
    assert!(header_of(&robots, header::CACHE_CONTROL).starts_with("public"));
    let robots = text_of(robots).await;
    assert!(robots.contains("User-agent: *\nContent-Signal: search=yes, ai-train=no\n"));
    assert!(robots.contains("User-agent: AhrefsBot\nDisallow: /\n\n"));
    assert!(!robots.contains("Googlebot"));
    let health = send(&app, get("/health")).await;
    assert_eq!(header_of(&health, header::CACHE_CONTROL), "no-store");
    let headers = book.headers();
    assert!(
        headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("'none'")
    );
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
}

#[tokio::test]
async fn variants_redirect_to_one_url() {
    let app = app();
    for (from, to) in [
        ("/b/010", "/b/10"),
        ("/a/0100?p=1", "/a/100?p=1"),
        ("/api/v1/works/012", "/api/v1/works/12"),
        ("/b/10?utm=x", "/b/10"),
        ("/s?q=dune&x=1&p=1", "/s?q=dune&p=1"),
        ("/b/10?", "/b/10"),
        ("/b/010/en/160.avif?w=1", "/b/10/en/160.avif"),
        ("//?x=1", "/"),
        ("///b/10", "/b/10"),
        ("/b/10/en/", "/b/10/en"),
        ("/b/10/en?p=3&language=de", "/b/10/en"),
        ("/?p=2", "/"),
        ("/a/100/en?p=0", "/a/100/en"),
    ] {
        let response = send(&app, get(from)).await;
        assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY, "{from}");
        assert_eq!(header_of(&response, header::LOCATION), to);
        assert_eq!(
            header_of(&response, header::CACHE_CONTROL),
            "public, max-age=3600, s-maxage=604800, stale-while-revalidate=604800, stale-if-error=2592000"
        );
    }
    let isbn = redirect(&app, "/isbn/0747532699").await;
    assert_eq!(isbn, (StatusCode::SEE_OTHER, "/b/10/en".to_string()));
    for (from, to) in [
        ("/b/5", "/b/10"),
        ("/b/5/de", "/b/10/de"),
        (&format!("/b/{GERMAN_STONE}"), "/b/10"),
        ("/b/9", "/b/12"),
        ("/series/5", "/series/10"),
        ("/b/10/fr", "/b/10"),
        ("/b/10/xx", "/b/10"),
        ("/series/12", "/series/12/sv"),
        ("/series/12/en", "/series/12/sv"),
        ("/series/10/fr", "/series/10"),
        ("/a/101/de", "/a/101/en"),
        ("/a/100/en?p=9", "/a/100/en"),
        ("/series/10/en?p=9", "/series/10/en"),
        ("/l/en?p=9", "/l/en"),
        ("/api/v1/works/5?language=de", "/api/v1/works/10?language=de"),
        ("/api/v1/similar/9", "/api/v1/similar/12"),
    ] {
        let (status, location) = redirect(&app, from).await;
        assert_eq!(
            (status, location.as_str()),
            (StatusCode::MOVED_PERMANENTLY, to),
            "{from}"
        );
    }
    for (from, to) in
        [("/isbn/0747532699", "/b/10/en"), ("/s?q=978-0-7475-3269-9", "/b/10/en")]
    {
        let (status, location) = redirect(&app, from).await;
        assert_eq!((status, location.as_str()), (StatusCode::SEE_OTHER, to), "{from}");
    }
}

#[tokio::test]
async fn pages_render_the_catalogue() {
    let app = app();
    let books = redirect(&app, "/books").await;
    assert_eq!(books, (StatusCode::PERMANENT_REDIRECT, "/".to_string()));
    for (from, to) in [
        ("/books/sitemap.xml", "/sitemap.xml"),
        ("/books/sitemap/en-0.xml", "/sitemap/en-0.xml"),
    ] {
        assert_eq!(
            redirect(&app, from).await,
            (StatusCode::PERMANENT_REDIRECT, to.to_string())
        );
    }
    assert!(
        page(&app, "/robots.txt").await.contains("Sitemap: https://shlf.bid/sitemap.xml")
    );
    let home = page(&app, "/").await;
    assert!(home.contains("href=https://dl.shlf.bid/latest/shelf.apk>Download APK</a>"));
    assert!(home.contains("<link rel=canonical href=https://shlf.bid/>"));
    assert!(home.contains("\"MobileApplication\"") && home.contains(assets::APP_SCAN));
    assert!(
        home.contains("\"FAQPage\"") && home.contains("<summary>Do I need internet?")
    );
    assert!(
        home.contains(&format!("og:image content=https://shlf.bid{}", assets::THUMBNAIL))
    );
    let description =
        home.split("name=description content=\"").nth(1).unwrap_or_default();
    assert!(description.find('"').is_some_and(|end| end <= 160), "{description}");
    assert!(
        home.contains("<a href=/l/en lang=en title=\"English\"><b>English</b> <small>")
    );
    assert!(home.contains("title=\"German\"><b>Deutsch</b> <small>"));
    assert!(home.contains("languages") && home.contains("Popular today"));
    assert!(home.contains("Recent books") && home.contains("id=light"));
    assert!(
        home.contains("<a class=brand href=/>Shelf</a>") && home.contains(assets::THEME)
    );
    assert!(home.contains("<footer>") && home.contains("href=/random"));
    assert!(home.contains("9 books") && home.contains("/b/10/en/160.avif"));
    let results = page(&app, "/s?q=dune").await;
    assert!(
        results.contains("<a href=/b/12/en>Dune</a>")
            && results.contains("Frank Herbert")
    );
    let herbert = page(&app, "/s?q=herbert").await;
    assert!(herbert.contains("<a href=/a/101>Frank Herbert</a>"));
    assert!(page(&app, "/s?q=zzzzqx").await.contains("No results."));
    let stone = page(&app, "/b/10").await;
    assert!(stone.contains("<h1>Harry Potter and the Philosopher&#39;s Stone</h1>"));
    assert!(stone.contains("<img src=/b/10/en/320.avif"));
    assert!(stone.contains("rel=icon href=/b/10/en/160.avif"));
    assert!(stone.contains("A boy learns he is a wizard.") && stone.contains("Fantasy"));
    assert!(stone.contains("<a href=/a/100/en>J. K. Rowling</a>"));
    let stats = "★ 4.5 from 1,500 ratings · 12,345 readers · 34 editions";
    assert!(stone.contains(&format!("<p class=stats>{stats}</p>")));
    let german =
        "<b><a href=/b/10/de>German</a></b>: harry potter und der stein der weisen";
    let french = "<b>French</b>: Harry Potter à l&#39;école des sorciers<br>Un garçon";
    assert!(stone.contains(german) && stone.contains(french));
    assert!(!stone.contains("Weisen / ") && !stone.contains("Also titled"));
    let titled = "<p><b><a href=/b/10/sv>Swedish</a></b>: Harry Potter och de vises sten · \
                  <b>Japanese</b>: ハリー・ポッターと賢者の石 · <b>Italian</b>: \
                  Harry Potter and the Philosopher&#39;s Stone</p>";
    assert!(stone.contains(titled));
    assert!(
        stone.contains("Un garçon apprend la magie.") && stone.contains("Klaus Fritz")
    );
    assert!(stone.contains("https://openlibrary.org/works/OL82563W"));
    assert!(stone.contains("https://www.wikidata.org/wiki/Q43361"));
    assert!(stone.contains("<a href=/series/10/en>Harry Potter</a> <small>3 books"));
    assert!(stone.contains("Prisoner of Azkaban") && stone.contains("Harry Potter #1"));
    let english_prisoner = page(&app, &format!("/b/{GERMAN_PRISONER}/en")).await;
    assert!(english_prisoner.contains("<a href=/series/10/en>Harry Potter</a>"));
    assert!(!english_prisoner.contains("Harry-Potter-Reihe"));
    let series_shelf = stone.split("More by").next().unwrap();
    assert!(!series_shelf.contains("Nästa serie"));
    assert!(stone.contains("<dt>Illustrated by<dd>Mary GrandPré"));
    assert!(stone.contains("Chamber of Secrets") && stone.contains("More by"));
    assert!(stone.contains("Bloomsbury") && stone.contains(STONE_ISBN));
    let german = page(&app, "/b/10/de").await;
    assert!(german.contains("<h1>Harry Potter und der Stein der Weisen</h1>"));
    assert!(german.contains("Carlsen") && german.contains("Ein Junge erfährt"));
    let german_cover = format!("/b/{GERMAN_STONE}/de/320.avif");
    assert!(german.contains(&german_cover));
    assert!(german.contains("<a href=/a/100/de>J. K. Rowling</a>"));
    assert!(german.contains("Kammer des Schreckens") && !german.contains("Bloomsbury"));
    assert!(german.contains("<a href=/series/10/de>Harry-Potter-Reihe</a>"));
    assert!(german.contains("Romane") && !german.contains(">Fiction<"));
    let german_rowling = page(&app, "/a/100/de").await;
    assert!(german_rowling.contains("Harry Potter und der Stein der Weisen"));
    assert!(!german_rowling.contains("Philosopher"));
    let swedish = page(&app, "/a/100/sv").await;
    assert!(swedish.find("Nästa serie").unwrap() < swedish.find("Chamber").unwrap());
    let (status, location) = redirect(&app, &format!("/a/{ROWLING_TWIN}/de")).await;
    assert_eq!((status, location.as_str()), (StatusCode::MOVED_PERMANENTLY, "/a/100/de"));
    let missing = send(&app, get("/a/100/xx")).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let dune = page(&app, "/b/12").await;
    assert!(!dune.contains("Sandvärlden"));
    assert!(page(&app, "/b/12/sv").await.contains("Sandvärlden</a>"));
    assert!(dune.contains("You might also like") && dune.contains("<a href=/b/13/en"));
    for missing in ["/b/999/fr", "/a/999", "/series/999", "/l/fr", "/isbn/9780000000002"]
    {
        let response = send(&app, get(missing)).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{missing}");
        assert!(text_of(response).await.contains("Not found."));
    }
    let rowling = page(&app, "/a/100/en").await;
    assert!(rowling.contains("<h1>J. K. Rowling</h1>") && rowling.contains("4 books"));
    assert!(rowling.contains("<img src=/a/100/192.avif") && rowling.contains("OL100A"));
    assert!(
        rowling.contains("British author") && rowling.contains("Also: Joanne Rowling")
    );
    assert!(rowling.contains("https://viaf.org/viaf/116796842"));
    assert!(rowling.contains(
        "Chamber of Secrets</a><br><small>J. K. Rowling · English · Harry Potter #2"
    ));
    let twin = send(&app, get(&format!("/a/{ROWLING_TWIN}"))).await;
    assert_eq!(twin.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(header_of(&twin, header::LOCATION), "/a/100");
    for (bare, language) in [("/a/100", "/a/100/en"), ("/series/10", "/series/10/en")] {
        let found = redirect(&app, bare).await;
        assert_eq!(found, (StatusCode::MOVED_PERMANENTLY, language.to_string()));
    }
    let series = page(&app, "/series/10/en").await;
    assert!(
        series.contains("<h1>Harry Potter</h1>") && series.contains("Chamber of Secrets")
    );
    let english = page(&app, "/l/en").await;
    assert!(
        english.contains("<h1>English</h1>")
            && english.contains("5 books in English, most read first")
    );
    assert!(
        english.contains("<ol class=ranked style=\"counter-reset:rank 0\">")
            && english.contains("★ 4.5")
    );
    let first = english.find("Philosopher").unwrap();
    assert!(first < english.find("Dune").unwrap() && english.contains("Foundation"));
}

#[tokio::test]
async fn pages_carry_search_engine_metadata() {
    let app = app();
    let stone = page(&app, "/b/10").await;
    assert!(
        stone.contains("<title>Harry Potter and the Philosopher&#39;s Stone by J. K.")
    );
    assert!(stone.contains("<link rel=canonical href=\"https://shlf.bid/b/10/en\">"));
    let data = stone.split("application/ld+json>").nth(1).unwrap();
    let data: serde_json::Value =
        serde_json::from_str(data.split("</script>").next().unwrap()).unwrap();
    assert_eq!(
        (data["@type"].as_str(), data["isbn"].as_str()),
        (Some("Book"), Some(STONE_ISBN))
    );
    assert_eq!(data["isPartOf"]["url"], "https://shlf.bid/series/10/en");
    assert_eq!(data["author"][0]["url"], "https://shlf.bid/a/100/en");
    assert!(stone.contains("content=\"Free ebook: Harry Potter and the Philosopher"));
    assert!(stone.contains("1997 · English · Harry Potter #1 · Fiction, Fantasy"));
    assert!(stone.contains("hreflang=de href=\"https://shlf.bid/b/10/de\""));
    assert!(stone.contains("alt=\"Cover of Harry Potter and the Philosopher"));
    assert!(
        stone.contains("\"BreadcrumbList\"")
            && stone.contains("\"item\":\"https://shlf.bid/l/en\"")
    );
    assert!(stone.contains("by J. K. Rowling · Free ebook – Shelf</title>"));
    assert!(stone.contains("content=\"Free ebook: Harry Potter and the Philosopher"));
    assert!(
        stone.contains("<a href=\"https://www.gutenberg.org/ebooks/1342\">Read the free")
    );
    assert!(stone.contains("<a href=/>Shelf book app for Android</a>"));
    let rowling = page(&app, "/a/100/en").await;
    assert!(rowling.contains("\"@type\":\"Person\""));
    assert!(rowling.contains("<title>J. K. Rowling Books in Order: all 4 books – Shelf"));
    assert!(rowling.contains("<link rel=canonical href=\"https://shlf.bid/a/100/en\">"));
    assert!(rowling.contains("\"url\":\"https://shlf.bid/a/100/en\""));
    assert!(
        rowling.contains("<h2>Series</h2><ul><li><a href=/series/10/en>Harry Potter</a>")
    );
    let herbert = page(&app, "/a/101/en").await;
    assert!(herbert.contains("<title>Frank Herbert Books in Order: all 1 book – Shelf"));
    assert!(rowling.contains("hreflang=de href=\"https://shlf.bid/a/100/de\""));
    let order = rowling.split("in order of publication</h2>").nth(1).unwrap();
    assert!(order.find("Philosopher").unwrap() < order.find("Chamber").unwrap());
    let harry = page(&app, "/series/10/en").await;
    let title = "<title>Harry Potter in Order: 3 books by J. K. Rowling – Shelf";
    assert!(harry.contains(title));
    let summary = "content=\"Harry Potter: 3 books in reading order by J. K. Rowling: \
        Harry Potter and the Philosopher&#39;s Stone, Harry Potter and the Chamber";
    assert!(harry.contains(summary));
    let plain = page(&app, "/series/10/en").await;
    assert!(
        plain.contains("<link rel=canonical href=\"https://shlf.bid/series/10/en\">")
    );
    assert!(harry.contains("hreflang=de href=\"https://shlf.bid/series/10/de\""));
    assert!(page(&app, "/s?q=dune").await.contains("content=noindex"));
    let index = page(&app, "/sitemap.xml").await;
    assert!(index.contains("<loc>https://shlf.bid/sitemap/de-0.xml</loc>"));
    let english = page(&app, "/sitemap/en-0.xml").await;
    for link in ["/l/en", "/b/10/en", "/b/12/en", "/a/100/en", "/series/10/en"] {
        let entry = format!("<loc>https://shlf.bid{link}</loc>");
        assert_eq!(english.matches(&entry).count(), 1, "{link}");
    }
    let position = |link: &str| english.find(&format!("{link}</loc>")).unwrap();
    assert!(position("/b/10/en") < position("/b/12/en"));
    assert!(position("/b/12/en") < position("/b/11/en"));
    let cover = "<loc>https://shlf.bid/b/10/en</loc><image:image>\
        <image:loc>https://shlf.bid/b/10/en/320.avif</image:loc></image:image>";
    assert!(english.contains(cover));
    assert!(english.contains("<image:loc>https://shlf.bid/a/100/192.avif</image:loc>"));
    let missing = send(&app, get("/sitemap/xx-0.xml")).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    for missing in ["/sitemap/en-1.xml", "/sitemap/en.xml"] {
        let response = send(&app, get(missing)).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{missing}");
    }
    let api = text_of(send(&app, get("/api")).await).await;
    assert!(api.contains("<h1>Free Book API</h1>") && api.contains("\"WebAPI\""));
    assert!(api.contains("/api/v1/isbn/{isbn}") && api.contains("href=/docs"));
}

#[tokio::test]
async fn lost_books_page_renders_and_home_links_to_it() {
    let app = app();
    let lost = page(&app, "/lost-books").await;
    assert!(lost.contains("<h1>How books get lost</h1>") && lost.contains("\"Article\""));
    assert!(lost.contains("href=https://shlf.bid/lost-books"));
    assert!(lost.contains(assets::BERLIN_BOOK_BURNING));
    let image = send(&app, get(assets::BERLIN_BOOK_BURNING)).await;
    assert_eq!(image.headers()[header::CONTENT_TYPE], "image/webp");
    assert!(page(&app, "/").await.contains("<a href=/lost-books>"));
    let index = page(&app, "/sitemap.xml").await;
    assert!(index.contains("<loc>https://shlf.bid/sitemap/pages.xml</loc>"));
    let pages = page(&app, "/sitemap/pages.xml").await;
    assert!(pages.contains("<loc>https://shlf.bid/lost-books</loc>"));
    assert!(pages.contains("<loc>https://shlf.bid/</loc>"));
}

#[tokio::test]
async fn json_api_answers_every_route() {
    let app = app();
    let found = json(&app, "/api/v1/search?q=harry&limit=1").await;
    assert_eq!(found["results"][0]["id"], 10);
    assert_eq!(found["results"][0]["authors"][0]["name"], "J. K. Rowling");
    assert_eq!(found["more"], true);
    let invalid = json(&app, "/api/v1/search?q=dune&page=0").await;
    assert_eq!(invalid["error"]["code"], "invalid_parameter");
    let stone = json(&app, "/api/v1/works/10").await;
    assert_eq!(stone["language"], "en");
    assert_eq!(stone["series"]["name"], "Harry Potter");
    assert_eq!(stone["series"]["position"], 1);
    assert_eq!(stone["languages"][1]["language"], "de");
    assert_eq!(stone["editions"][0]["publisher"], "Bloomsbury");
    assert_eq!(stone["editions"][0]["cover"], 300);
    assert_eq!(stone["editions"][0]["language"], "en");
    assert_eq!(stone["editions"][0]["price"], "GBP 10.99");
    assert_eq!(stone["description"]["text"], "A boy learns he is a wizard.");
    assert_eq!(stone["cover"], "/b/10/en/320.avif");
    assert!(stone["tags"].as_array().unwrap().iter().any(|tag| tag["slug"] == "fantasy"));
    let german = json(&app, "/api/v1/works/10?language=de").await;
    assert_eq!(german["title"], "Harry Potter und der Stein der Weisen");
    let bad = json(&app, "/api/v1/works/10?language=xx").await;
    assert_eq!(bad["error"]["code"], "invalid_parameter");
    assert_eq!(
        json(&app, "/api/v1/works/abc").await["error"]["code"],
        "invalid_parameter"
    );
    assert_eq!(json(&app, "/api/v1/works/999").await["error"]["code"], "not_found");
    let dune = json(&app, "/api/v1/works/12").await;
    assert!(dune["series"].is_null() && dune["editions"].as_array().unwrap().is_empty());
    let dune = dune.as_object().unwrap();
    assert!(!dune.contains_key("series") && !dune.contains_key("original_title"));
    let rowling = json(&app, "/api/v1/authors/100").await;
    assert_eq!(rowling["name"], "J. K. Rowling");
    assert_eq!(
        rowling["works"],
        serde_json::json!([10, 11, GERMAN_PRISONER, SWEDISH_LATER])
    );
    assert_eq!(rowling["bio"], "British author of the Harry Potter books.");
    let series = json(&app, "/api/v1/series/10").await;
    assert_eq!(series["works"][1]["work"], 11);
    assert_eq!(series["works"][2]["position"], 3);
    assert_eq!(json(&app, "/api/v1/series/12").await["name"], "Sandvärlden");
    assert_eq!(json(&app, "/api/v1/series/999").await["error"]["code"], "not_found");
    let isbn = json(&app, "/api/v1/isbn/978-0-7475-3269-9").await;
    assert_eq!(
        (isbn["work"].clone(), isbn["isbn"].clone()),
        (10.into(), STONE_ISBN.into())
    );
    let zero_led = json(&app, "/api/v1/isbn/0747532699").await;
    assert_eq!(zero_led["isbn"], STONE_ISBN);
    assert_eq!(
        json(&app, "/api/v1/isbn/abc").await["error"]["code"],
        "invalid_parameter"
    );
    let suggested = json(&app, "/api/v1/suggest?q=dun").await;
    assert_eq!(suggested["suggestions"][0]["label"], "Dune");
    assert_eq!(suggested["suggestions"][0]["language"], "en");
    let author = json(&app, "/api/v1/suggest?q=herbert").await;
    assert_eq!(author["suggestions"][0]["kind"], "author");
    let similar = json(&app, "/api/v1/similar/12").await;
    assert_eq!(similar["results"][0]["title"], "Foundation");
    let languages = json(&app, "/api/v1/languages").await;
    assert_eq!(languages["languages"][0]["code"], "en");
    assert_eq!(languages["languages"][0]["works"], 5);
    let catalogue = json(&app, "/api/v1/catalogue/en?limit=2").await;
    assert_eq!(catalogue["results"][0]["id"], 10);
    assert_eq!(
        (catalogue["total"].clone(), catalogue["more"].clone()),
        (5.into(), true.into())
    );
    let unknown = json(&app, "/api/v1/catalogue/xx").await;
    assert_eq!(unknown["error"]["code"], "invalid_parameter");
    assert_eq!(json(&app, "/api/v1/catalogue/fr").await["error"]["code"], "not_found");
    assert_eq!(json(&app, "/api/v1/nowhere").await["error"]["code"], "not_found");
}

fn cache(images: &Path, url: &str, width: u32) {
    let directory = images.join(&key(url)[..2]);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(format!("{}.{width}.avif", key(url))), b"avif")
        .unwrap();
}

#[tokio::test]
async fn images_keep_their_own_cache_rules() {
    let images = scratch("images");
    cache(&images, COVER_URL, 160);
    let app = app_with(Some(Library::open(release()).unwrap()), &images);
    let found = send(&app, get("/b/10/en/160.avif")).await;
    assert_eq!(found.status(), StatusCode::OK);
    assert_eq!(header_of(&found, header::CONTENT_TYPE), "image/avif");
    assert_eq!(
        header_of(&found, header::CACHE_CONTROL),
        "public, max-age=31536000, immutable"
    );
    assert!(found.headers().get(header::ETAG).is_none());
    for path in ["/b/10/xx/160.avif", "/b/404/en/160.avif"] {
        let missing = send(&app, get(path)).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(
            header_of(&missing, header::CACHE_CONTROL),
            "public, max-age=86400, s-maxage=604800"
        );
    }
    for path in [
        "/b/10/en/321.avif",
        "/b/10/en/160.webp",
        "/a/0/96.avif",
        "/a/1000000000/96.avif",
        "/a/7/320.avif",
    ] {
        let response = send(&app, get(path)).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(header_of(&response, header::CACHE_CONTROL), "no-store", "{path}");
    }
}

#[tokio::test]
async fn covers_follow_aliases_and_library_sources() {
    let images = scratch("images");
    cache(&images, "https://covers.openlibrary.org/b/id/301-L.jpg", 320);
    let german = format!(
        "https://portal.dnb.de/opac/mvb/cover?isbn={}",
        isbn_of(GERMAN_COVER_KEY)
    );
    cache(&images, &german, 640);
    let app = app_with(Some(Library::open(release()).unwrap()), &images);
    for path in ["/b/9/en/320.avif".to_string(), format!("/b/{GERMAN_STONE}/de/640.avif")]
    {
        let response = send(&app, get(&path)).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn nothing_is_cached_before_a_catalogue_loads() {
    let app = app_with(None, &scratch("images"));
    for path in ["/", "/b/10", "/api/v1/works/10", "/b/10/en/160.avif"] {
        let response = send(&app, get(path)).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(header_of(&response, header::CACHE_CONTROL), "no-store", "{path}");
    }
    let health = send(&app, get("/health")).await;
    assert_eq!(health.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn health_and_assets_need_no_token() {
    let app = app();
    assert_eq!(text_of(send(&app, get("/health")).await).await, RELEASE);
    for asset in [assets::THEME, assets::SCRIPT, assets::FAVICON] {
        let request = Request::get(asset).header(header::ACCEPT_ENCODING, "gzip, br");
        let response = send(&app, request.body(Body::empty()).unwrap()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(header_of(&response, header::CONTENT_ENCODING), "br");
        assert!(header_of(&response, header::CACHE_CONTROL).contains("immutable"));
    }
    let plain = send(&app, get(assets::THEME)).await;
    assert!(plain.headers().get(header::CONTENT_ENCODING).is_none());
    assert_eq!(send(&app, get("/s/missing.css")).await.status(), StatusCode::NOT_FOUND);
}

const SUGGEST_HARNESS: &str = "const source = require('fs').readFileSync(0, 'utf8');
const node = (tagName) => ({
  tagName, children: [],
  append(...items) { this.children.push(...items); },
  appendChild(item) { this.children.push(item); return item; },
  replaceChildren(...items) { this.children = items; },
});
const form = node('form');
const input = { value: 'du', form };
globalThis.self = globalThis;
globalThis.document = {
  currentScript: { src: '/s/script.js' }, images: [], createElement: node,
  querySelector: (selector) => (selector === '[name=q]' ? input : null),
};
globalThis.addEventListener = () => {};
globalThis.setTimeout = (callback) => callback();
const suggestions = [
  { kind: 'work', id: 7, language: 'en', label: 'Dune', detail: 'Frank Herbert' },
  { kind: 'author', id: 101, label: 'Frank Herbert', detail: 'Author' },
];
const response = { status: 200, ok: true, json: async () => ({ suggestions }) };
globalThis.fetch = async () => response;
(0, eval)(source);
input.oninput();
setImmediate(() => {
  const links = form.children[0].children;
  console.log(links.map((link) => link.href + ' ' + link.textContent + ' '
    + link.children[0].textContent).join('|'));
});";

#[test]
fn served_script_shows_suggestions() {
    use std::io::Write;
    let name = assets::SCRIPT.trim_start_matches("/s/");
    let script = assets::ASSETS.iter().find(|asset| asset.name == name).expect("script");
    let mut command = std::process::Command::new("node");
    command.args(["-e", SUGGEST_HARNESS]);
    command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
    let Ok(mut child) = command.stderr(std::process::Stdio::piped()).spawn() else {
        eprintln!("node missing, skipped");
        return;
    };
    child.stdin.take().expect("stdin").write_all(script.plain).expect("write");
    let output = child.wait_with_output().expect("node");
    let printed = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    let expected = "/b/7/en Dune Frank Herbert|/a/101 Frank Herbert Author";
    assert_eq!(printed.trim(), expected, "{errors}");
}

#[tokio::test]
#[ignore = "needs a real release directory in SHELF_RELEASE"]
async fn real_release_pages() {
    let directory = PathBuf::from(std::env::var("SHELF_RELEASE").expect("SHELF_RELEASE"));
    let started = std::time::Instant::now();
    let library = Library::open(&directory).expect("open release");
    eprintln!("loaded {} in {:?}", library.release, started.elapsed());
    let app = app_with(Some(library), &scratch("images"));
    let paths =
        std::env::var("SHELF_PATHS").unwrap_or_else(|_| "/ /s?q=dune".to_string());
    for path in paths.split_whitespace() {
        let started = std::time::Instant::now();
        let response = send(&app, get(path)).await;
        let status = response.status();
        let body = text_of(response).await;
        eprintln!("{path}: {status} {:?} {} bytes", started.elapsed(), body.len());
    }
}

#[tokio::test]
async fn website_database_answers_like_the_release() {
    let (release, database) = (release_app(), app());
    let uris = [
        "/",
        "/sitemap.xml",
        "/sitemap/en-0.xml",
        "/s?q=harry+potter",
        "/s?q=9780747532699",
        "/b/10",
        "/b/10/de",
        "/b/5",
        "/b/2000010/de",
        "/a/100",
        "/a/100/sv",
        "/a/101/sv",
        "/a/103",
        "/series/10",
        "/series/10/de",
        "/l/de?p=1",
        "/isbn/9780747532699",
        "/api/v1/search?q=dune",
        "/api/v1/suggest?q=har",
        "/api/v1/works/10?language=de",
        "/api/v1/similar/12",
        "/api/v1/authors/100",
        "/api/v1/authors/100/works",
        "/api/v1/series/10",
        "/api/v1/isbn/9780747532699",
        "/api/v1/languages",
        "/api/v1/tags?language=sv",
        "/api/v1/catalogue/de",
    ];
    for uri in uris {
        let ours = send(&database, get(uri)).await;
        let theirs = send(&release, get(uri)).await;
        assert_eq!(ours.status(), theirs.status(), "{uri}");
        let moved =
            |response: &Response<Body>| header_of(response, header::LOCATION).to_string();
        assert_eq!(moved(&ours), moved(&theirs), "{uri}");
        assert_eq!(text_of(ours).await, text_of(theirs).await, "{uri}");
    }
}

#[tokio::test]
async fn author_bios_show_translated_in_the_page_language() {
    let app = app();
    let german = page(&app, "/a/100/de").await;
    assert!(german.contains(GERMAN_BIO) && german.contains("Translated biography."));
    let english = page(&app, "/a/100/en").await;
    assert!(english.contains(ENGLISH_BIO) && !english.contains("Translated biography."));
    let swedish = page(&app, "/a/100/sv").await;
    assert!(swedish.contains(ENGLISH_BIO) && !swedish.contains("Translated biography."));
    let german = json(&app, "/api/v1/authors/100?language=de").await;
    assert_eq!(
        (&german["bio"], &german["translated"]),
        (&GERMAN_BIO.into(), &true.into())
    );
    let english = json(&app, "/api/v1/authors/100").await;
    assert_eq!(english["bio"], ENGLISH_BIO);
    assert_eq!(english["translated"], serde_json::Value::Null);
    let release = page(&release_app(), "/a/100/de").await;
    assert!(release.contains(ENGLISH_BIO) && !release.contains("Translated biography."));
}

#[test]
fn mirrored_directories_open_their_website_database() {
    let mirrored = Library::open(database().parent().unwrap()).unwrap();
    assert_eq!(mirrored.release, RELEASE);
    assert_eq!(mirrored.version.len(), 64);
    assert!(Library::open(release()).unwrap().version.is_empty());
}

#[tokio::test]
async fn etags_change_with_the_website_database() {
    let etag = |app: Router| async move {
        let response = send(&app, get("/b/10")).await;
        header_of(&response, header::ETAG).to_string()
    };
    assert_eq!(etag(app()).await, etag(app()).await);
    assert_ne!(etag(app()).await, etag(release_app()).await);
}

fn ids(found: &serde_json::Value) -> Vec<u64> {
    let results = found["results"].as_array().expect("results");
    results.iter().map(|result| result["id"].as_u64().unwrap()).collect()
}

#[tokio::test]
async fn search_and_lists_take_filters() {
    let app = app();
    let german = json(&app, "/api/v1/search?q=harry&language=de").await;
    assert!(german["results"].as_array().unwrap().iter().all(|r| r["language"] == "de"));
    assert_eq!(german["results"][0]["title"], "Harry Potter und der Stein der Weisen");
    assert_eq!(ids(&json(&app, "/api/v1/search?q=harry&cover=true").await), [10]);
    let dated = json(&app, "/api/v1/search?q=harry&year_from=1990&year_to=2000").await;
    assert_eq!(ids(&dated), [10]);
    assert_eq!(ids(&json(&app, "/api/v1/search?q=dune&tag=science-fiction").await), [12]);
    assert!(
        ids(&json(&app, "/api/v1/search?q=harry&tag=science-fiction").await).is_empty()
    );
    assert!(ids(&json(&app, "/api/v1/search?q=harry&author=101").await).is_empty());
    assert_eq!(ids(&json(&app, "/api/v1/search?q=&tag=science-fiction").await), [12, 13]);
    assert_eq!(
        ids(&json(&app, "/api/v1/search?tag=science-fiction&language=en").await),
        [12, 13]
    );
    for invalid in ["cover=maybe", "author=x", "year_from=old", "language=xx"] {
        let found = json(&app, &format!("/api/v1/search?q=harry&{invalid}")).await;
        assert_eq!(found["error"]["code"], "invalid_parameter", "{invalid}");
    }
    let tagged = json(&app, "/api/v1/catalogue/en?tag=science-fiction").await;
    assert_eq!(ids(&tagged), [12, 13]);
    assert_eq!(ids(&json(&app, "/api/v1/catalogue/en?cover=true").await), [10, 12]);
    let paged = json(&app, "/api/v1/catalogue/en?limit=2&page=2").await;
    assert_eq!((ids(&paged), paged["more"].clone()), (vec![11, 13], true.into()));
}

#[tokio::test]
async fn works_carry_links_covers_and_reading_order() {
    let app = app();
    let stone = json(&app, "/api/v1/works/10").await;
    assert_eq!(stone["url"], "https://shlf.bid/b/10/en");
    assert_eq!(stone["covers"]["640"], "https://shlf.bid/b/10/en/640.avif");
    assert_eq!(stone["languages"][1]["url"], "https://shlf.bid/b/10/de");
    assert_eq!(
        (stone["series"]["next"].clone(), stone["series"]["previous"].is_null()),
        (11.into(), true)
    );
    assert_eq!(stone["stats"]["readers"], 12_345);
    assert_eq!(json(&app, "/api/v1/works/11").await["series"]["previous"], 10);
    assert!(json(&app, "/api/v1/works/12").await.get("covers").is_some());
    assert!(json(&app, "/api/v1/works/13").await.get("covers").is_none());
    let batch = json(&app, "/api/v1/works?ids=10,5,999,12&language=de").await;
    assert_eq!(ids(&batch), [10, 10, 12]);
    assert_eq!(batch["results"][0]["language"], "de");
    assert_eq!(batch["missing"], serde_json::json!([999]));
    for invalid in ["/api/v1/works", "/api/v1/works?ids=1,x"] {
        assert_eq!(json(&app, invalid).await["error"]["code"], "invalid_parameter");
    }
    let many = (1..=51).map(|id| id.to_string()).collect::<Vec<_>>().join(",");
    let too_many = json(&app, &format!("/api/v1/works?ids={many}")).await;
    assert_eq!(too_many["error"]["code"], "invalid_parameter");
}

#[tokio::test]
async fn recommendations_and_random_books_follow_their_seeds() {
    let app = app();
    let similar = json(&app, "/api/v1/recommend?ids=12").await;
    assert_eq!(similar["results"][0]["title"], "Foundation");
    let mixed = ids(&json(&app, "/api/v1/recommend?ids=10,12").await);
    assert!(!mixed.contains(&10) && !mixed.contains(&12));
    let seeds = (1..=11).map(|id| id.to_string()).collect::<Vec<_>>().join(",");
    let too_many = json(&app, &format!("/api/v1/recommend?ids={seeds}")).await;
    assert_eq!(too_many["error"]["code"], "invalid_parameter");
    for _ in 0..5 {
        let picked = json(&app, "/api/v1/random?language=en&tag=science-fiction").await;
        assert!([12, 13].contains(&picked["id"].as_u64().unwrap()));
    }
    let none = json(&app, "/api/v1/random?tag=no-such-tag").await;
    assert_eq!(none["error"]["code"], "not_found");
}

#[tokio::test]
async fn authors_and_series_can_be_searched_and_listed() {
    let app = app();
    let herbert = json(&app, "/api/v1/authors?q=herbert").await;
    assert_eq!(herbert["results"][0]["id"], 101);
    assert_eq!(herbert["results"][0]["works"], 1);
    assert_eq!(herbert["results"][0]["url"], "https://shlf.bid/a/101");
    let rowling = json(&app, "/api/v1/authors/100").await;
    assert_eq!(rowling["url"], "https://shlf.bid/a/100");
    let titled = json(&app, "/api/v1/authors/100/works?sort=title").await;
    assert_eq!(titled["total"], 4);
    assert_eq!(titled["results"][0]["title"], "Harry Potter and the Chamber of Secrets");
    let dated = json(&app, "/api/v1/authors/100/works?sort=year&limit=1").await;
    assert_eq!((ids(&dated), dated["more"].clone()), (vec![10], true.into()));
    let invalid = json(&app, "/api/v1/authors/100/works?sort=size").await;
    assert_eq!(invalid["error"]["code"], "invalid_parameter");
    let missing = json(&app, "/api/v1/authors/999/works").await;
    assert_eq!(missing["error"]["code"], "not_found");
    let found = json(&app, "/api/v1/series?q=harry").await;
    assert_eq!(found["results"][0]["name"], "Harry Potter");
    assert_eq!(found["results"][0]["id"], 10);
    let series = json(&app, "/api/v1/series/10").await;
    assert_eq!(series["works"][0]["title"], "Harry Potter and the Philosopher's Stone");
    assert_eq!(series["url"], "https://shlf.bid/series/10/en");
    let german = json(&app, "/api/v1/series/10?language=de").await;
    assert_eq!(german["name"], "Harry-Potter-Reihe");
}

#[tokio::test]
async fn isbns_are_checked_converted_and_looked_up_in_batches() {
    let app = app();
    let stone = json(&app, &format!("/api/v1/isbn/{STONE_ISBN}")).await;
    assert_eq!(stone["isbn10"], "0747532699");
    assert_eq!(stone["book"]["title"], "Harry Potter and the Philosopher's Stone");
    let checked = json(&app, "/api/v1/isbn/0-306-40615-2/check").await;
    assert_eq!(checked["valid"], true);
    assert_eq!(checked["isbn13"], "9780306406157");
    assert_eq!(checked["isbn10"], "0306406152");
    let x = json(&app, "/api/v1/isbn/080442957X/check").await;
    assert_eq!(x["isbn10"], "080442957X");
    let wrong = json(&app, "/api/v1/isbn/9780306406158/check").await;
    assert_eq!((wrong["valid"].clone(), wrong.get("isbn13")), (false.into(), None));
    let batch = json(&app, "/api/v1/isbn?isbns=0747532699,9780306406157,abc").await;
    assert_eq!(batch["results"][0]["work"], 10);
    assert_eq!(batch["missing"], serde_json::json!(["9780306406157"]));
    assert_eq!(batch["invalid"], serde_json::json!(["abc"]));
}

#[tokio::test]
async fn tags_list_each_catalogue() {
    let app = app();
    let tags = json(&app, "/api/v1/tags?language=en").await;
    assert_eq!(tags["tags"][0]["slug"], "fiction");
    assert_eq!(tags["tags"][0]["works"], 5);
    let all = tags["tags"].as_array().unwrap();
    assert!(all.iter().any(|tag| tag["slug"] == "fantasy" && tag["works"] == 3));
    assert_eq!(json(&app, "/api/v1/tags").await["language"], "en");
    assert_eq!(
        json(&app, "/api/v1/tags?language=xx").await["error"]["code"],
        "invalid_parameter"
    );
    assert_eq!(
        json(&app, "/api/v1/tags?language=fr").await["error"]["code"],
        "not_found"
    );
}

fn lab_line(
    kind: &str,
    id: u32,
    field: &str,
    value: &str,
    extra: serde_json::Value,
) -> String {
    let mut line = serde_json::json!({
        "kind": kind, "id": id.to_string(), "field": field, "value": value,
        "confirmed": true, "sources": ["https://en.example.org/wiki/Stone"],
    });
    line.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
    line.to_string()
}

fn lab_file(lines: &[String]) -> PathBuf {
    let path = scratch("lab").join("extended.jsonl");
    std::fs::write(&path, lines.join("\n")).unwrap();
    path
}

fn lab_fixture() -> Vec<String> {
    let none = serde_json::Value::Null;
    vec![
        "not json".to_string(),
        "{\"kind\":\"work\"}".to_string(),
        lab_line("shelf", 10, "theme", "magic", none.clone()),
        lab_line("work", 10, "unknown_field", "x", none.clone()),
        lab_line(
            "work",
            10,
            "related_work",
            "Harry Potter and the Chamber of Secrets",
            serde_json::json!({"detail": "sequel"}),
        ),
        lab_line(
            "work",
            12,
            "summary",
            "Spice and sand.",
            serde_json::json!({"language": "en"}),
        ),
        lab_line("work", 12, "theme", "coming-of-age", none.clone()),
        lab_line("work", 12, "main_character", "<script>alert(1)</script>", none.clone()),
        lab_line("work", 12, "setting_place", "Arrakis", none.clone()),
        lab_line("work", 12, "audience", "adult", none.clone()),
        lab_line("work", 12, "page_count", "412", none.clone()),
        lab_line("work", 12, "original_language", "en", none.clone()),
        lab_line(
            "work",
            12,
            "series",
            "Dune Chronicles",
            serde_json::json!({"detail": "1"}),
        ),
        lab_line(
            "work",
            12,
            "award",
            "Hugo Award",
            serde_json::json!({"detail": "won", "year": 1966,
                "sources": ["javascript:alert(1)", "https://www.hugo.example/1966"]}),
        ),
        lab_line("work", 12, "comparable_work", "Foundation", none.clone()),
        lab_line(
            "work",
            12,
            "translator",
            "Hans Schmid",
            serde_json::json!({"detail": "de"}),
        ),
        lab_line(
            "work",
            12,
            "link",
            "https://www.goodreads.com/work/best_book/1",
            serde_json::json!({"detail": "Goodreads"}),
        ),
        lab_line(
            "work",
            12,
            "title_translation",
            "Der Wüstenplanet",
            serde_json::json!({"detail": "de", "year": 1967}),
        ),
        lab_line("author", 100, "born", "1965-07-31", serde_json::json!({"year": 1965})),
        lab_line("author", 100, "birthplace", "Yate", none.clone()),
        lab_line("author", 100, "pseudonym", "Robert Galbraith", none.clone()),
        lab_line("author", 100, "occupation", "Novelist", none.clone()),
        lab_line(
            "author",
            100,
            "award",
            "Hugo Award",
            serde_json::json!({"detail": "won", "year": 2003}),
        ),
        lab_line(
            "author",
            100,
            "award",
            "Hugo Award",
            serde_json::json!({"detail": "won", "year": 2001}),
        ),
        lab_line(
            "author",
            100,
            "award",
            "Hugo Award",
            serde_json::json!({"detail": "nominated", "year": 2000}),
        ),
        lab_line(
            "author",
            100,
            "award",
            "Book Prize: Stone",
            serde_json::json!({"detail": "won"}),
        ),
        lab_line(
            "author",
            100,
            "missing_work",
            "The Kane Crhonicles: Survival Guide",
            none.clone(),
        ),
        lab_line("author", 100, "occupation", "Literary Critic/ Historian", none.clone()),
        lab_line("author", 100, "occupation", "Story-writer", none.clone()),
        lab_line("author", 100, "influence", "Frank Herbert", none.clone()),
        lab_line(
            "author",
            100,
            "bio",
            "Britische Autorin.",
            serde_json::json!({"language": "de"}),
        ),
        lab_line(
            "author",
            100,
            "link",
            "https://www.isfdb.org/cgi-bin/ea.cgi?1",
            serde_json::json!({"detail": "ISFDB"}),
        ),
        lab_line(
            "author",
            100,
            "missing_work",
            "The Ickabog",
            serde_json::json!({"year": 2020}),
        ),
        lab_line(
            "author",
            101,
            "bio",
            "American science fiction author.",
            serde_json::json!({"language": "en"}),
        ),
    ]
}

fn app_with_lab(lines: &[String]) -> (Router, Arc<App>) {
    let library = Library::open(release()).expect("fixture");
    let app = Arc::new(App::new(Some(library), Images::new(scratch("images"))));
    app.replace_lab(crate::lab::load(&lab_file(lines)).unwrap());
    (router(app.clone()), app)
}

#[test]
fn lab_lines_are_parsed_and_junk_is_skipped() {
    let path = lab_file(&lab_fixture());
    let lab = crate::lab::load(&path).unwrap();
    assert_eq!(lab.work(10).len(), 1);
    let dune = lab.work(12);
    assert_eq!(dune.len(), 13);
    let award = dune.iter().find(|fact| fact.field == "award").unwrap();
    assert_eq!(award.sources, ["https://www.hugo.example/1966"]);
    assert_eq!((award.detail.as_str(), award.year), ("won", Some(1966)));
    assert_eq!(lab.author(100).len(), 15);
    assert!(crate::lab::load(&path.with_extension("missing")).is_none());
    let many: Vec<String> = (0..50)
        .map(|n| lab_line("work", 12, "tag", &format!("t{n}"), Default::default()))
        .collect();
    assert_eq!(crate::lab::load(&lab_file(&many)).unwrap().work(12).len(), 10);
    assert_eq!(crate::lab::humanize("coming-of-age"), "Coming Of Age");
}

#[tokio::test]
async fn lab_facts_merge_into_page_sections_escaped() {
    let (app, _) = app_with_lab(&lab_fixture());
    let dune = page(&app, "/b/12").await;
    assert!(!dune.contains("About this book") && dune.contains("Spice and sand."));
    assert!(dune.contains("<span>Coming Of Age</span>"));
    assert!(dune.contains("<dd>&#60;script&#62;alert(1)&#60;/script&#62;"));
    assert!(!dune.contains("<script>alert"));
    assert!(!dune.contains("javascript:"));
    let key = dune.split("<dl class=key>").nth(1).unwrap().split("</dl>").next().unwrap();
    assert!(key.contains("<dt>Awards<dd>Hugo Award (won, 1966)"));
    assert!(key.contains("<dt>Series<dd>Dune Chronicles #1"));
    assert!(key.contains("<dt>Setting<dd>Arrakis"));
    assert!(key.contains("<dt>Comparable books<dd>"));
    assert!(key.contains("<dt>Audience<dd>Adult<"));
    let details = dune.split("Other languages and details").nth(1).unwrap();
    assert!(details.contains("<b>German</b>: Der Wüstenplanet"));
    assert!(details.contains("<dt>Translated by<dd>Hans Schmid (German)"));
    assert!(dune.contains("rel=\"nofollow noopener\">Goodreads</a>"));
    assert!(!dune.contains("Credited to") && !dune.contains("Sources:"));
    let stone = page(&app, "/b/10").await;
    let chamber =
        "<a href=\"/b/11/en\">Harry Potter and the Chamber of Secrets (sequel)</a>";
    assert!(stone.contains(&format!("<dt>Related books<dd>{chamber}")));
    assert!(dune.contains("content=\"Dune by Frank Herbert. Spice and sand."));
    assert!(dune.contains("<meta name=twitter:title content=\"Dune\">"));
    assert_eq!(dune.matches("<h1>").count(), 1);
    assert!(!page(&app, "/b/13").await.contains("<dl class=key>"));
}

#[tokio::test]
async fn author_header_merges_lab_facts_and_cleans_names() {
    let (app, _) = app_with_lab(&lab_fixture());
    let rowling = page(&app, "/a/100/en").await;
    let head =
        rowling.split("<dl class=key>").nth(1).unwrap().split("</dl>").next().unwrap();
    assert!(head.contains("<dt>Born<dd>31 July 1965, Yate"));
    assert!(head.contains(
        "<dt>Occupations<dd>novelist · literary critic · historian · short story writer"
    ));
    assert!(head.contains("<dt>Influences<dd><a href=\"/a/101/en\">Frank Herbert</a>"));
    assert!(rowling.contains("Also: Joanne Rowling · Robert Galbraith (pseudonym)"));
    assert!(rowling.contains("<summary>Other languages</summary>"));
    assert!(rowling.contains("Britische Autorin."));
    assert!(rowling.contains("rel=\"nofollow noopener\">ISFDB</a>"));
    assert!(rowling.contains("<h2>Books not in the catalogue</h2>"));
    assert!(rowling.contains(">The Ickabog (2020)</a></li>"));
    assert!(!rowling.contains("Survival Guide"));
    assert!(rowling.contains(
        "<h2>Awards</h2><ul><li>Hugo Award — won 2001, 2003; nominated 2000</li>"
    ));
    assert!(!rowling.contains("Book Prize: Stone"));
    assert!(rowling.contains("<meta property=og:description content=\"British author"));
    assert!(page(&app, "/a/101/en").await.contains("American science fiction author."));
}

#[test]
fn ancient_dates_read_as_bc() {
    assert_eq!(crate::pages::pretty_date("-0900-01-01"), "900 BC");
    assert_eq!(crate::pages::pretty_date("1809-01-19"), "19 January 1809");
}

#[test]
fn aliases_and_occupations_are_deduplicated() {
    let names = [
        "Poe, Edgar Allan",
        "Poe Edgar Allan",
        "Edgar Allan Poe/Alihassanifard",
        "Poe,Edgar Allan ポー,エドガー・アラン",
    ]
    .map(String::from);
    let found =
        crate::lab::aliases("Edgar Allan Poe", &names, &["Edgar A. Perry".into()]);
    assert_eq!(found, ["Edgar A. Perry (pseudonym)"]);
    let jobs = ["Literary Critic/ Historian", "literary critic", "Story-writer"]
        .map(String::from);
    let jobs = crate::lab::occupations(
        &[jobs.to_vec(), vec!["short story writer".into()]].concat(),
    );
    assert_eq!(jobs, ["literary critic", "historian", "short story writer"]);
}

#[tokio::test]
async fn every_generated_series_link_resolves() {
    let (app, _) = app_with_lab(&lab_fixture());
    let mut links = Vec::new();
    for uri in ["/b/10/en", "/b/10/de", "/b/10/sv", "/b/11/en", "/a/100/en", "/a/100/de"]
    {
        let html = page(&app, uri).await;
        let found = html.split("href=/series/").skip(1);
        links.extend(
            found.map(|rest| format!("/series/{}", rest.split('>').next().unwrap())),
        );
    }
    let sitemap = page(&app, "/sitemap/sv-0.xml").await;
    let found = sitemap.split("https://shlf.bid/series/").skip(1);
    links
        .extend(found.map(|rest| format!("/series/{}", rest.split('<').next().unwrap())));
    assert!(!links.is_empty());
    for link in links {
        assert_eq!(send(&app, get(&link)).await.status(), StatusCode::OK, "{link}");
    }
}

#[tokio::test]
async fn series_pages_carry_book_series_data() {
    let app = app();
    let harry = page(&app, "/series/10/en").await;
    let data = linked_data_of(&harry);
    assert_eq!(data["@type"], "BookSeries");
    assert_eq!(data["hasPart"][0]["position"], 1);
    assert_eq!(data["author"][0]["url"], "https://shlf.bid/a/100/en");
    assert!(harry.contains("#1 · "));
    assert!(
        harry
            .contains("<meta property=og:title content=\"Harry Potter books in order\">")
    );
    assert!(harry.contains("by <a href=/a/100/en>"));
}

fn linked_data_of(html: &str) -> serde_json::Value {
    let data = html.split("application/ld+json>").nth(1).unwrap();
    serde_json::from_str(data.split("</script>").next().unwrap()).unwrap()
}

#[tokio::test]
async fn lab_facts_extend_linked_data() {
    let (app, _) = app_with_lab(&lab_fixture());
    let dune = linked_data_of(&page(&app, "/b/12").await);
    assert_eq!(dune["character"][0]["name"], "<script>alert(1)</script>");
    assert_eq!(dune["contentLocation"][0]["name"], "Arrakis");
    assert_eq!(dune["about"][0]["name"], "Coming Of Age");
    assert_eq!(dune["audience"]["suggestedMinAge"], 18);
    assert_eq!(dune["numberOfPages"], 412);
    assert_eq!(dune["isPartOf"]["name"], "Dune Chronicles");
    assert_eq!(dune["position"], "1");
    assert_eq!(dune["award"][0], "Hugo Award (won, 1966)");
    assert_eq!(dune["workTranslation"][0]["inLanguage"], "de");
    assert_eq!(dune["description"], "Spice and sand.");
    assert!(dune.get("translationOfWork").is_none());
    let rowling = linked_data_of(&page(&app, "/a/100/en").await);
    assert_eq!(rowling["birthDate"], "1965-07-31");
    assert_eq!(rowling["birthPlace"]["name"], "Yate");
    let names = rowling["alternateName"].as_array().unwrap();
    assert!(names.contains(&"Robert Galbraith".into()) && names.len() == 2);
}

#[tokio::test]
async fn lab_facts_merge_into_api_fields() {
    let (app, _) = app_with_lab(&lab_fixture());
    let dune = json(&app, "/api/v1/works/12").await;
    assert!(dune.get("extended").is_none());
    let award = &dune["awards"][0];
    assert_eq!(
        (award["result"].as_str(), award["year"].as_i64()),
        (Some("won"), Some(1966))
    );
    assert!(
        dune["tags"].as_array().unwrap().iter().any(|tag| tag["slug"] == "coming-of-age")
    );
    assert_eq!(dune["settings"][0], "Arrakis");
    assert_eq!(dune["original_language"], "en");
    assert!(dune["translators"].as_array().unwrap().contains(&"Hans Schmid".into()));
    assert!(dune["titles"].as_array().unwrap().iter().any(|t| t["language"] == "de"));
    assert_eq!(dune["links"][0]["label"], "Goodreads");
    assert_eq!(dune["description"]["text"], "Spice and sand.");
    let plain = json(&app, "/api/v1/works/13").await;
    assert!(plain.get("awards").is_none() && plain.get("links").is_none());
    let rowling = json(&app, "/api/v1/authors/100").await;
    assert!(rowling.get("extended").is_none());
    assert_eq!(rowling["birth_date"], "1965-07-31");
    assert_eq!(rowling["birthplace"], "Yate");
    assert!(
        rowling["names"]
            .as_array()
            .unwrap()
            .contains(&"Robert Galbraith (pseudonym)".into())
    );
    assert_eq!(rowling["occupations"][1], "literary critic");
    assert_eq!(rowling["bios"][0]["language"], "de");
    assert!(json(&app, "/api/v1/authors/102").await.get("birth_date").is_none());
}

#[tokio::test]
async fn etags_change_with_lab_data() {
    let (app, state) = app_with_lab(&lab_fixture());
    let etag = |response: Response<Body>| header_of(&response, header::ETAG).to_string();
    let before = etag(send(&app, get("/b/12")).await);
    state.replace_lab(crate::lab::load(&lab_file(&lab_fixture()[..5])).unwrap());
    let after = etag(send(&app, get("/b/12")).await);
    assert!(!before.is_empty() && before != after);
}

#[test]
fn author_pages_prefer_a_native_bio_over_english_and_machine_translations() {
    use crate::pages::chosen_bio;
    use builder::reader::Description;
    let english = || Description { text: "English bio.".into(), translated: false };
    let machine = || Description { text: "Übersetzt.".into(), translated: true };
    let native = || Some("Deutsche Biografie.".to_string());
    assert_eq!(
        chosen_bio(english(), native(), "de"),
        ("Deutsche Biografie.".into(), false)
    );
    assert_eq!(
        chosen_bio(machine(), native(), "de"),
        ("Deutsche Biografie.".into(), false)
    );
    assert_eq!(chosen_bio(machine(), None, "de"), ("Übersetzt.".into(), true));
    assert_eq!(
        chosen_bio(english(), Some("Wiki bio.".into()), "en"),
        ("English bio.".into(), false)
    );
    let empty = Description { text: String::new(), translated: false };
    assert_eq!(
        chosen_bio(empty, Some("Wiki bio.".into()), "en"),
        ("Wiki bio.".into(), false)
    );
}

fn write_texts(directory: &Path, name: &str, texts: &[(u32, &str)]) {
    let texts = texts.iter().map(|&(number, text)| (number, text.to_string()));
    std::fs::write(directory.join(name), translations::file(&texts.collect())).unwrap();
}

fn translated(texts: &[(&str, &[(u32, &str)])]) -> Translated {
    let directory = scratch("translations");
    for (name, found) in texts {
        write_texts(&directory, name, found);
    }
    std::fs::write(directory.join("broken.bin"), "not a translation file").unwrap();
    std::fs::write(directory.join("notes.txt"), "skipped").unwrap();
    crate::translated::load(&directory, &crate::translated::listing(&directory))
}

fn app_with_translations(texts: &[(&str, &[(u32, &str)])]) -> (Router, Arc<App>) {
    let library = Library::open(database()).expect("fixture");
    let app = Arc::new(App::new(Some(library), Images::new(scratch("images"))));
    app.replace_translated(translated(texts));
    (router(app.clone()), app)
}

#[tokio::test]
async fn finished_translations_show_without_a_new_catalogue() {
    let (app, state) = app_with_translations(&[
        ("translations-sv.bin", &[(10, "En pojke får veta att han är en trollkarl.")]),
        ("bios-sv.bin", &[(100, "Brittisk författare av böckerna om Harry Potter.")]),
        ("bios-de.bin", &[(100, "Maschinell, aber älter als die gespeicherte.")]),
        ("titles-de.bin", &[(SWEDISH_LATER, "Nächste Reihe, Teil eins")]),
    ]);
    let book = page(&app, "/b/10/sv").await;
    assert!(
        book.contains("En pojke får veta") && book.contains("Translated description.")
    );
    let english = page(&app, "/b/10/en").await;
    assert!(
        english.contains("A boy learns") && !english.contains("Translated description.")
    );
    let api = json(&app, "/api/v1/works/10?language=sv").await;
    assert_eq!(api["description"]["text"], "En pojke får veta att han är en trollkarl.");
    assert_eq!(api["translated"], true);

    let swedish = page(&app, "/a/100/sv").await;
    assert!(
        swedish.contains("Brittisk författare")
            && swedish.contains("Translated biography.")
    );
    let german = page(&app, "/a/100/de").await;
    assert!(german.contains(GERMAN_BIO) && !german.contains("Maschinell"));
    let english = page(&app, "/a/100/en").await;
    assert!(english.contains(ENGLISH_BIO) && !english.contains("Translated biography."));

    assert!(german.contains("Nächste Reihe, Teil eins</a> <small>Nästa serie, del ett"));
    assert!(german.contains("translated title"));
    assert!(!swedish.contains("Nächste Reihe") && !swedish.contains("translated title"));
    let found = json(&app, "/api/v1/search?q=N%C3%A4chste").await;
    assert!(!found.to_string().contains("Nächste Reihe"));

    let before = header_of(&send(&app, get("/b/10/sv")).await, header::ETAG).to_string();
    state.replace_translated(Translated::default());
    let after = header_of(&send(&app, get("/b/10/sv")).await, header::ETAG).to_string();
    assert_ne!(before, after);
    assert!(!page(&app, "/b/10/sv").await.contains("En pojke"));
}

#[test]
fn real_titles_win_over_machine_ones() {
    let machine = [(10, "Macchina"), (SWEDISH_LATER, "Prossima serie")];
    let live = translated(&[("titles-it.bin", &machine), ("titles-pl.bin", &machine)]);
    let library = Library::open(database()).unwrap();
    let detail = serde_json::json!({"detail": "pl"});
    let polish = "Harry Potter i Kamień Filozoficzny";
    let line = lab_line("work", 10, "title_translation", polish, detail);
    let lab = crate::lab::load(&lab_file(&[line])).unwrap();
    let local = |member, code| local_title(&library, &lab, &live, member, code);
    let english = Member { language: 0, work: 10 };
    let label = "Harry Potter and the Philosopher's Stone".to_string();
    assert_eq!(local(english, "it"), Some((label, false)));
    assert_eq!(local(english, "pl"), Some((polish.to_string(), false)));
    assert_eq!(local(english, "en"), None);
    let swedish = Member { language: 2, work: SWEDISH_LATER };
    assert_eq!(local(swedish, "it"), Some(("Prossima serie".to_string(), true)));
    assert_eq!(local(swedish, "fi"), None);
}

#[test]
fn lab_texts_are_queued_where_pages_lack_one() {
    use crate::translated::{lab_requests, write_queue};
    use std::os::unix::fs::PermissionsExt;
    use translations::Request as Queued;
    let library = Library::open(release()).unwrap();
    let english = serde_json::json!({"language": "en"});
    let lines = [
        lab_line(
            "work",
            12,
            "summary",
            "A desert planet and its spice.",
            english.clone(),
        ),
        lab_line(
            "work",
            10,
            "summary",
            "Un garçon sorcier.",
            serde_json::json!({"language": "fr"}),
        ),
        lab_line(
            "author",
            100,
            "bio",
            "Author of seven books about a wizard school.",
            english,
        ),
        lab_line("author", 100, "bio", "Autorin.", serde_json::json!({"language": "de"})),
    ];
    let lab = crate::lab::load(&lab_file(&lines)).unwrap();
    let listed = |queued: &BTreeMap<String, Vec<Queued>>| -> Vec<(String, Vec<u32>)> {
        let works = |requests: &Vec<Queued>| requests.iter().map(|r| r.work).collect();
        queued.iter().map(|(name, requests)| (name.clone(), works(requests))).collect()
    };
    let queued = lab_requests(&library, &lab, &Translated::default());
    let expected =
        [("bios-sv".to_string(), vec![100]), ("requests-sv".to_string(), vec![10, 12])];
    assert_eq!(listed(&queued), expected);
    let dune = &queued["requests-sv"][1];
    assert_eq!((dune.title.as_str(), dune.source_title.as_str()), ("Dune", "Dune"));
    assert_eq!(dune.source_language, Some("en"));
    let bio = &queued["bios-sv"][0];
    assert_eq!(bio.text, "Author of seven books about a wizard school.");
    assert_eq!(bio.authors, ["J. K. Rowling", "Joanne Rowling"]);

    let done = translated(&[("bios-sv.bin", &[(100, "Författare.")])]);
    let queue = scratch("queue").join("translate");
    std::fs::create_dir_all(&queue).unwrap();
    std::fs::write(queue.join("bios-fi.jsonl"), "{}").unwrap();
    write_queue(&queue, &lab_requests(&library, &lab, &done)).unwrap();
    let mut names: Vec<String> = std::fs::read_dir(&queue)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["requests-sv.jsonl"]);
    let mode =
        |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&queue), mode(&queue.join("requests-sv.jsonl"))), (0o750, 0o640));
    let written = std::fs::read_to_string(queue.join("requests-sv.jsonl")).unwrap();
    assert_eq!(written.lines().count(), 2);
}

fn price_line(store: &str, currency: &str, age_days: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    let fetched = now.as_secs() - age_days * 86_400;
    let url = format!("https://www.store.example/book/{STONE_ISBN}");
    let extra = serde_json::json!({"detail": currency, "store": store, "fetched": fetched,
        "sources": [url]});
    lab_line("work", 10, "price", "12.50", extra)
}

#[tokio::test]
async fn book_pages_link_bookstores_with_fresh_prices() {
    let mut lines = lab_fixture();
    lines.push(price_line("Barnes & Noble", "USD", 2));
    lines.push(price_line("Waterstones", "GBP", 40));
    lines.push(price_line("Powell's", "dollars", 1));
    let (app, shared) = app_with_lab(&lines);
    assert_eq!(shared.lab().prices(10).len(), 2);
    let stone = page(&app, "/b/10").await;
    let buy = stone.split("<p class=buy>").nth(1).unwrap().split("</p>").next().unwrap();
    assert!(buy.contains(&format!("href=\"https://bookshop.org/book/{STONE_ISBN}\"")));
    assert!(
        buy.contains(&format!("href=\"https://www.store.example/book/{STONE_ISBN}\""))
    );
    assert!(buy.contains("Barnes &#38; Noble</a> <small>12.50 USD ("));
    assert!(buy.contains(&format!("waterstones.com/books/search/term/{STONE_ISBN}")));
    assert!(!buy.contains("GBP") && !buy.contains("dollars"));
    let german = page(&app, "/b/10/de").await;
    assert!(german.contains("https://www.thalia.de/suche?sq="));
    assert!(!german.contains("12.50 USD"));
    let api = json(&app, "/api/v1/works/10").await;
    assert_eq!(api["isbns"][0], STONE_ISBN);
    let stores = api["buy"].as_array().unwrap();
    let priced = stores.iter().find(|store| store["store"] == "Barnes & Noble").unwrap();
    assert_eq!(priced["price"]["amount"], "12.50");
    assert_eq!(priced["price"]["currency"], "USD");
    let stale = stores.iter().find(|store| store["store"] == "Waterstones").unwrap();
    assert!(stale.get("price").is_none());
}
