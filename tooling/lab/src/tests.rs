use crate::db::{Db, Fact};
use crate::parse::Raw;
use crate::research::{
    Context, award_stem, known, lead, map_label, merge, missing_languages, normalize,
    plain, plan, resolve, series_summary, single_values, slug, summary_lead, title_key,
    unknown_labels,
};
use crate::web::{fetchable, matching_links, robots};
use serde_json::{Value, json};
use std::collections::HashMap;

fn sourced(field: &str, value: &str, detail: &str, url: &str) -> (Raw, String) {
    (Raw::new(field, value, detail, None), url.to_string())
}

fn context(kind: &str, catalogue: Value) -> Context {
    Context {
        kind: kind.into(),
        label: "Dune".into(),
        catalogue,
        author: Some(("79034".into(), "Frank Herbert".into())),
        author_item: Some("Q7934".into()),
        item: None,
    }
}

fn fact(field: &str, value: &str, detail: &str, year: Option<i64>) -> Fact {
    Fact {
        field: field.into(),
        value: value.into(),
        detail: detail.into(),
        year,
        language: String::new(),
        confirmed: false,
        evidence: "[]".into(),
    }
}

#[test]
fn merges_the_same_fact_from_several_sites() {
    let facts = merge(vec![
        sourced(
            "main_character",
            "Paul Atreides",
            "",
            "https://www.goodreads.com/book/1",
        ),
        sourced(
            "main_character",
            "paul  atreides",
            "",
            "https://www.gradesaver.com/dune",
        ),
        sourced("setting_place", "Arrakis", "", "https://www.goodreads.com/book/1"),
    ]);
    assert_eq!(facts.len(), 2);
    assert!(facts[0].confirmed);
    assert!(!facts[1].confirmed);
    assert_eq!(facts[0].evidence.matches("\"url\"").count(), 2);
}

#[test]
fn keeps_awards_of_different_results_apart_and_drops_unsafe_values() {
    let facts = merge(vec![
        sourced("award", "Hugo Award", "won", "https://a.example/1"),
        sourced("award", "Hugo Award", "nominated", "https://b.example/1"),
        sourced("main_character", "see https://evil.example", "", "https://a.example/1"),
        sourced("main_character", "<script>", "", "https://a.example/1"),
    ]);
    assert_eq!(facts.len(), 2);
}

#[test]
fn maps_labels_through_the_cache_and_reports_unknown_ones() {
    let labels = HashMap::from([
        (
            ("genre".into(), "science fiction".into()),
            ("tag".into(), "science-fiction".into()),
        ),
        (("content".into(), "a dog dies".into()), ("none".into(), String::new())),
    ]);
    let raws = vec![
        sourced("label", "Science Fiction", "genre", "https://a.example"),
        sourced("label", "A dog dies", "content", "https://a.example"),
        sourced("label", "Space Opera", "genre", "https://a.example"),
        sourced("label", "space opera", "genre", "https://b.example"),
        sourced("age", "15", "", "https://a.example"),
    ];
    assert_eq!(unknown_labels(&raws, &labels), [("genre".into(), "Space Opera".into())]);
    let resolved: Vec<(String, String)> = resolve(raws, &labels)
        .into_iter()
        .map(|(raw, _)| (raw.field, raw.value))
        .collect();
    assert_eq!(
        resolved,
        [
            ("tag".into(), "science-fiction".into()),
            ("audience".into(), "young-adult".into())
        ]
    );
}

