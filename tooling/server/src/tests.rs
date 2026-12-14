use crate::{Directories, router};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode, header},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};
use tower::ServiceExt;

const CATALOGUE: &str = "catalogue-2026-11-05";
const FACTS: &str = r#"
{"kind":"work","id":"10","field":"award","value":"Smarties Prize","detail":"won","year":1997}
{"kind":"work","id":"10","field":"main_character","value":"Harry <b>Potter</b>","year":null}
{"kind":"work","id":"10","field":"related_work","value":"Harry Potter and the Chamber of Secrets","detail":"sequel","year":null}
{"kind":"work","id":"10","field":"tag","value":"magic-school","year":null}
{"kind":"work","id":"10","field":"price","value":"12.00","detail":"EUR","store":"Thalia","fetched":NOW,"sources":["https://www.thalia.de/x"],"year":null}
{"kind":"work","id":"12","field":"summary","value":"Auf Arrakis gibt es Gewürz.","language":"de","year":null}
{"kind":"author","id":"100","field":"born","value":"1965-07-31","year":null}
{"kind":"author","id":"100","field":"influence","value":"Asimov, Isaac","year":null}
{"kind":"author","id":"100","field":"influence","value":"Isaac Asimov","year":null}
{"kind":"author","id":"100","field":"award","value":"Golden Duck","detail":"won","year":2000}
"#;

