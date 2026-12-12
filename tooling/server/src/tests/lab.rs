use super::*;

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

pub fn lab_fixture() -> Vec<String> {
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

pub fn app_with_lab(lines: &[String]) -> (Router, Arc<App>) {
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
    let uncounted = lab_line("work", 12, "page_count", "0", Default::default());
    assert!(crate::lab::load(&lab_file(&[uncounted])).unwrap().work(12).is_empty());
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
    assert_eq!(
        (dune["pages"].clone(), dune["audience"].as_str()),
        (412.into(), Some("adult"))
    );
    let stone = json(&app, "/api/v1/works/10").await;
    assert_eq!(stone["related"][0]["relation"], "sequel");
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
async fn book_pages_list_only_bookstores_with_fresh_prices() {
    let mut lines = lab_fixture();
    lines.push(price_line("Barnes & Noble", "USD", 2));
    lines.push(price_line("Waterstones", "GBP", 40));
    lines.push(price_line("Powell's", "dollars", 1));
    let (app, shared) = app_with_lab(&lines);
    assert_eq!(shared.lab().prices(10).len(), 2);
    let stone = page(&app, "/b/10").await;
    let buy = stone.split("<p class=buy>").nth(1).unwrap().split("</p>").next().unwrap();
    assert!(
        buy.contains(&format!("href=\"https://www.store.example/book/{STONE_ISBN}\""))
    );
    assert!(buy.contains("Barnes &#38; Noble</a> <small>12.50 USD ("));
    assert!(!buy.contains("bookshop.org") && !buy.contains("waterstones.com"));
    assert!(!buy.contains("GBP") && !buy.contains("dollars"));
    let german = page(&app, "/b/10/de").await;
    assert!(!german.contains("<p class=buy>"));
    let api = json(&app, "/api/v1/works/10").await;
    assert_eq!(api["isbns"][0], STONE_ISBN);
    let stores = api["buy"].as_array().unwrap();
    assert_eq!(stores.len(), 1);
    assert_eq!(stores[0]["store"], "Barnes & Noble");
    assert_eq!(stores[0]["price"]["amount"], "12.50");
    assert_eq!(stores[0]["price"]["currency"], "USD");
    let german = json(&app, "/api/v1/works/10?language=de").await;
    assert!(german.get("buy").is_none_or(|buy| buy.as_array().unwrap().is_empty()));
}