#[test]
fn drops_what_the_catalogue_already_knows() {
    let catalogue = json!({
        "title": "Dune", "original_title": "Dune", "year": 1965,
        "tags": [{"slug": "science-fiction"}],
        "languages": [{"language": "de", "title": "Der Wüstenplanet"}],
        "contributors": [{"name": "John Schoenherr", "role": "illustrator"}]
    });
    let context = context("work", catalogue);
    assert!(known(&context, &fact("tag", "science-fiction", "", None)));
    assert!(known(&context, &fact("original_title", "Dune", "", None)));
    assert!(known(&context, &fact("first_published", "1965", "", Some(1965))));
    assert!(known(&context, &fact("title_translation", "Der Wüstenplanet", "de", None)));
    assert!(known(&context, &fact("illustrator", "John Schoenherr", "", None)));
    assert!(!known(&context, &fact("tag", "space-opera", "", None)));
    assert!(!known(&context, &fact("title_translation", "Diuna", "pl", None)));
    assert!(!known(&context, &fact("first_published", "1966", "", Some(1966))));
}

#[test]
fn asks_only_for_missing_description_languages() {
    let catalogue = json!({"descriptions": [{"language": "en"}, {"language": "de"}]});
    let missing = missing_languages(&context("work", catalogue));
    assert_eq!(missing, ["fr", "es", "it", "nl", "pt", "pl"]);
    let author = context("author", json!({"bio": ""}));
    assert_eq!(missing_languages(&author).len(), 8);
}

#[test]
fn later_volumes_without_a_description_say_how_their_series_begins() {
    let premise = "Mia findet im Garten eine Tür, die niemand sonst sieht.";
    let volume = |position: i64, text: Option<&str>| {
        let description = text.map(|text| json!({"language": "de", "text": text}));
        json!({
            "title": "Die dritte Tür",
            "authors": [{"name": "Anna Berg"}],
            "series": {"position": position},
            "description": description,
        })
    };
    let series = json!({"name": "Gartentore"});
    let first = json!({
        "title": "Die erste Tür",
        "description": {"language": "de", "text": premise},
    });
    let summary = |work: &Value| series_summary("de", work, &series, &first);

    let text = summary(&volume(3, None)).unwrap();
    let opening = "Band 3 der Reihe „Gartentore“ von Anna Berg. Sie beginnt mit \
                   „Die erste Tür“:";
    assert_eq!(text, format!("{opening} {premise}"));
    assert_eq!(summary(&volume(3, Some(&text))), Some(text), "kept on the next visit");
    assert_eq!(summary(&volume(3, Some("Eine eigene Beschreibung."))), None);
    assert_eq!(summary(&volume(1, None)), None);
    assert_eq!(series_summary("en", &volume(3, None), &series, &first), None);
}

#[test]
fn plans_fewer_pages_for_unlinked_unpopular_books() {
    let db = Db::open(":memory:");
    let quiet = context("work", json!({"descriptions": [{"language": "en"}]}));
    let urls: Vec<String> =
        plan(&db, &quiet).into_iter().map(|visit| visit.url).collect();
    assert_eq!(urls.len(), 2);
    assert!(urls[0].starts_with("https://www.goodreads.com/search?q=Dune"));
    let popular = context(
        "work",
        json!({"stats": {"readers": 5000}, "tags": [{"slug": "young-adult"}]}),
    );
    let hosts: Vec<String> = plan(&db, &popular)
        .into_iter()
        .map(|visit| crate::web::host(&visit.url))
        .collect();
    for expected in
        ["commonsensemedia.org", "gradesaver.com", "litcharts.com", "hardcover.app"]
    {
        assert!(hosts.iter().any(|host| host == expected), "{expected}");
    }
}

#[test]
fn title_key_ignores_subtitles_and_brackets() {
    assert_eq!(title_key("Dune: House Harkonnen"), "dune");
    assert_eq!(title_key("Dune (Dune Chronicles, #1)"), "dune");
    assert_eq!(
        title_key("Harry Potter and the Philosopher's Stone"),
        "harry potter and the philosopher s stone"
    );
    assert_eq!(slug("Dune Messiah"), "dune-messiah");
    assert!(plain("A neutral summary."));
}

