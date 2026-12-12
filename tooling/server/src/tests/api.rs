use super::*;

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
    assert_eq!(stone["cover"], true);
    assert_eq!(
        (stone["series"]["next"].clone(), stone["series"]["previous"].is_null()),
        (11.into(), true)
    );
    assert_eq!(stone["stats"]["readers"], 12_345);
    assert_eq!(json(&app, "/api/v1/works/11").await["series"]["previous"], 10);
    assert!(json(&app, "/api/v1/works/12").await.get("cover").is_some());
    assert!(json(&app, "/api/v1/works/13").await.get("cover").is_none());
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
async fn totals_count_the_books_the_filters_leave() {
    let app = app();
    for (list, whole) in [("authors/100/works", 4), ("catalogue/en", 0)] {
        let unfiltered = json(&app, &format!("/api/v1/{list}")).await;
        assert!(unfiltered["total"].as_u64().unwrap() >= whole);
        for filter in ["cover=true", "cover=false", "year_to=1998", "tag=no-such-tag"] {
            let found = json(&app, &format!("/api/v1/{list}?{filter}&limit=50")).await;
            assert_eq!(found["total"], ids(&found).len(), "{list} {filter}");
            assert!(found["total"].as_u64() < unfiltered["total"].as_u64(), "{filter}");
        }
    }
    let german = json(&app, "/api/v1/authors/100/works?language=de").await;
    let books = german["results"].as_array().unwrap();
    assert!(!books.is_empty() && books.iter().all(|book| book["language"] == "de"));
    assert_eq!(german["total"], books.len());
    assert!(books.len() < 4);
    let first = json(&app, "/api/v1/authors/100/works?year_to=2010&limit=1").await;
    let all = json(&app, "/api/v1/authors/100/works?year_to=2010").await;
    assert_eq!(first["total"], all["total"]);
}

#[tokio::test]
async fn authors_and_series_can_be_searched_and_listed() {
    let app = app();
    let herbert = json(&app, "/api/v1/authors?q=herbert").await;
    assert_eq!(herbert["results"][0]["id"], 101);
    assert_eq!(herbert["results"][0]["works"], 1);
    assert_eq!(json(&app, "/api/v1/authors/100").await["work_count"], 4);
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
    assert_eq!(series["works"][1]["position"], 2);
    let german = json(&app, "/api/v1/series/10?language=de").await;
    assert_eq!(german["name"], "Harry-Potter-Reihe");
}

#[tokio::test]
async fn isbns_are_checked_converted_and_looked_up_in_batches() {
    let app = app();
    let stone = json(&app, &format!("/api/v1/isbn/{STONE_ISBN}")).await;
    assert_eq!(stone["isbn"], STONE_ISBN);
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
    assert_eq!(batch["results"][0]["book"]["id"], 10);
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
    assert_eq!(json(&app, "/api/v1/tags").await, tags);
    assert_eq!(
        json(&app, "/api/v1/tags?language=xx").await["error"]["code"],
        "invalid_parameter"
    );
    assert_eq!(
        json(&app, "/api/v1/tags?language=fr").await["error"]["code"],
        "not_found"
    );
}

#[tokio::test]
async fn browsing_lists_every_work_once() {
    let browsed = ids(&json(&app(), "/api/v1/search?tag=fantasy").await);
    let unique: std::collections::HashSet<_> = browsed.iter().collect();
    assert_eq!(unique.len(), browsed.len(), "{browsed:?}");
}

#[tokio::test]
async fn old_ids_keep_the_request_they_came_with() {
    let app = app();
    let (status, target) = redirect(&app, "/api/v1/similar/9?language=en&limit=1").await;
    assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(target, "/api/v1/similar/12?language=en&limit=1");
    let (status, target) = redirect(&app, "/api/v1/series/5?language=de").await;
    assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(target, "/api/v1/series/10?language=de");
}

#[tokio::test]
async fn names_are_searched_in_one_language() {
    let app = app();
    let german = json(&app, "/api/v1/series?q=harry&language=de").await;
    assert_eq!(german["results"][0]["name"], "Harry-Potter-Reihe");
    let suggested = json(&app, "/api/v1/suggest?q=harry&language=de").await;
    let suggestions = suggested["suggestions"].as_array().unwrap();
    let works: Vec<_> = suggestions.iter().filter(|s| s["kind"] == "work").collect();
    assert!(!works.is_empty() && works.iter().all(|work| work["language"] == "de"));
    assert_eq!(works[0]["id"], 10);
    let invalid = json(&app, "/api/v1/suggest?q=harry&language=xx").await;
    assert_eq!(invalid["error"]["code"], "invalid_parameter");
}

#[tokio::test]
async fn editions_name_their_binding() {
    let stone = json(&app(), "/api/v1/works/10").await;
    assert_eq!(stone["editions"][0]["formats"], serde_json::json!(["hardcover"]));
}

#[tokio::test]
async fn every_listed_book_carries_its_ratings() {
    let app = app();
    let found = json(&app, "/api/v1/search?q=harry&limit=1").await;
    let expected = serde_json::json!(
        {"readers": 12345, "ratings": 1500, "rating": 4.45, "editions": 34}
    );
    assert_eq!(found["results"][0]["stats"], expected);
    assert!(json(&app, "/api/v1/works/12").await.get("stats").is_none());
}

#[tokio::test]
async fn catalogues_can_be_sorted() {
    let app = app();
    let sorted = async |sort: &str| {
        ids(&json(&app, &format!("/api/v1/catalogue/en?sort={sort}&limit=2")).await)
    };
    assert_eq!(sorted("popular").await, [10, 12]);
    assert_eq!(sorted("title").await, [12, 13]);
    assert_eq!(sorted("year").await, [12, 10]);
    assert_eq!(sorted("newest").await, [10, 12]);
    assert_eq!(sorted("rating").await[0], 10);
    let invalid = json(&app, "/api/v1/catalogue/en?sort=size").await;
    assert_eq!(invalid["error"]["code"], "invalid_parameter");
}

#[tokio::test]
async fn long_lists_are_bounded_by_their_last_book() {
    let app = app();
    let long = json(&app, "/api/v1/catalogue/en?limit=250&page=10").await;
    assert_eq!(long["results"], serde_json::json!([]));
    for invalid in ["limit=251", "limit=250&page=11", "limit=0", "page=51"] {
        let found = json(&app, &format!("/api/v1/catalogue/en?{invalid}")).await;
        assert_eq!(found["error"]["code"], "invalid_parameter", "{invalid}");
    }
}

#[test]
fn covers_answer_to_the_shared_work_id() {
    let library = Library::open(database()).unwrap();
    for id in [10, GERMAN_STONE] {
        let member = library.edition(id, "de").unwrap();
        assert_eq!((member.work, library.code(member)), (GERMAN_STONE, "de"));
    }
    assert!(library.edition(10, "xx").is_none());
}
