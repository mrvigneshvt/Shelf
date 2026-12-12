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

mod api;
mod lab;
mod routes;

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