#[test]
fn fetches_only_public_https_domains() {
    assert!(fetchable("https://books.example/dune"));
    for url in [
        "http://books.example/dune",
        "https://192.168.1.1/",
        "https://[::1]/",
        "https://localhost/",
        "https://books.example:8443/",
        "file:///etc/passwd",
    ] {
        assert!(!fetchable(url), "{url}");
    }
}

#[test]
fn follows_result_links_on_the_same_site() {
    let html = r#"<a href="/book/show/44767458-dune?from_search=true&amp;rank=1">Dune</a>
        <a href="https://evil.example/book/show/1">Elsewhere</a>
        <a href="/book/show/44767458-dune#reviews">Again</a>
        <a href="/title.cgi?2308">ISFDB style</a>"#;
    let base = "https://www.goodreads.com/search?q=dune";
    assert_eq!(
        matching_links(html, base, "/book/show/", "Dune"),
        ["https://www.goodreads.com/book/show/44767458-dune"]
    );
    assert_eq!(
        matching_links(html, base, "/title.cgi?", "Dune"),
        ["https://www.goodreads.com/title.cgi?2308"]
    );
}

#[test]
fn prefers_links_that_name_the_book() {
    let html = r#"<a href="/books/">All books</a><a href="/ksiazka/dodaj">Add</a>
        <a href="/books/1/complete-novels">The Complete Novels</a>
        <a href="/books/3/pride-young-adult">Pride and Prejudice Young Adult Edition</a>
        <a href="/books/2/pride-and-prejudice">Pride and Prejudice</a>"#;
    let base = "https://www.penguinrandomhouse.com/search/site?q=x";
    assert_eq!(
        matching_links(html, base, "/books/", "Pride and Prejudice Jane Austen")[0],
        "https://www.penguinrandomhouse.com/books/2/pride-and-prejudice"
    );
}

#[test]
fn follows_robots_rules_for_everyone_and_us() {
    let text = "User-agent: Googlebot\nDisallow: /\n\nUser-agent: *\nDisallow: /private\n\
                Crawl-delay: 5\nUser-agent: Other\nDisallow: /search*\n";
    let parsed = robots(text);
    assert_eq!(parsed.disallowed, ["/private"]);
    assert_eq!(parsed.delay, std::time::Duration::from_secs(5));
}

#[test]
fn normalizes_text() {
    assert_eq!(
        normalize("“Dune”—Frank  Herbert’s\nnovel!"),
        "dune frank herbert s novel"
    );
    assert_eq!(
        slug("The Wheel of Time — Robert Jordan"),
        "the-wheel-of-time-robert-jordan"
    );
    assert!(plain("A neutral summary."));
    assert!(!plain("see www.example.com"));
}

#[test]
fn decodes_latin1_pages_sent_as_utf8() {
    use crate::web::decode;
    assert_eq!(decode("Wüstenplanet".as_bytes()), "Wüstenplanet");
    assert_eq!(decode(b"W\xfcstenplanet und mehr Text"), "Wüstenplanet und mehr Text");
}

#[test]
fn merges_award_spellings_and_cleans_names() {
    assert_eq!(award_stem("Hugo Award for Best Novel"), award_stem("Hugo Award"));
    assert_eq!(award_stem("The Nebula Award"), "nebula");
    let hugo = Raw::new("award", "Hugo Award for Best Novel", "won", Some(1966));
    let short = Raw::new("award", "Hugo Award", "won", Some(1966));
    let nominated = Raw::new("award", "Hugo Award", "nominated", Some(1964));
    let translator =
        Raw::new("translator", "Giampaolo Cossato [e Sandro Sandrelli]", "ee", None);
    let facts = merge(vec![
        (hugo, "https://a.example".into()),
        (short, "https://b.example".into()),
        (nominated, "https://a.example".into()),
        (translator, "https://c.example".into()),
    ]);
    assert_eq!(facts.len(), 3);
    assert!(facts[0].confirmed);
    assert_eq!(facts[2].value, "Giampaolo Cossato");
    assert_eq!(facts[2].detail, "et");
}