static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A site of its own on disk, deleted afterwards.
struct Test {
    directory: PathBuf,
    router: Router,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Test {
    fn prepare(catalogues: &[&str], facts: &str) -> PathBuf {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("shelf-site-{}-{number}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        for catalogue in catalogues {
            copy(&directory.join(catalogue));
        }
        fs::create_dir_all(directory.join("data/sitemap")).unwrap();
        let facts = facts.replace("NOW", &crate::shelf::now().to_string());
        fs::write(directory.join("data/facts.jsonl"), facts).unwrap();
        directory
    }

    fn start(directory: PathBuf) -> Test {
        let router = router(Directories {
            catalogues: directory.clone(),
            data: directory.join("data"),
            covers: directory.join("covers"),
        });
        Test { directory, router }
    }

    fn new() -> Test {
        Test::start(Test::prepare(&[CATALOGUE], FACTS))
    }

    async fn send(&self, request: Request<Body>) -> Answer {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let text = to_bytes(body, usize::MAX).await.unwrap();
        Answer {
            status: parts.status,
            headers: parts.headers,
            text: String::from_utf8_lossy(&text).into_owned(),
        }
    }

    async fn get(&self, address: &str) -> Answer {
        self.send(Request::get(address).body(Body::empty()).unwrap()).await
    }

    async fn page(&self, address: &str) -> String {
        let answer = self.get(address).await;
        assert_eq!(answer.status, StatusCode::OK, "{address}");
        answer.text
    }

    async fn json(&self, address: &str) -> Value {
        serde_json::from_str(&self.page(address).await).unwrap()
    }

    async fn ids(&self, address: &str) -> Vec<u64> {
        let found = self.json(address).await;
        let results = found["results"].as_array().unwrap();
        results.iter().map(|book| book["id"].as_u64().unwrap()).collect()
    }

    async fn redirect(&self, address: &str) -> (u16, String) {
        let answer = self.get(address).await;
        (answer.status.as_u16(), answer.header(header::LOCATION))
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

impl Answer {
    fn header(&self, name: header::HeaderName) -> String {
        let value = self.headers.get(name).and_then(|value| value.to_str().ok());
        value.unwrap_or_default().to_string()
    }
}

fn copy(to: &Path) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(CATALOGUE);
    fs::create_dir_all(to).unwrap();
    for name in ["books.bin.000", "books.json"] {
        fs::copy(fixture.join(name), to.join(name)).unwrap();
    }
}

#[tokio::test]
async fn searches_find_titles_authors_and_misspellings() {
    let test = Test::new();
    let first = async |query: &str| {
        let found = test.ids(&format!("/api/v1/search?q={query}")).await;
        found.first().copied()
    };
    for query in ["harry+potter", "philosopher", "PHILOSOPHER%27S+ston", "philosofers"] {
        assert_eq!(first(query).await, Some(10), "{query}");
    }
    assert_eq!(first("dune").await, Some(12));
    assert_eq!(first("dun").await, Some(12));
    assert_eq!(first("frank+herbert").await, Some(12));
    assert!(first("foundation+herbert").await.is_some());
    assert_eq!(first("stiftelsen").await, Some(13));
    assert_eq!(first("xyzzy").await, None);
    assert_eq!(first("%22%25").await, None);
    let found = test.ids("/api/v1/search?q=harry").await;
    let mut unique = found.clone();
    unique.dedup();
    assert_eq!(found, unique);
}

#[tokio::test]
async fn filters_narrow_lists_and_totals() {
    let test = Test::new();
    let german = test.json("/api/v1/search?q=harry&language=de").await;
    assert_eq!(german["results"][0]["title"], "Harry Potter und der Stein der Weisen");
    assert_eq!(test.ids("/api/v1/search?q=harry&cover=true").await, [10]);
    assert_eq!(test.ids("/api/v1/search?year_from=1960&year_to=1970").await, [12]);
    assert_eq!(test.ids("/api/v1/search?author=102").await, [13]);

    let all = test.json("/api/v1/catalogue/en").await;
    assert_eq!((&all["total"], &all["more"]), (&5.into(), &false.into()));
    let fantasy = test.json("/api/v1/catalogue/en?tag=fantasy").await;
    let tags = test.json("/api/v1/tags").await;
    let tags = tags["tags"].as_array().unwrap();
    let listed = tags.iter().find(|tag| tag["slug"] == "fantasy").unwrap();
    assert_eq!((&fantasy["total"], &listed["works"]), (&3.into(), &3.into()));
    let unknown = test.json("/api/v1/catalogue/en?tag=nothing").await;
    assert_eq!(unknown["total"], 0);

    let by_title = test.ids("/api/v1/catalogue/en?sort=title").await;
    assert_eq!(by_title[..2], [12, 13]);
    let works = test.json("/api/v1/authors/100/works?cover=true").await;
    assert_eq!((&works["total"], &works["results"][0]["id"]), (&1.into(), &10.into()));
}

#[tokio::test]
async fn cursors_walk_a_whole_catalogue() {
    let test = Test::new();
    let mut found = Vec::new();
    let mut cursor = "0".to_string();
    loop {
        let address = format!("/api/v1/catalogue/en?limit=2&cursor={cursor}");
        let page = test.json(&address).await;
        found.extend(test.ids(&address).await);
        match page["next"].as_str() {
            Some(next) => cursor = next.to_string(),
            None => break assert_eq!(page["more"], false),
        }
    }
    assert_eq!(found, test.ids("/api/v1/catalogue/en").await);
    assert_eq!(found.len(), 5);
    assert!(test.ids("/api/v1/catalogue/en?cursor=4000000").await.is_empty());
}

#[tokio::test]
async fn invalid_parameters_are_named() {
    let test = Test::new();
    for (address, message) in [
        ("search?q=x&limit=0", "limit must be 1-250"),
        ("search?page=51", "page must be 1-50"),
        ("search?page=50&limit=250", "page * limit must be 1-2500"),
        ("search?cursor=-1", "cursor must be a number"),
        ("search?q=x&cursor=2490", "cursor + limit must be 1-2500"),
        ("search?language=xx", "language must be a catalogue code like en or de"),
        ("search?cover=maybe", "cover must be true or false"),
        ("search?year_from=x", "year_from must be a number"),
        ("similar/10?limit=51", "limit must be 1-50"),
        ("authors?q=x&limit=21", "limit must be 1-20"),
        ("works?ids=", "ids needs 1-50 values"),
        ("works/x", "work id must be a number"),
        ("recommend?ids=1,2,3,4,5,6,7,8,9,10,11", "ids needs 1-10 values"),
        ("isbn/123", "not a valid ISBN"),
        (
            "catalogue/en?sort=bad",
            "sort must be one of popular, year, newest, title, rating",
        ),
    ] {
        let answer = test.get(&format!("/api/v1/{address}")).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{address}");
        let error = json!({ "code": "invalid_parameter", "message": message });
        let found: Value = serde_json::from_str(&answer.text).unwrap();
        assert_eq!(found["error"], error, "{address}");
    }
    for address in
        ["works/999", "authors/999", "series/12345", "nix", "isbn/9780306406157"]
    {
        let answer = test.get(&format!("/api/v1/{address}")).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{address}");
        assert!(answer.text.contains(r#""code":"not_found""#), "{address}");
    }
}

#[tokio::test]
async fn books_are_merged_across_languages() {
    let test = Test::new();
    let book = test.json("/api/v1/works/10?language=de").await;
    assert_eq!(book["title"], "Harry Potter und der Stein der Weisen");
    assert_eq!(
        book["description"]["text"],
        "Ein Junge erfährt, dass er ein Zauberer ist."
    );
    assert_eq!(book["languages"].as_array().unwrap().len(), 3);
    assert_eq!(
        book["series"],
        json!({ "id": 10, "name": "Harry-Potter-Reihe", "position": 1, "next": 11 })
    );
    let english = test.json("/api/v1/works/10").await;
    assert_eq!(english["isbns"], json!(["9780747532699"]));
    assert_eq!(english["stats"]["readers"], 12_345);
    assert_eq!(
        english["editions"][0]["list_price"],
        json!({ "amount": "10.99", "currency": "GBP" })
    );
    assert_eq!(
        english["records"][1],
        json!({
            "source": "wikidata",
            "id": "Q43361",
            "url": "https://www.wikidata.org/wiki/Q43361",
        })
    );

    let series = test.json("/api/v1/series/10").await;
    let volumes = series["works"].as_array().unwrap().iter();
    let positions: Vec<&Value> = volumes.map(|volume| &volume["position"]).collect();
    assert_eq!(positions, [1, 2, 3]);
    assert_eq!(test.json("/api/v1/series/2000011").await["id"], 10);
    assert!(!test.ids("/api/v1/similar/12").await.contains(&12));
    assert!(!test.ids("/api/v1/recommend?ids=12").await.contains(&12));
}

#[tokio::test]
async fn facts_and_translations_complete_the_catalogue() {
    let test = Test::new();
    let book = test.page("/b/10/en").await;
    assert!(book.contains("Smarties Prize (won, 1997)"));
    assert!(book.contains("Harry &#60;b&#62;Potter") && !book.contains("Harry <b>"));
    assert!(book.contains(r#"<a href="/b/11/en">Harry Potter and the Chamber"#));
    assert!(book.contains("<span>Magic School</span>"));
    assert!(test.page("/b/10/de").await.contains("12.00 EUR"));
    assert_eq!(
        test.json("/api/v1/works/10?language=de").await["buy"][0]["store"],
        "Thalia"
    );

    let author = test.page("/a/100/en").await;
    assert!(author.contains("31 July 1965"));
    assert!(author.contains(r#"<a href="/a/102/en">Isaac Asimov</a>"#));
    assert!(author.contains("Golden Duck — won 2000"));
    assert!(author.contains("British author of the Harry Potter books."));
    let german = test.page("/a/100/de").await;
    assert!(
        german.contains("Britische Autorin") && german.contains("Translated biography.")
    );
}

#[tokio::test]
async fn pages_have_one_address() {
    let test = Test::new();
    for (address, status, target) in [
        ("/b/5", 301, "/b/10"),
        ("/b/9/en", 301, "/b/12/en"),
        ("/b/2000010/de", 301, "/b/10/de"),
        ("/b/010/en", 301, "/b/10/en"),
        ("/b/10/en/", 301, "/b/10/en"),
        ("/b/10/en?utm_source=x", 301, "/b/10/en"),
        ("/b/13/de", 301, "/b/13"),
        ("/a/100", 301, "/a/100/en"),
        ("/a/103/de", 301, "/a/100/de"),
        ("/a/101/de", 301, "/a/101/en"),
        ("/a/100/en?p=9", 301, "/a/100/en"),
        ("/series/11", 301, "/series/11/en"),
        ("/l/en?p=0", 301, "/l/en"),
        ("/s?q=dune&x=1", 301, "/s?q=dune"),
        ("/s?q=0-7475-3269-9", 303, "/b/10/en"),
        ("/s", 303, "/"),
        ("/isbn/9780747532699", 303, "/b/10/en"),
        ("/books", 308, "/"),
        ("/books/sitemap/en-0.xml", 308, "/sitemap/en-0.xml"),
        ("/api/v1/works/5?language=de", 301, "/api/v1/works/10?language=de"),
        ("/api/v1/search/?q=dune", 301, "/api/v1/search?q=dune"),
    ] {
        assert_eq!(
            test.redirect(address).await,
            (status, target.to_string()),
            "{address}"
        );
    }
    for address in ["/b/999", "/b/x", "/b/10/en/x/y", "/a/999", "/a/100/xx", "/l/xx"] {
        let answer = test.get(address).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{address}");
        assert!(answer.text.contains("This book is not on the shelf"), "{address}");
    }
}

#[tokio::test]
async fn answers_are_cached_until_the_data_changes() {
    let test = Test::new();
    let answer = test.get("/b/10/en").await;
    let version = answer.header(header::ETAG);
    assert!(answer.header(header::CACHE_CONTROL).contains("s-maxage=604800"));
    for known in [version.clone(), format!("\"x\", {version}")] {
        let request = Request::get("/b/10/en").header(header::IF_NONE_MATCH, known);
        let answer = test.send(request.body(Body::empty()).unwrap()).await;
        assert_eq!((answer.status, answer.text.len()), (StatusCode::NOT_MODIFIED, 0));
    }
    for address in ["/random", "/api/v1/random"] {
        let answer = test.get(address).await;
        assert_eq!(answer.header(header::CACHE_CONTROL), "no-store", "{address}");
        assert_eq!(answer.header(header::ETAG), "", "{address}");
    }
    assert_eq!(test.get("/b/999").await.header(header::CACHE_CONTROL), "");
}

#[tokio::test]
async fn only_complete_catalogues_are_loaded() {
    let newer = "catalogue-2026-11-05-1";
    let directory = Test::prepare(&[CATALOGUE, newer], "");
    fs::remove_file(directory.join(newer).join("books.json")).unwrap();
    let test = Test::start(directory);
    assert_eq!(test.ids("/api/v1/search?q=dune").await, [12]);

    let directory = Test::prepare(&[CATALOGUE], "");
    let part = directory.join(CATALOGUE).join("books.bin.000");
    let content = fs::read(&part).unwrap();
    fs::write(&part, &content[..content.len() - 1]).unwrap();
    let test = Test::start(directory);
    let api = test.get("/api/v1/search?q=dune").await;
    assert_eq!(api.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(api.text.contains(r#""code":"unavailable""#));
    assert_eq!(test.get("/b/10/en").await.status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn sitemaps_come_from_disk() {
    let test = Test::new();
    assert_eq!(test.get("/sitemap.xml").await.status, StatusCode::NOT_FOUND);
    let data = test.directory.join("data");
    crate::write_sitemap(&test.directory.join(CATALOGUE), &data).unwrap();
    let index = test.page("/sitemap.xml").await;
    assert!(index.contains("<loc>https://shlf.bid/sitemap/de-0.xml</loc>"));
    let german = test.page("/sitemap/de-0.xml").await;
    for entry in [
        "<loc>https://shlf.bid/l/de</loc>",
        "<loc>https://shlf.bid/b/10/de</loc><image:image><image:loc>\
         https://shlf.bid/b/2000010/de/320.avif</image:loc>",
        "<loc>https://shlf.bid/a/100/de</loc>",
        "<loc>https://shlf.bid/series/10/de</loc>",
    ] {
        assert!(german.contains(entry), "{entry}");
    }
    for address in ["/sitemap/..%2Ffacts.jsonl", "/sitemap/xx-0.xml"] {
        assert_eq!(test.get(address).await.status, StatusCode::NOT_FOUND, "{address}");
    }
}

#[tokio::test]
async fn missing_texts_are_requested_once() {
    let test = Test::new();
    let (data, output) = (test.directory.join("data"), test.directory.join("requests"));
    fs::create_dir_all(&output).unwrap();
    fs::write(output.join("requests-fr.jsonl"), "outdated").unwrap();
    let catalogue = test.directory.join(CATALOGUE);
    crate::write_requests(&catalogue, &data, &output).unwrap();
    let mut files = fs::read_dir(&output).unwrap().map(|file| file.unwrap().file_name());
    assert!(files.all(|name| name == "requests-en.jsonl" || name == "requests-sv.jsonl"));
    let request = fs::read_to_string(output.join("requests-sv.jsonl")).unwrap();
    let request: Value = serde_json::from_str(request.trim()).unwrap();
    let expected = json!({
        "work": 12,
        "title": "Dune",
        "source_title": "Dune",
        "authors": ["Frank Herbert"],
        "source_language": "de",
        "text": "Auf Arrakis gibt es Gewürz.",
    });
    assert_eq!(request, expected);
}

/// Where `value` differs from its schema in `openapi.json`, fields without a schema
/// included.
fn mismatch(spec: &Value, schema: &Value, value: &Value, path: &str) -> Option<String> {
    let mut schemas = vec![schema];
    let mut index = 0;
    while let Some(&schema) = schemas.get(index) {
        if let Some(name) = schema["$ref"].as_str() {
            schemas.push(spec.pointer(name.trim_start_matches('#')).unwrap());
        }
        schemas.extend(schema["allOf"].as_array().into_iter().flatten());
        index += 1;
    }
    let fits = |kind: &str| match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        _ => false,
    };
    for schema in &schemas {
        if schema["type"].as_str().is_some_and(|kind| !fits(kind)) {
            return Some(format!("{path} is not {}", schema["type"]));
        }
        if schema["enum"].as_array().is_some_and(|known| !known.contains(value)) {
            return Some(format!("{path} has an unknown value"));
        }
        let required = schema["required"].as_array().into_iter().flatten();
        let mut missing =
            required.filter(|name| value.get(name.as_str().unwrap()).is_none());
        if let Some(name) = missing.next() {
            return Some(format!("{path} lacks {name}"));
        }
    }
    if let Some(items) = value.as_array() {
        let schema = schemas.iter().find(|schema| schema["items"].is_object())?;
        let mut found = items.iter().zip(0..);
        return found.find_map(|(item, index)| {
            mismatch(spec, &schema["items"], item, &format!("{path}[{index}]"))
        });
    }
    let mut fields = value.as_object()?.iter();
    fields.find_map(|(name, value)| {
        let mut known =
            schemas.iter().filter_map(|schema| schema["properties"].get(name));
        let path = format!("{path}.{name}");
        match known.next() {
            Some(schema) => mismatch(spec, schema, value, &path),
            None => Some(format!("{path} is not documented")),
        }
    })
}

#[tokio::test]
async fn answers_match_the_published_specification() {
    let test = Test::new();
    let spec: Value =
        serde_json::from_str(include_str!("../static/openapi.json")).unwrap();
    let mut documented: Vec<&String> =
        spec["paths"].as_object().unwrap().keys().collect();
    documented.retain(|path| path.starts_with("/api/"));
    for (path, address) in [
        ("/api/v1/search", "search?q=harry"),
        ("/api/v1/search", "search?tag=fantasy&limit=1"),
        ("/api/v1/suggest", "suggest?q=ha"),
        ("/api/v1/suggest", "suggest?q=rowling"),
        ("/api/v1/works", "works?ids=10,2000010,999"),
        ("/api/v1/works/{id}", "works/10"),
        ("/api/v1/works/{id}", "works/10?language=de"),
        ("/api/v1/works/{id}", "works/13?language=sv"),
        ("/api/v1/similar/{id}", "similar/12"),
        ("/api/v1/recommend", "recommend?ids=10,12"),
        ("/api/v1/random", "random"),
        ("/api/v1/random", "random?tag=fantasy&language=de"),
        ("/api/v1/authors", "authors?q=rowling"),
        ("/api/v1/authors/{id}", "authors/100?language=de"),
        ("/api/v1/authors/{id}", "authors/102"),
        ("/api/v1/authors/{id}/works", "authors/100/works?limit=1"),
        ("/api/v1/series", "series?q=harry"),
        ("/api/v1/series/{id}", "series/11?language=de"),
        ("/api/v1/isbn", "isbn?isbns=9780747532699,9780306406157,abc"),
        ("/api/v1/isbn/{isbn}", "isbn/0747532699"),
        ("/api/v1/isbn/{isbn}/check", "isbn/9780747532699/check"),
        ("/api/v1/isbn/{isbn}/check", "isbn/nothing/check"),
        ("/api/v1/languages", "languages"),
        ("/api/v1/tags", "tags?language=sv"),
        ("/api/v1/catalogue/{language}", "catalogue/de?limit=1&sort=year"),
    ] {
        let answer = test.json(&format!("/api/v1/{address}")).await;
        let content = &spec["paths"][path]["get"]["responses"]["200"]["content"];
        let content = &content["application/json"];
        assert_eq!(mismatch(&spec, &content["schema"], &answer, address), None);
        let example = &content["example"];
        assert_eq!(mismatch(&spec, &content["schema"], example, path), None);
        documented.retain(|known| *known != path);
    }
    assert_eq!(documented, Vec::<&String>::new(), "untested endpoints");
}

#[test]
fn assets_are_named_after_their_content() {
    use sha2::{Digest, Sha256};
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("static/s");
    for asset in fs::read_dir(assets).unwrap() {
        let path = asset.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let hash = Sha256::digest(fs::read(&path).unwrap());
        let hash: String = hash[..6].iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(name.split('.').nth(1), Some(hash.as_str()), "run ./hash-assets.sh");
    }
}

const EDIT_KEY: &str = "a key only for this test";

impl Test {
    fn with_key() -> Test {
        let directory = Test::prepare(&[CATALOGUE], FACTS);
        let hash = Sha256::digest(EDIT_KEY);
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        fs::write(directory.join("data/edits.key"), hash).unwrap();
        Test::start(directory)
    }

    async fn editing(&self, key: &str, address: &str, body: Option<Vec<u8>>) -> Answer {
        let request = Request::builder()
            .method(if body.is_some() { "POST" } else { "GET" })
            .uri(address)
            .header(header::AUTHORIZATION, format!("Bearer {key}"))
            .header(header::ORIGIN, "https://shlf.bid")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-visitor-address", "198.51.100.7")
            .header("cf-ipcountry", "DE");
        let body = Body::from(body.unwrap_or_default());
        self.send(request.body(body).unwrap()).await
    }

    async fn puzzle(&self, key: &str, solved_for: &str) -> (String, u64) {
        let challenge = self.editing(key, "/edits/challenge", None).await;
        let challenge: Value = serde_json::from_str(&challenge.text).unwrap();
        let token = challenge["token"].as_str().unwrap().to_string();
        let bits = challenge["bits"].as_u64().unwrap() as u32;
        let counter = crate::edits::solve(&token, solved_for, bits);
        (token, counter)
    }

    async fn edit(&self, key: &str, edits: Value) -> (u16, Value) {
        let batch = json!({ "edits": edits, "note": "Hello" }).to_string();
        let (token, counter) = self.puzzle(key, &batch).await;
        let body = json!({ "token": token, "counter": counter, "batch": batch });
        let answer = self.editing(key, "/edits", Some(body.to_string().into())).await;
        (answer.status.as_u16(), serde_json::from_str(&answer.text).unwrap())
    }

    async fn queue(&self) -> Value {
        let answer = self.editing(EDIT_KEY, "/edits/queue", None).await;
        serde_json::from_str(&answer.text).unwrap()
    }

    async fn decide(&self, decision: Value) -> (u16, Value) {
        let body = Some(decision.to_string().into());
        let answer = self.editing(EDIT_KEY, "/edits/queue", body).await;
        self.reloaded().await;
        (answer.status.as_u16(), serde_json::from_str(&answer.text).unwrap())
    }

    /// The server reads the edits again as soon as they are written.
    async fn reloaded(&self) {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
}

fn change(field: &str, old: &str, value: &str) -> Value {
    let mut edit = json!({ "kind": "work", "id": 12, "field": field, "value": value,
        "source": "https://library.example.com/dune" });
    if !old.is_empty() {
        edit["old"] = json!(old);
    }
    if ["title", "summary", "cover"].contains(&field) {
        edit["language"] = json!("en");
    }
    edit
}

#[tokio::test]
async fn only_the_key_opens_the_queue() {
    let test = Test::with_key();
    for key in ["", "wrong"] {
        for body in [None, Some(br#"{"undo":"x"}"#.to_vec())] {
            let answer = test.editing(key, "/edits/queue", body).await;
            assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
        }
        let image = format!("/edits/image/{}", "0".repeat(32));
        assert_eq!(test.editing(key, &image, None).await.status, StatusCode::FORBIDDEN);
    }
    let answer = test.editing(EDIT_KEY, "/edits/queue", None).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.header(header::CACHE_CONTROL), "no-store");

    let without_address = test.get("/edits/challenge").await;
    assert_eq!(without_address.status, StatusCode::FORBIDDEN, "like over Tor");
    let foreign = Request::post("/edits").header(header::ORIGIN, "https://example.com");
    let foreign = test.send(foreign.body(Body::from("{}")).unwrap()).await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn suggestions_wait_and_edits_with_the_key_do_not() {
    let test = Test::with_key();
    let summary = "Paul Atreides learns the ways of the desert.";
    let suggested = json!([
        change("title", "Dune", "Dune, the Novel"),
        change("summary", "", summary),
        change("main_character", "", "Duncan Idaho"),
    ]);
    let (status, answer) = test.edit("", suggested.clone()).await;
    assert_eq!((status, &answer["waiting"]), (200, &json!(true)), "{answer}");
    assert_eq!(test.edit("", suggested).await.0, 409, "suggested twice");
    test.reloaded().await;
    assert!(!test.page("/b/12/en").await.contains("Duncan Idaho"));

    let queue = test.queue().await;
    let waiting = &queue["waiting"][0];
    assert_eq!(waiting["note"], "Hello");
    assert_eq!(
        waiting["about"][0],
        json!({ "name": "Dune", "link": "/b/12/en",
        "image": "/b/12/en/160.avif", "by": "Frank Herbert" })
    );
    let taken = json!([
        change("title", "Dune", "Dune: The Novel"),
        change("summary", "", summary),
    ]);
    let one = |index: usize| json!({ "batch": waiting["batch"], "index": index, "edit": taken[index] });
    let take = json!({ "take": [one(0), one(1)] });
    let (_, answer) = test.decide(take.clone()).await;
    assert_eq!(
        (&answer["taken"], &answer["errors"]),
        (&json!(2), &json!([])),
        "{answer}"
    );
    let (_, answer) = test.decide(take).await;
    assert_eq!(answer["taken"], 0);
    assert!(answer.to_string().contains("decided already"));
    let left = test.queue().await["waiting"][0].clone();
    assert_eq!(
        (&left["places"], &left["edits"][0]["value"]),
        (&json!([2]), &json!("Duncan Idaho"))
    );
    let drop = json!({ "drop": [{ "batch": waiting["batch"], "index": 2 }] });
    assert_eq!(test.decide(drop).await.1["dropped"], 1);
    assert_eq!(test.queue().await["waiting"], json!([]));
    let page = test.page("/b/12/en").await;
    assert!(page.contains("<h1>Dune: The Novel</h1>") && page.contains(summary));
    assert!(!page.contains("Duncan Idaho"), "rejected");
    let work = test.json("/api/v1/works/12").await;
    assert_eq!(
        (&work["title"], &work["description"]["text"]),
        (&json!("Dune: The Novel"), &json!(summary),)
    );

    let (status, answer) =
        test.edit(EDIT_KEY, json!([change("main_character", "", "Emil Falk")])).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    assert!(test.page("/b/12/en").await.contains("Emil Falk"));
    let undo = json!({ "undo": answer["batch"] });
    assert_eq!(test.decide(undo).await.1["undone"], 1);
    assert!(!test.page("/b/12/en").await.contains("Emil Falk"));
}

#[tokio::test(flavor = "multi_thread")]
async fn useless_suggestions_are_refused_with_a_reason() {
    let test = Test::with_key();
    let mut unsourced = change("main_character", "", "Duncan Idaho");
    unsourced["source"] = json!("");
    for (edit, reason) in [
        (change("title", "", "Dune Two"), "a value already"),
        (change("title", "Dun", "Dune Two"), "not on the page"),
        (change("title", "Dune", "Dune"), "on the page already"),
        (change("title", "Dune", ""), "no value"),
        (change("summary", "", "Visit www.example.com for cheap watches"), "no links"),
        (change("cover", "", &"0".repeat(32)), "image again"),
        (unsourced, "where this can be read"),
    ] {
        let (status, answer) = test.edit("", json!([edit])).await;
        assert_eq!(status, 422);
        assert!(answer.to_string().contains(reason), "{reason}: {answer}");
    }
    assert_eq!(test.queue().await["waiting"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn editions_credits_series_and_duplicates_can_be_edited() {
    let test = Test::with_key();
    let with = |edit: Value, more: Value| {
        let mut edit = edit;
        let more = more.as_object().unwrap().clone();
        edit.as_object_mut().unwrap().extend(more);
        edit
    };
    let isbn = "9783161484100";
    let edition = |field: &str, value: &str| {
        with(change(field, "", value), json!({ "kind": "edition", "edition": isbn }))
    };
    let english = json!({ "language": "en" });
    let edits = json!([
        edition("pages", "262"),
        edition("publisher", "Harbour Press"),
        edition("narrator", "Olaf Dahl"),
        with(change("author", "", "J. K. Rowling"), json!({ "detail": "100" })),
        with(change("contributor", "", "Mira Tollander"), json!({ "detail": "editor" })),
        with(
            change("series", "", "Desert Tales"),
            json!({ "detail": "2", "language": "en" })
        ),
        change("cover", "", "none"),
    ]);
    let (status, answer) = test.edit(EDIT_KEY, edits).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    let page = test.page("/b/12/en").await;
    for shown in ["262", "Harbour Press", isbn, "Read by Olaf Dahl", "Mira Tollander"] {
        assert!(page.contains(shown), "{shown}");
    }
    assert!(page.contains("Desert Tales #2") && page.contains("J. K. Rowling</a>"));
    assert!(!page.contains("/b/12/en/320.avif"), "the wrong cover is gone");
    assert!(!test.page("/b/12/sv").await.contains("Desert Tales"), "another language");
    assert!(test.page("/a/100/en").await.contains("/b/12/en"), "a book of the author");
    assert_eq!(test.redirect(&format!("/isbn/{isbn}")).await.1, "/b/12/en");

    let series = |field: &str, value: &str| {
        let series = json!({ "kind": "series", "id": 10 });
        with(with(change(field, "", value), series), english.clone())
    };
    let page = test.json("/edits/page?kind=series&id=10&language=en").await;
    let name = page["name"].as_str().unwrap();
    let renamed = with(series("name", "The Wizard Books"), json!({ "old": name }));
    let text = "Seven years at a school for wizards.";
    let (status, answer) =
        test.edit(EDIT_KEY, json!([renamed, series("summary", text)])).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    let page = test.page("/series/10/en").await;
    assert!(page.contains("<h1>The Wizard Books</h1>") && page.contains(text));

    assert_eq!(
        test.edit(EDIT_KEY, json!([change("merged_into", "", "12")])).await.0,
        422
    );
    let merge = with(change("merged_into", "", "12"), json!({ "id": 13 }));
    let (status, answer) = test.edit(EDIT_KEY, json!([merge])).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    assert_eq!(test.redirect("/b/13/en").await.1, "/b/12");
    assert!(!test.page("/s?q=foundation").await.contains("/b/13/"));
}

#[tokio::test(flavor = "multi_thread")]
async fn editions_move_to_the_book_they_belong_to() {
    let test = Test::with_key();
    let isbn = "9780747532699";
    let edition = |id: u32, field: &str, old: &str, value: &str| {
        json!({ "kind": "edition", "id": id, "edition": isbn, "field": field, "old": old,
            "value": value, "source": "https://library.example.com/1" })
    };
    let added = edition(12, "publisher", "", "Harbour Press");
    let (status, answer) = test.edit("", json!([added])).await;
    assert_eq!(status, 422);
    assert!(answer.to_string().contains("remove it there first"), "{answer}");

    let removed = edition(10, "isbn", isbn, "");
    let mut edits = vec![added, removed];
    for source in 0..11 {
        let mut tag = change("tag", "", &format!("Genre {source}"));
        tag["source"] = json!(format!("https://library.example.com/{source}"));
        edits.push(tag);
    }
    let (status, answer) = test.edit("", json!(edits)).await;
    assert_eq!(status, 200, "one batch with many sources: {answer}");
    let batch = test.queue().await["waiting"][0]["batch"].clone();
    let take =
        |index: usize| json!({ "batch": batch, "index": index, "edit": edits[index] });
    let (_, answer) = test.decide(json!({ "take": [take(0)] })).await;
    assert!(answer["errors"].to_string().contains("remove it there first"), "{answer}");
    let (_, answer) = test.decide(json!({ "take": [take(0), take(1)] })).await;
    assert_eq!(answer["taken"], 2, "{answer}");
    assert!(test.page("/b/12/en").await.contains(isbn));
    for page in ["/b/10/en", "/b/10/de"] {
        assert!(!test.page(page).await.contains(&format!("<td class=muted>{isbn}")));
    }
}

fn png() -> Vec<u8> {
    let image = image::RgbImage::from_fn(300, 450, |x, y| {
        image::Rgb([(x * 7 % 256) as u8, (y * 5 % 256) as u8, (x * y % 256) as u8])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn new_books_have_a_page_with_their_cover_once_accepted() {
    let test = Test::with_key();
    let hash = Sha256::digest(png());
    let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    let (token, counter) = test.puzzle("", &hash).await;
    let address = format!("/edits/image?token={token}&counter={counter}");
    let uploaded = test.editing("", &address, Some(png())).await;
    let uploaded: Value = serde_json::from_str(&uploaded.text).unwrap();
    let image = uploaded["image"].as_str().expect("image is kept").to_string();
    let shown = format!("/i/{image}/320.avif");
    assert_eq!(test.get(&shown).await.status, StatusCode::NOT_FOUND, "not yet");

    let field = |field: &str, value: &str| {
        json!({ "kind": "new", "id": 1, "field": field, "value": value,
            "source": "https://library.example.com/harbour" })
    };
    let title = field("title", "The Harbour");
    assert_eq!(test.edit("", json!([title])).await.0, 422, "no author");
    let known = [field("title", "Dune"), field("author", "Frank Herbert")];
    let known = json!([known[0], known[1], field("language", "en")]);
    assert!(test.edit("", known).await.1.to_string().contains("already"));

    let book = json!([
        title,
        field("author", "Frank Herbert"),
        field("language", "en"),
        field("cover", &image),
    ]);
    let (status, answer) = test.edit("", book).await;
    assert_eq!(status, 200, "{answer}");
    let waiting = test.queue().await["waiting"][0].clone();
    let edits = waiting["edits"].as_array().unwrap().iter().enumerate();
    let taken = edits.map(|(index, edit)| {
        json!({ "batch": waiting["batch"], "index": index, "edit": edit })
    });
    let taken: Vec<Value> = taken.collect();
    let (_, answer) = test.decide(json!({ "take": taken })).await;
    assert_eq!(answer["links"], json!(["/n/1001"]), "{answer}");
    let page = test.page("/n/1001").await;
    assert!(page.contains("<h1>The Harbour</h1>") && page.contains(&shown));
    let cover = test.get(&shown).await;
    assert_eq!(cover.header(header::CONTENT_TYPE), "image/avif");
    assert!(test.page("/s?q=harbour").await.contains("/n/1001"));
    assert_eq!(test.get("/n/1002").await.status, StatusCode::NOT_FOUND);

    let deleted =
        json!([{ "kind": "new", "id": 1001, "field": "deleted", "value": "yes" }]);
    assert_eq!(test.edit("", deleted.clone()).await.1["waiting"], true);
    assert_eq!(test.get("/n/1001").await.status, StatusCode::OK, "only suggested");
    let (status, answer) = test.edit(EDIT_KEY, deleted).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    assert_eq!(test.get("/n/1001").await.status, StatusCode::NOT_FOUND);
    assert!(!test.page("/s?q=harbour").await.contains("/n/1001"));
    let revert = json!({ "revert": [{ "batch": answer["batch"], "index": 0 }] });
    assert_eq!(test.decide(revert).await.1["undone"], 1);
    assert!(test.page("/n/1001").await.contains("The Harbour"), "back again");
}

#[tokio::test(flavor = "multi_thread")]
async fn accepted_images_replace_those_at_the_addresses_of_the_catalogue() {
    let test = Test::with_key();
    let hash = Sha256::digest(png());
    let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    let (token, counter) = test.puzzle(EDIT_KEY, &hash).await;
    let address = format!("/edits/image?token={token}&counter={counter}");
    let uploaded = test.editing(EDIT_KEY, &address, Some(png())).await;
    let uploaded: Value = serde_json::from_str(&uploaded.text).unwrap();
    let image = uploaded["image"].as_str().unwrap();
    let photo = |old: &str, value: &str| {
        let mut edit = change("photo", old, value);
        edit["kind"] = json!("author");
        edit["id"] = json!(100);
        edit
    };
    let edits = json!([change("cover", "", image), photo("", image)]);
    assert_eq!(test.edit(EDIT_KEY, edits).await.0, 200);
    test.reloaded().await;
    for address in ["/b/12/en/160.avif", "/b/12/en/640.avif", "/a/100/192.avif"] {
        let answer = test.get(address).await;
        assert_eq!(answer.status, StatusCode::OK, "{address}");
        assert!(!answer.header(header::CACHE_CONTROL).contains("immutable"));
    }
    assert_eq!(test.json("/api/v1/works/12").await["cover"], true);

    let none = json!([change("cover", image, "none"), photo(image, "none")]);
    assert_eq!(test.edit(EDIT_KEY, none).await.0, 200);
    test.reloaded().await;
    for address in ["/b/12/en/160.avif", "/a/100/192.avif"] {
        assert_eq!(test.get(address).await.status, StatusCode::NOT_FOUND, "{address}");
    }
}

fn new(field: &str, value: &str) -> Value {
    json!({ "kind": "new", "id": 1, "field": field, "value": value,
        "source": "https://library.example.com/harbour" })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_answers_as_edited() {
    let test = Test::with_key();
    let mut translation = change("title_translation", "", "Wüstenplanet Arrakis");
    translation["detail"] = json!("de");
    let year = test.json("/api/v1/works/12").await["year"].to_string();
    let edits = json!([
        change("title", "Dune", "Sandworms Rising"),
        change("first_published", &year, "1987"),
        translation,
    ]);
    let (status, answer) = test.edit(EDIT_KEY, edits).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    for address in [
        "search?q=sandworms",
        "search?q=dune",
        "search?q=sandworms+rising+herbert",
        "search?q=w%C3%BCstenplanet+arrakis",
        "search?year_from=1987&year_to=1987&language=en",
        "catalogue/en?year_from=1987&year_to=1987",
        "works?ids=12",
    ] {
        let found = test.json(&format!("/api/v1/{address}")).await;
        let book = &found["results"][0];
        assert_eq!((&book["id"], &book["year"]), (&json!(12), &json!(1987)), "{address}");
        assert_eq!(book["title"], "Sandworms Rising", "{address}");
    }
    let work = test.json("/api/v1/works/12").await;
    assert_eq!(
        (&work["year"], &work["title"]),
        (&json!(1987), &json!("Sandworms Rising"))
    );
    assert!(!test.ids("/api/v1/search?year_to=1970&language=en").await.contains(&12));
    let suggested = test.json("/api/v1/suggest?q=sandworms+ris").await;
    assert_eq!(suggested["suggestions"][0]["label"], "Sandworms Rising");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_answers_one_record_for_duplicates() {
    let test = Test::with_key();
    let merge = |kind: &str, id: u32, into: &str| {
        json!({ "kind": kind, "id": id, "field": "merged_into", "value": into,
            "source": "https://library.example.com/1" })
    };
    let total = test.json("/api/v1/catalogue/en").await["total"].as_u64().unwrap();
    let edits = json!([merge("work", 13, "12"), merge("author", 102, "101")]);
    let (status, answer) = test.edit(EDIT_KEY, edits).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    for (address, target) in [
        ("works/13?language=en", "works/12?language=en"),
        ("similar/13", "similar/12"),
        ("authors/102", "authors/101"),
        ("authors/102/works?limit=5", "authors/101/works?limit=5"),
    ] {
        let target = (301, format!("/api/v1/{target}"));
        assert_eq!(test.redirect(&format!("/api/v1/{address}")).await, target);
    }
    for address in ["search?q=foundation", "catalogue/en", "authors/101/works"] {
        let found = test.ids(&format!("/api/v1/{address}")).await;
        assert!(!found.contains(&13), "{address}");
    }
    assert_eq!(test.ids("/api/v1/works?ids=13").await, [12]);
    assert_eq!(test.json("/api/v1/catalogue/en").await["total"], total - 1);
    let author = test.json("/api/v1/authors/101").await;
    let works = test.json("/api/v1/authors/101/works").await;
    assert_eq!(author["work_count"], works["total"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_has_books_that_visitors_added() {
    let test = Test::with_key();
    let isbn = "9783161484100";
    let book = json!([
        new("title", "The Harbour"),
        new("author", "Frank Herbert"),
        new("language", "en"),
        new("first_published", "1971"),
        new("isbn", isbn),
        new("summary", "A keeper waits for the last ship of the year."),
    ]);
    let (status, answer) = test.edit(EDIT_KEY, book).await;
    assert_eq!(status, 200, "{answer}");
    test.reloaded().await;
    let id = 4_000_001_001_u64;
    let herbert = test.json("/api/v1/works/12").await["authors"][0]["id"].clone();
    for address in [
        "search?q=harbour".to_string(),
        "search?q=the+harbour+herbert&language=en&year_from=1971".to_string(),
        format!("search?q={isbn}"),
        format!("authors/{herbert}/works?sort=newest"),
        format!("works?ids={id}"),
    ] {
        let found = test.ids(&format!("/api/v1/{address}")).await;
        assert!(found.contains(&id), "{address}");
    }
    assert!(!test.ids("/api/v1/search?q=harbour&language=de").await.contains(&id));
    assert_eq!(test.json(&format!("/api/v1/isbn/{isbn}")).await["book"]["id"], id);
    let work = test.json(&format!("/api/v1/works/{id}")).await;
    assert_eq!((&work["title"], &work["year"]), (&json!("The Harbour"), &json!(1971)));
    assert_eq!((&work["authors"][0]["id"], &work["isbns"][0]), (&herbert, &json!(isbn)));
    assert_eq!(test.redirect(&format!("/b/{id}/en")).await.1, "/n/1001");
    let spec = fs::read_to_string("static/openapi.json").unwrap();
    let spec: Value = serde_json::from_str(&spec).unwrap();
    let schema = json!({ "$ref": "#/components/schemas/Work" });
    assert_eq!(mismatch(&spec, &schema, &work, "work"), None);
}

#[tokio::test]
async fn researched_years_and_isbns_are_found() {
    let year = |id: u32, year: u32| {
        let value = year.to_string();
        json!({ "kind": "work", "id": id.to_string(), "field": "first_published",
            "value": value, "year": year })
    };
    let facts = format!("{}\n{}\n", year(12, 1963), year(10, 2777));
    let test = Test::start(Test::prepare(&[CATALOGUE], &facts));
    assert_eq!(test.json("/api/v1/works/10").await["year"], 1997, "no such year");
    assert_eq!(test.json("/api/v1/works/12").await["year"], 1963);
    assert_eq!(test.ids("/api/v1/search?year_from=1963&year_to=1963").await, [12]);
    assert!(test.page("/s?q=dune").await.contains("1963"));
    assert_eq!(test.ids("/api/v1/search?q=978-0-7475-3269-9").await, [10]);
}

#[tokio::test(flavor = "multi_thread")]
async fn single_changes_of_a_batch_can_be_undone() {
    let test = Test::with_key();
    let edits = json!([
        change("main_character", "", "Emil Falk"),
        change("main_character", "", "Olaf Dahl"),
    ]);
    assert_eq!(test.edit(EDIT_KEY, edits).await.0, 200);
    test.reloaded().await;
    let address = "/edits/history?kind=work&id=12";
    let closed = test.editing("", address, None).await;
    assert_eq!(closed.status, StatusCode::FORBIDDEN);
    let history = test.editing(EDIT_KEY, address, None).await;
    let history: Value = serde_json::from_str(&history.text).unwrap();
    let latest = &history["changes"][0];
    assert_eq!((&latest["value"], &latest["index"]), (&json!("Olaf Dahl"), &json!(1)));

    let place = json!({ "batch": latest["batch"], "index": latest["index"] });
    assert_eq!(test.decide(json!({ "revert": [place] })).await.1["undone"], 1);
    let page = test.page("/b/12/en").await;
    assert!(page.contains("Emil Falk") && !page.contains("Olaf Dahl"));
}

#[tokio::test]
async fn edits_are_escaped_and_undone_by_command() {
    let directory = Test::prepare(&[CATALOGUE], FACTS);
    let line = |batch: &str, value: &str| {
        let fact = json!({ "batch": batch, "editor": "e1", "added": 1, "kind": "work",
            "id": 12, "field": "main_character", "value": value });
        format!("{fact}\n")
    };
    let log = directory.join("data/edits.jsonl");
    fs::write(&log, line("b1", "Mira <i>Tollander</i>") + &line("b2", "Emil Falk"))
        .unwrap();
    assert_eq!(crate::undo_edits(&directory.join("data"), "b2").unwrap(), 1);
    let test = Test::start(directory);
    let page = test.page("/b/12/en").await;
    assert!(page.contains("Mira &#60;i&#62;Tollander"));
    assert!(!page.contains("Emil Falk"));
    assert_eq!(fs::read_to_string(log).unwrap().lines().count(), 3, "the log keeps all");
}
