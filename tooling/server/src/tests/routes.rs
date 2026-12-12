use super::*;
use serde_json::Value;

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
    for asset in [assets::SWAGGER_STYLE, assets::SWAGGER_BUNDLE, assets::SCRIPT] {
        assert!(page.contains(asset), "{asset}");
        assert_eq!(send(&app, get(asset)).await.status(), StatusCode::OK);
    }
    assert!(!page.contains("src=http") && !page.contains("stylesheet href=http"));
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

fn assert_matches(spec: &Value, schema: &Value, value: &Value, at: &str) {
    if let Some(name) = schema["$ref"].as_str() {
        let pointer = name.trim_start_matches('#');
        return assert_matches(spec, spec.pointer(pointer).expect(name), value, at);
    }
    if let Some(items) = value.as_array() {
        assert_eq!(schema["type"], "array", "{at}");
        return items
            .iter()
            .for_each(|item| assert_matches(spec, &schema["items"], item, at));
    }
    let Some(fields) = value.as_object() else {
        let kind = match value {
            Value::String(_) => "string",
            Value::Bool(_) => "boolean",
            _ if value.is_u64() && schema["type"] == "integer" => "integer",
            Value::Number(_) => "number",
            _ => "null",
        };
        return assert_eq!(schema["type"], kind, "{at}");
    };
    let (properties, required) = fields_of(spec, schema);
    for name in required {
        assert!(fields.contains_key(&name), "{at} lacks {name}");
    }
    for (name, field) in fields {
        let known = properties.get(name);
        let known = known.unwrap_or_else(|| panic!("{at}.{name} is undocumented"));
        assert_matches(spec, known, field, &format!("{at}.{name}"));
    }
}

fn fields_of(spec: &Value, schema: &Value) -> (BTreeMap<String, Value>, Vec<String>) {
    if let Some(name) = schema["$ref"].as_str() {
        return fields_of(spec, spec.pointer(name.trim_start_matches('#')).expect(name));
    }
    if let Some(parts) = schema["allOf"].as_array() {
        let mut merged = (BTreeMap::new(), Vec::new());
        for (properties, required) in parts.iter().map(|part| fields_of(spec, part)) {
            merged.0.extend(properties);
            merged.1.extend(required);
        }
        return merged;
    }
    let properties = serde_json::from_value(schema["properties"].clone()).unwrap();
    (properties, serde_json::from_value(schema["required"].clone()).unwrap_or_default())
}

#[tokio::test]
async fn every_answer_matches_its_documented_schema() {
    let (app, _) = lab::app_with_lab(&lab::lab_fixture());
    let spec = json(&app, "/openapi.json").await;
    let answers = [
        ("search", "search?q=harry"),
        ("suggest", "suggest?q=harry"),
        ("works", "works?ids=10,999"),
        ("works/{id}", "works/10"),
        ("works/{id}", "works/12"),
        ("works/{id}", "works/13"),
        ("similar/{id}", "similar/12"),
        ("recommend", "recommend?ids=12"),
        ("random", "random"),
        ("authors", "authors?q=rowling"),
        ("authors/{id}", "authors/100"),
        ("authors/{id}/works", "authors/100/works"),
        ("series", "series?q=harry"),
        ("series/{id}", "series/10"),
        ("isbn", "isbn?isbns=0747532699,9780306406157,abc"),
        ("isbn/{isbn}", "isbn/0747532699"),
        ("isbn/{isbn}/check", "isbn/0747532699/check"),
        ("languages", "languages"),
        ("tags", "tags"),
        ("catalogue/{language}", "catalogue/en"),
    ];
    for (path, uri) in answers {
        let answer = &spec["paths"][format!("/api/v1/{path}")]["get"]["responses"]["200"];
        let schema = &answer["content"]["application/json"]["schema"];
        let found = json(&app, &format!("/api/v1/{uri}")).await;
        assert_matches(&spec, schema, &found, uri);
    }
    let example = |path: &str| {
        &spec["paths"][path]["get"]["responses"]["200"]["content"]["application/json"]
    };
    for path in spec["paths"].as_object().unwrap().keys() {
        let content = example(path);
        if path.starts_with("/api/v1/") {
            assert_matches(&spec, &content["schema"], &content["example"], path);
        }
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
        assert!(text_of(response).await.contains("This book is not on the shelf"));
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
    for client in ["pip install", "npm install", "go get", "cargo add", "gem install"] {
        assert!(api.contains(client), "{client}");
    }
    assert!(api.contains("https://github.com/tn3w/bookinfo/issues/new"));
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
async fn missing_pages_show_the_empty_shelf_uncached() {
    let app = app();
    let response = send(&app, get("/nowhere")).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(header_of(&response, header::CACHE_CONTROL), "no-store");
    let html = text_of(response).await;
    assert_eq!(html.matches("<main").count(), 1);
    assert!(html.contains(&format!("<img src={} ", assets::MISSING_WIDE)));
    for image in
        [assets::MISSING_TALL, assets::MISSING_DARK_WIDE, assets::MISSING_DARK_TALL]
    {
        assert!(html.contains(&format!("srcset={image} ")), "{image}");
    }
    assert!(html.contains("alt=\"The library shelf with one book missing"));
    assert!(html.contains("<a href=/>") && html.contains("role=search"));
    let image = send(&app, get(assets::MISSING_WIDE)).await;
    assert_eq!(image.headers()[header::CONTENT_TYPE], "image/avif");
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
    assert_eq!(stone["cover"], true);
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
    let dune = dune.as_object().unwrap();
    for empty in ["series", "editions", "original_title", "translated"] {
        assert!(!dune.contains_key(empty), "{empty}");
    }
    let rowling = json(&app, "/api/v1/authors/100").await;
    assert_eq!(rowling["name"], "J. K. Rowling");
    assert_eq!(rowling["bio"], "British author of the Harry Potter books.");
    let series = json(&app, "/api/v1/series/10").await;
    assert_eq!(series["works"][1]["id"], 11);
    assert_eq!(series["works"][2]["position"], 3);
    assert_eq!(json(&app, "/api/v1/series/12").await["name"], "Sandvärlden");
    assert_eq!(json(&app, "/api/v1/series/999").await["error"]["code"], "not_found");
    let isbn = json(&app, "/api/v1/isbn/978-0-7475-3269-9").await;
    assert_eq!(
        (isbn["book"]["id"].clone(), isbn["isbn"].clone()),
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
  { kind: 'work', id: 7, language: 'en', label: 'Dune', author: 'Frank Herbert' },
  { kind: 'author', id: 101, label: 'Frank Herbert' },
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