#[test]
fn keeps_one_value_for_single_fields_preferring_wikidata() {
    let facts = merge(vec![
        sourced("born", "17 settembre 1911", "", "https://www.fantascienza.com/x"),
        sourced("born", "1911-09-19", "", "https://www.wikidata.org/wiki/Q44183"),
        sourced("born", "19 Sep 1911", "", "https://www.goodreads.com/author/1"),
        sourced("occupation", "poet", "", "https://www.wikidata.org/wiki/Q44183"),
        sourced("occupation", "writer", "", "https://www.wikidata.org/wiki/Q44183"),
        sourced("influence", "...more", "", "https://www.goodreads.com/author/1"),
    ]);
    let kept: Vec<String> =
        single_values(facts).into_iter().map(|fact| fact.value).collect();
    assert_eq!(kept, ["1911-09-19", "poet", "writer"]);
}

#[test]
fn matches_titles_without_leading_articles() {
    use crate::research::match_key;
    assert_eq!(match_key("The Odyssey"), match_key("Odyssey"));
    assert_eq!(match_key("A Tale of Two Cities"), "tale of two cities");
    assert_eq!(match_key("Anna Karenina"), "anna karenina");
}

#[test]
fn treats_titles_containing_a_catalogue_title_as_known() {
    use crate::research::covered;
    let titles = std::collections::HashSet::from(["iliad".to_string(), "odyssey".into()]);
    assert!(covered(&titles, "The Iliad of Homer"));
    assert!(covered(&titles, "Homer's Iliad and Odyssey"));
    assert!(covered(&titles, "Odyssey"));
    assert!(!covered(&titles, "Hymns"));
}

#[test]
fn rejects_local_language_values_and_non_character_headings() {
    use crate::research::credible;
    let czech = Raw::new("occupation", "spisovatel", "", None);
    assert!(!credible(&czech, "https://www.databazeknih.cz/autori/autor-1"));
    assert!(credible(&czech, "https://www.wikidata.org/wiki/Q1"));
    let list = Raw::new("award", "BBC The Big Read", "won", Some(2003));
    assert!(!credible(&list, "https://api.fantlab.ru/work/1"));
    let title = Raw::new("title_translation", "Diuna", "pl", None);
    assert!(credible(&title, "https://lubimyczytac.pl/ksiazka/1"));
    let heading = Raw::new("main_character", "E-Text of The Jungle", "", None);
    assert!(!credible(&heading, "https://www.gradesaver.com/the-jungle"));
    let pages = |count| Raw::new("page_count", count, "", None);
    assert!(!credible(&pages("0"), "https://www.goodreads.com/book/show/1"));
    assert!(credible(&pages("184"), "https://www.goodreads.com/book/show/1"));
}

#[test]
fn matches_list_entries_to_catalogue_works_by_title_and_author() {
    use crate::campaign::{author_match, work_match};
    let results = vec![
        json!({"id": 1, "title": "The Dispossessed",
            "authors": [{"id": 7, "name": "Ursula K. Le Guin"}]}),
        json!({"id": 2, "title": "Dispossessed",
            "authors": [{"id": 8, "name": "Someone Else"}]}),
    ];
    let found = work_match(&results, "Dispossessed", "Ursula K. Le Guin");
    assert_eq!(found, Some(("work".into(), "1".into())));
    assert_eq!(work_match(&results, "Dispossessed", ""), None);
    let found = author_match(&results, "ursula k le guin");
    assert_eq!(found, Some(("author".into(), "7".into())));
}

#[test]
fn drops_facts_in_wikidata_gave_and_names_source_sites() {
    use crate::research::in_wikidata;
    let mut wikidata = fact("award", "Hugo Award", "won", None);
    wikidata.evidence = json!([{"url": "https://www.wikidata.org/wiki/Q1"}]).to_string();
    assert!(in_wikidata(&wikidata));
    wikidata.evidence = json!([{"url": "https://www.wikidata.org/wiki/Q1"},
        {"url": "https://www.goodreads.com/book/show/1"}])
    .to_string();
    assert!(in_wikidata(&wikidata));
    wikidata.evidence =
        json!([{"url": "https://www.goodreads.com/book/show/1"}]).to_string();
    assert!(!in_wikidata(&wikidata));
    assert!(!in_wikidata(&fact("summary", "Text", "", None)));
    assert_eq!(
        crate::export::site("https://www.isfdb.org/cgi-bin/title.cgi?1"),
        Some("ISFDB")
    );
    assert_eq!(crate::export::site("https://www.wikidata.org/wiki/Q1"), None);
}

#[test]
fn expands_yearly_award_lists() {
    let pages = crate::lists::pages();
    assert!(pages.iter().any(|(_, url)| url.ends_with("best-fantasy-books-2011")));
    assert!(
        pages
            .iter()
            .any(|(_, url)| url == "https://www.sfadb.com/Nebula_Awards_All_Nominees")
    );
    assert!(pages.iter().all(|(_, url)| !url.contains("{n}")));
}

#[test]
fn links_point_at_readable_pages() {
    assert_eq!(
        crate::export::readable("https://api.fantlab.ru/work/4080/extended"),
        "https://fantlab.ru/work4080"
    );
}

#[test]
fn skips_typos_and_companions_as_missing_works() {
    use crate::research::{covered, match_key};
    let titles = std::collections::HashSet::from([match_key("The Kane Chronicles")]);
    assert!(covered(&titles, "The Kane Crhonicles"));
    assert!(covered(&titles, "Percy Jackson: The Ultimate Guide"));
    assert!(!covered(&titles, "The Red Pyramid"));
}

#[test]
fn single_wikidata_values_prefer_one_not_used_elsewhere() {
    let raws = vec![
        Raw::new("birthplace", "Boston", "", None),
        Raw::new("deathplace", "Boston", "", None),
        Raw::new("deathplace", "Baltimore", "", None),
        Raw::new("occupation", "poet", "", None),
        Raw::new("occupation", "editor", "", None),
    ];
    let kept = crate::export::single_values(raws);
    let values: Vec<&str> = kept.iter().map(|raw| raw.value.as_str()).collect();
    assert_eq!(values, ["Boston", "Baltimore", "poet", "editor"]);
}

#[test]
fn short_stories_poems_and_essays_are_not_missing_books() {
    let db = Db::open(":memory:");
    let rows = [
        ("Q1", "P31", "Q49084"),
        ("Q2", "P31", "Q7725634"),
        ("Q2", "P7937", "Q35760"),
        ("Q3", "P31", "Q7725634"),
        ("Q3", "P7937", "Q8261"),
        ("Q4", "P31", "Q7725634"),
        ("Q4", "P136", "Q35760"),
        ("Q5", "P50", "Q9"),
    ];
    for (item, property, value) in rows {
        db.connection()
            .execute("INSERT INTO wd VALUES (?1, ?2, ?3, '')", [item, property, value])
            .unwrap();
    }
    use crate::research::short_form;
    assert!(short_form(&db, "Q1") && short_form(&db, "Q2"));
    assert!(short_form(&db, "Q4") && short_form(&db, "Q5"));
    assert!(!short_form(&db, "Q3"));
}

#[test]
fn maps_labels_to_the_vocabulary_without_a_model() {
    let tags = vec!["science-fiction".to_string(), "fantasy".to_string()];
    let mapped = |kind: &str, label: &str| map_label(kind, label, &tags);
    assert_eq!(
        mapped("genre", "Science Fiction"),
        ("tag".into(), "science-fiction".into())
    );
    assert_eq!(mapped("mood", "Suspenseful"), ("tone".into(), "tense".into()));
    assert_eq!(mapped("content", "Suicide"), ("content_note".into(), "self-harm".into()));
    assert_eq!(mapped("theme", "Grief"), ("theme".into(), "loss-and-grief".into()));
    assert_eq!(mapped("theme", "Families"), ("theme".into(), "family".into()));
    assert_eq!(mapped("genre", "Space Opera"), ("none".into(), String::new()));
}

#[test]
fn keeps_whole_lead_sentences_of_a_wikipedia_extract() {
    let first =
        "Dune is a 1965 science fiction novel by the American author Frank Herbert. ";
    let extract = format!("{first}{}", "It is long. ".repeat(60));
    let text = lead(&extract).unwrap();
    assert!(text.starts_with(first.trim()) && text.ends_with('.') && text.len() <= 600);
    assert_eq!(lead("Too short."), None);
}

#[test]
fn forgets_runeberg_occupations_once_and_requeues_their_authors() {
    let db = Db::open(":memory:");
    db.connection()
        .execute_batch(
            "INSERT INTO queue (kind, id, label, priority, done)
                 VALUES ('author', '7', 'A', 1, 5);
             INSERT INTO facts VALUES ('author', '7', 'occupation', 'English', '',
                 NULL, '', 1, '[\"https://runeberg.org/authors/someone.html\"]', 5);
             INSERT INTO facts VALUES ('author', '7', 'occupation', 'writer', '',
                 NULL, '', 1, '[\"https://example.org/writer\"]', 5);
             INSERT INTO pages VALUES
                 ('Runeberg:8:https://runeberg.org/authors/someone.html', '[]', 5);
             DELETE FROM state;",
        )
        .unwrap();
    db.forget_runeberg_occupations();
    let connection = db.connection();
    let count =
        |sql: &str| connection.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM facts WHERE value = 'English'"), 0);
    assert_eq!(count("SELECT count(*) FROM facts WHERE value = 'writer'"), 1);
    assert_eq!(count("SELECT count(*) FROM pages"), 0);
    assert_eq!(count("SELECT count(*) FROM queue WHERE done IS NULL"), 1);
}

#[test]
fn skips_wikipedia_disambiguation_pages() {
    let extract =
        "Cristo si è fermato a Eboli kan verwijzen naar: een roman of een film.";
    let page = json!({"type": "disambiguation", "extract": extract});
    assert_eq!(summary_lead(&page), None);
    let article = json!({"type": "standard", "extract": extract});
    assert!(summary_lead(&article).is_some());
}

#[test]
fn remaps_labels_once_and_requeues_their_targets() {
    let db = Db::open(":memory:");
    db.connection()
        .execute_batch(
            "INSERT INTO queue (kind, id, label, priority, done)
                 VALUES ('work', '1', 'A', 1, 5), ('work', '2', 'B', 1, 5);
             INSERT INTO facts VALUES ('work', '1', 'tag', 'nature', '',
                 NULL, '', 1, '[]', 5);
             INSERT INTO labels VALUES ('genre', 'наш мир земля', 'tag', 'nature');
             DELETE FROM state;",
        )
        .unwrap();
    db.remap_labels();
    db.connection().execute_batch("UPDATE queue SET done = 6 WHERE id = '1'").unwrap();
    db.remap_labels();
    let connection = db.connection();
    let count =
        |sql: &str| connection.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM labels"), 0);
    assert_eq!(count("SELECT count(*) FROM queue WHERE done = 6"), 1);
    assert_eq!(count("SELECT count(*) FROM queue WHERE id = '2' AND done = 5"), 1);
}

#[test]
fn drops_fantlab_translators_of_non_cyrillic_editions() {
    let path = std::env::temp_dir().join(format!("lab-{}.db", std::process::id()));
    let path = path.to_str().unwrap();
    let insert =
        "INSERT INTO facts VALUES ('work', '1', 'translator', ?1, ?2, NULL, '', 1,
        '[{\"url\":\"https://api.fantlab.ru/work/1/extended\"}]', 5)";
    {
        let db = Db::open(path);
        let connection = db.connection();
        connection.execute(insert, ["Гёнюль Суверен", "tr"]).unwrap();
        connection.execute(insert, ["Юрий Соколов", "ru"]).unwrap();
    }
    let db = Db::open(path);
    let values: Vec<String> = db
        .connection()
        .prepare("SELECT value FROM facts")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    std::fs::remove_file(path).ok();
    assert_eq!(values, ["Юрий Соколов"]);
}

#[test]
fn requeued_targets_keep_their_facts_in_the_export() {
    let db = Db::open(":memory:");
    db.connection()
        .execute_batch(
            "INSERT INTO queue (kind, id, label, priority, done, version)
                 VALUES ('author', '1', 'A', 1, NULL, 8), ('author', '2', 'B', 1, NULL, 0);
             INSERT INTO facts VALUES ('author', '1', 'bio', 'Deutsche Biografie', '',
                 NULL, 'de', 1, '[]', 5);",
        )
        .unwrap();
    let ids: Vec<String> =
        db.exported().into_iter().map(|(target, _)| target.id).collect();
    assert_eq!(ids, ["1"]);
    let lines = crate::export::lines(&db);
    assert!(lines.iter().any(|line| line["value"] == "Deutsche Biografie"));
}

const ISBN: &str = "9788804668237";

fn product_page(data: &str) -> String {
    format!(
        "<html><head><script type=\"application/ld+json\">{data}</script></head>\
         <body>ISBN {ISBN}</body></html>"
    )
}

fn priced(offers: &str, fallback: &str) -> Option<(String, String)> {
    let page = product_page(&format!(r#"{{"@type":"Book","offers":{offers}}}"#));
    crate::prices::offer(&page, ISBN, fallback)
}

fn pair(amount: &str, currency: &str) -> Option<(String, String)> {
    Some((amount.into(), currency.into()))
}

#[test]
fn reads_prices_from_json_ld_offers() {
    let listed = r#"[{"@type":"Offer","price":"12.00","priceCurrency":"EUR"}]"#;
    assert_eq!(priced(listed, "USD"), pair("12.00", "EUR"));
    assert_eq!(
        priced(r#"{"Price":12,"priceCurrency":"AUD"}"#, "EUR"),
        pair("12.00", "AUD")
    );
    assert_eq!(priced(r#"{"price":"12,72 €"}"#, "EUR"), pair("12.72", "EUR"));
    let grouped = r#"{"price":"1.234,5","priceCurrency":"CZK"}"#;
    assert_eq!(priced(grouped, "EUR"), pair("1234.50", "CZK"));
    let thousands = r#"{"price":"2,450","priceCurrency":"JPY"}"#;
    assert_eq!(priced(thousands, "EUR"), pair("2450.00", "JPY"));
    let variant = |sku: &str, price: &str| {
        format!(
            r#"{{"sku":"{sku}","offers":{{"price":"{price}","priceCurrency":"USD"}}}}"#
        )
    };
    let graph = product_page(&format!(
        r#"{{"@graph":[{{"@type":"ProductGroup","hasVariant":[{},{}]}}]}}"#,
        variant("9781998382347", "0.99"),
        variant(ISBN, "10.0")
    ));
    assert_eq!(crate::prices::offer(&graph, ISBN, "USD"), pair("10.00", "USD"));
}

#[test]
fn ignores_pages_without_a_real_offer_for_the_book() {
    let other_book = r#"{"@type":"Book","offers":{"price":"9","priceCurrency":"EUR"}}"#;
    let elsewhere = product_page(other_book).replace(ISBN, "9780000000002");
    assert_eq!(crate::prices::offer(&elsewhere, ISBN, "EUR"), None);
    assert_eq!(priced(r#"{"price":"0","priceCurrency":"EUR"}"#, "EUR"), None);
    assert_eq!(priced(r#"{"price":"9","priceCurrency":"euro"}"#, "EUR"), None);
    assert_eq!(crate::prices::offer(&product_page("{not json"), ISBN, "EUR"), None);
}

#[test]
fn falls_back_to_microdata_prices() {
    let html = format!(
        r#"<div itemscope itemtype="https://schema.org/Book">
        <meta itemprop="gtin13" content="{ISBN}">
        <div itemprop="offers" itemscope itemtype="https://schema.org/Offer">
        <meta itemprop="price" content="7.50"/>
        <meta itemprop="priceCurrency" content="EUR"/></div></div>"#
    );
    let found = crate::prices::offer(&html, ISBN, "USD");
    assert_eq!(found, Some(("7.50".into(), "EUR".into())));
}

#[test]
fn robots_rules_match_wildcards_queries_and_old_line_endings() {
    use crate::web::blocks;
    assert!(blocks("/*?search=*", "/vyhledavani?search=978"));
    assert!(!blocks("/*?search=*", "/kniha/978"));
    assert!(blocks("/src", "/src/?xy=978"));
    assert!(blocks("/*.pdf$", "/files/a.pdf"));
    assert!(!blocks("/*.pdf$", "/files/a.pdf?x=1"));
    assert!(!blocks("/cerca/", "/libro/x/978.html"));
    let parsed = robots("User-agent: *\rCrawl-delay: 10\rDisallow: /cerca/\r");
    assert_eq!(parsed.disallowed, ["/cerca/"]);
    assert_eq!(parsed.delay, std::time::Duration::from_secs(10));
}

#[test]
fn exports_prices_and_rechecks_works_after_a_while() {
    let db = Db::open(":memory:");
    db.connection()
        .execute_batch(
            "INSERT INTO queue (kind, id, label, priority, done, version)
                 VALUES ('work', '7', 'A', 5, 1, 8), ('work', '8', 'B', 9, 1, 8),
                        ('work', '9', 'C', 99, NULL, 0);",
        )
        .unwrap();
    assert_eq!(db.unpriced(100).as_deref(), Some("8"));
    db.mark_priced("8");
    assert_eq!(db.unpriced(100).as_deref(), Some("7"));
    db.mark_priced("7");
    assert_eq!(db.unpriced(100), None);
    assert_eq!(db.unpriced(-1).as_deref(), Some("8"));
    let price = |amount: &str| crate::prices::Price {
        work: "7".into(),
        store: "Hoepli".into(),
        isbn: ISBN.into(),
        amount: amount.into(),
        currency: "EUR".into(),
        url: format!("https://www.hoepli.it/libro/x/{ISBN}.html"),
        fetched: 1_797_000_000,
    };
    db.store_price(&price("12.00"));
    db.store_price(&price("11.00"));
    let lines: Vec<Value> = crate::export::lines(&db)
        .into_iter()
        .filter(|line| line["field"] == "price")
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["value"], "11.00");
    assert_eq!(lines[0]["store"], "Hoepli");
    assert_eq!(lines[0]["fetched"], 1_797_000_000);
    assert_eq!(
        lines[0]["sources"][0],
        format!("https://www.hoepli.it/libro/x/{ISBN}.html")
    );
}

#[test]
fn picks_the_first_isbn13_of_a_catalogue_work() {
    use crate::prices::first_isbn;
    let listed = json!({"isbns": ["0747532699", "978-0-7475-3269-9"]});
    assert_eq!(first_isbn(&listed).as_deref(), Some("9780747532699"));
    let editions = json!({"editions": [{"isbn": ""}, {"isbn": "9783551551672"}]});
    assert_eq!(first_isbn(&editions).as_deref(), Some("9783551551672"));
    assert_eq!(first_isbn(&json!({})), None);
}
