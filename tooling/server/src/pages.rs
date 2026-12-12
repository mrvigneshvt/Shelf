use crate::http::{CACHE_DAILY, NO_STORE, with_cache};
use crate::images::cover_url;
use crate::lab::{self, Detail, Fact, Item, Lab, View, WORK_FIELDS};
use crate::library::{
    Choice, Library, Member, Series, isbn_key, language_name, native_name,
};
use crate::translated::Translated;
use crate::{App, blocking, number};
use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use builder::libraries::is_open_library;
use builder::reader::Book;
use builder::reader::Description;
use builder::search::{Hit, tokenize};
use builder::sidecar::Extras;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APK: &str = "https://dl.shlf.bid/latest/shelf.apk";
pub const FAQ: &[(&str, &str)] = &[
    (
        "Is Shelf really free?",
        "Yes. No ads, no in-app purchases, no subscription. Open source under MIT.",
    ),
    (
        "Do I need internet?",
        "No. English comes built in, other languages download once. Covers load online \
        only if you allow it.",
    ),
    (
        "How do I install the APK?",
        "Download the APK, open it and allow your browser to install apps. Or get Shelf \
        from F-Droid or Obtainium, which also keep it up to date.",
    ),
    (
        "Can I switch from Goodreads?",
        "Yes. Import shelves, ratings and read dates from a Goodreads or StoryGraph CSV.",
    ),
    (
        "Which file formats can it read and play?",
        "Ebooks in EPUB, MOBI, AZW3, PDF, FB2, DOCX, ODT, RTF, HTML, TXT and Markdown, \
        comics in CBZ, CBR, CB7 and CBT, and audiobooks in MP3, M4B, M4A, AAC, OGG, \
        Opus, FLAC and WAV.",
    ),
    (
        "Which languages?",
        "The app speaks 37 languages: English, Deutsch, Français, Español, Eesti, \
        Svenska, Polski, Čeština, 한국어, Suomi, 日本語, Latviešu, 中文, Nederlands, \
        Русский, Português (Brasil), Português (Portugal), Italiano, తెలుగు, हिन्दी, \
        Dansk, Norsk, Magyar, Română, Türkçe, Hrvatski, Català, Ελληνικά, Українська, \
        Български, Српски, العربية, עברית, Lietuvių, தமிழ், ಕನ್ನಡ and മലയാളം. \
        Book catalogues come in 33 of them.",
    ),
    (
        "Can I back up my library?",
        "Yes. Daily backups to a folder you choose, CSV export, and highlights and notes \
        as Markdown.",
    ),
    (
        "Is there an iPhone version?",
        "No, Shelf is for Android 8 or newer. The catalogue and book pages on this site \
        work in any browser.",
    ),
];
const RESULTS_PER_PAGE: usize = 20;
const LIST_PER_PAGE: usize = 50;
pub const MAX_PAGE: usize = 50;
const MAX_SEARCH_PAGE: usize = 11;
const SHELF_BOOKS: usize = 12;
const AUTHOR_SERIES_WORKS: usize = 100;
const MIN_RATINGS: u32 = 5;
const WELL_RATED: u32 = 50;
const SIMILAR_BOOKS: usize = 8;
const SUMMARY_TAGS: usize = 3;
const SUMMARY_TITLES: usize = 6;
const DAILY_PICKS: usize = 12;
const SEARCH_AUTHORS: usize = 3;
const AUTHOR_HITS: usize = 20;
pub const RANDOM_DEPTH: usize = 1000;
const THUMBNAIL: u32 = 160;
pub const COVER: u32 = 320;
pub const PHOTO: u32 = 192;
const SMALL_PHOTO: u32 = 96;
const FORMATS: [(u8, &str); 6] = [
    (1, "Hardcover"),
    (2, "Paperback"),
    (4, "Ebook"),
    (8, "Audiobook"),
    (16, "Comic"),
    (32, "Mass market"),
];

type Shared = State<Arc<App>>;

const SECONDARY: [&str; 6] = [
    "original_title",
    "title_translation",
    "translator",
    "illustrator",
    "word_count",
    "summary",
];

pub struct Row {
    pub link: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub detail: String,
    pub rating: String,
    pub cover: String,
}

pub struct Shelf {
    link: String,
    name: String,
    total: usize,
    rows: Vec<Row>,
}

struct Link {
    label: String,
    url: String,
}

struct Other {
    code: String,
    language: &'static str,
    link: String,
    title: String,
    text: String,
}

struct EditionRow {
    year: u16,
    publisher: String,
    format: String,
    language: &'static str,
    price: String,
    isbn: String,
}

struct AuthorHit {
    id: u32,
    name: String,
    detail: String,
    photo: String,
}

struct LanguageLink {
    code: String,
    name: &'static str,
    native: &'static str,
    books: String,
}

#[derive(Template)]
#[template(path = "home.html")]
struct Home {
    data: &'static str,
    works: String,
    authors: String,
    release: String,
    languages: Vec<LanguageLink>,
    rows: Vec<Row>,
    recent: Vec<Row>,
    starters: Vec<Row>,
    rated: Vec<Row>,
}

#[derive(Template)]
#[template(path = "api.html")]
struct ApiPage {
    works: String,
    authors: String,
    languages: usize,
}

#[derive(Template)]
#[template(path = "lost.html")]
struct LostPage;

#[derive(Template)]
#[template(path = "message.html")]
struct Message {
    text: &'static str,
}

#[derive(Template)]
#[template(path = "results.html")]
struct Results {
    query: String,
    authors: Vec<AuthorHit>,
    rows: Vec<Row>,
    previous: Option<String>,
    next: Option<String>,
}

#[derive(Template)]
#[template(path = "book.html")]
struct BookPage {
    headline: String,
    summary: String,
    free: String,
    link: String,
    data: String,
    crumbs: String,
    code: String,
    title: String,
    subtitle: String,
    cover: String,
    icon: String,
    authors: Vec<(u32, String)>,
    overview: String,
    stats: String,
    links: Vec<Link>,
    buy: Vec<crate::stores::Buy>,
    description: String,
    translated: bool,
    tags: Vec<String>,
    facts: Vec<(&'static str, String)>,
    others: Vec<Other>,
    titled: Vec<Other>,
    series: Option<Shelf>,
    author: Option<(u32, String)>,
    author_rows: Vec<Row>,
    rows: Vec<Row>,
    editions: Vec<EditionRow>,
    details: Vec<Detail>,
}

#[derive(Template)]
#[template(path = "author.html")]
struct AuthorPage {
    books: String,
    alternates: Vec<(String, String)>,
    series: Vec<(String, String, usize)>,
    link: String,
    data: String,
    name: String,
    dates: String,
    names: String,
    bio: String,
    translated: bool,
    photo: String,
    links: Vec<Link>,
    rows: Vec<Row>,
    previous: Option<String>,
    next: Option<String>,
    details: Vec<Detail>,
    missing: Vec<Item>,
    awards: Vec<(String, String)>,
    others: Vec<Other>,
}

#[derive(Template)]
#[template(path = "list.html")]
struct ListPage {
    link: String,
    kind: String,
    name: String,
    note: String,
    start: usize,
    rows: Vec<Row>,
    previous: Option<String>,
    next: Option<String>,
}

#[derive(Template)]
#[template(path = "series.html")]
struct SeriesPage {
    books: String,
    by: String,
    summary: String,
    alternates: Vec<(String, String)>,
    link: String,
    name: String,
    note: String,
    authors: Vec<(String, String)>,
    data: String,
    rows: Vec<Row>,
    previous: Option<String>,
    next: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Params {
    q: String,
    p: usize,
}

fn linked_data(mut data: Value) -> String {
    if let Value::Object(fields) = &mut data {
        fields.retain(|_, value| !value.is_null() && value.as_str() != Some(""));
        fields.insert("@context".into(), json!("https://schema.org"));
    }
    data.to_string().replace('<', "\\u003c")
}

fn breadcrumbs(page: &BookPage) -> String {
    let language = (language_name(&page.code), format!("/l/{}", page.code));
    let series =
        page.series.as_ref().map(|shelf| (shelf.name.as_str(), shelf.link.clone()));
    let trail = [Some(("Books", "/".to_string())), Some(language), series]
        .into_iter()
        .flatten()
        .chain([(page.title.as_str(), page.link.clone())]);
    let items = trail.enumerate().map(|(index, (name, link))| {
        json!({"@type": "ListItem", "position": index + 1, "name": name,
            "item": format!("https://shlf.bid{link}")})
    });
    linked_data(
        json!({"@type": "BreadcrumbList", "itemListElement": items.collect::<Vec<_>>()}),
    )
}

fn names_of(facts: &[Fact], field: &str, kind: &str) -> Vec<Value> {
    let named = lab::all(facts, field);
    named.map(|fact| json!({"@type": kind, "name": fact.value})).collect()
}

fn audience(value: &str) -> Value {
    let age = match value {
        "middle-grade" => Some(8),
        "young-adult" => Some(12),
        "adult" => Some(18),
        _ => None,
    };
    json!({"@type": "PeopleAudience", "audienceType": value, "suggestedMinAge": age})
}

pub fn extend(data: &mut Value, extra: Value) {
    let (Value::Object(fields), Value::Object(extra)) = (data, extra) else { return };
    let filled = |value: &Value| match value {
        Value::Null => false,
        Value::Array(items) => !items.is_empty(),
        Value::String(text) => !text.is_empty(),
        _ => true,
    };
    for (key, value) in extra.into_iter().filter(|(_, value)| filled(value)) {
        match (fields.get_mut(&key), value) {
            (Some(Value::Array(known)), Value::Array(more)) => known.extend(more),
            (Some(known), _) if filled(known) => {}
            (_, value) => {
                fields.insert(key, value);
            }
        }
    }
}

fn book_lab_data(facts: &[Fact], page: &BookPage) -> Value {
    let awards: Vec<String> = lab::all(facts, "award").map(lab::describe).collect();
    let themes: Vec<String> = ["theme", "tone"]
        .iter()
        .flat_map(|field| lab::all(facts, field))
        .map(lab::describe)
        .collect();
    let about: Vec<Value> =
        themes.iter().map(|name| json!({"@type": "Thing", "name": name})).collect();
    let original = lab::first(facts, "original_language")
        .filter(|fact| fact.value != page.code)
        .map(|fact| {
            let title = lab::first(facts, "original_title").map(|f| f.value.clone());
            json!({"@type": "Book", "inLanguage": fact.value, "name": title})
        });
    let translations: Vec<Value> = lab::all(facts, "title_translation")
        .map(|fact| {
            json!({"@type": "Book", "name": fact.value, "inLanguage": fact.detail})
        })
        .collect();
    let series = lab::first(facts, "series").filter(|_| page.series.is_none());
    let pages = lab::first(facts, "page_count").and_then(|f| f.value.parse::<u32>().ok());
    let keywords = page.tags.join(", ");
    let links: Vec<&str> = page.links.iter().map(|link| link.url.as_str()).collect();
    json!({
        "genre": page.tags,
        "sameAs": links,
        "translator": names_of(facts, "translator", "Person"),
        "award": awards,
        "character": names_of(facts, "main_character", "Person"),
        "contentLocation": names_of(facts, "setting_place", "Place"),
        "about": about,
        "keywords": keywords,
        "audience": lab::first(facts, "audience").map(|fact| audience(&fact.value)),
        "numberOfPages": pages,
        "translationOfWork": original,
        "workTranslation": translations,
        "isPartOf": series.map(|fact| json!({"@type": "BookSeries", "name": fact.value})),
        "position": series.map(|fact| fact.detail.clone()).filter(|d| !d.is_empty()),
        "datePublished": lab::first(facts, "first_published").map(|f| f.value.clone()),
    })
}

fn book_data(
    library: &Library,
    member: Member,
    page: &BookPage,
    year: Option<String>,
    facts: &[Fact],
) -> String {
    let authors = page.authors.iter().map(|(id, name)| {
        let url = format!("https://shlf.bid/a/{id}/{}", page.code);
        json!({"@type": "Person", "name": name, "url": url})
    });
    let series = page.series.as_ref().map(|shelf| {
        let url = format!("https://shlf.bid{}", shelf.link);
        json!({"@type": "BookSeries", "name": shelf.name, "url": url})
    });
    let rated = library.popularity(member).filter(|found| found.ratings >= MIN_RATINGS);
    let rating = rated.map(|found| {
        let value = format!("{:.1}", found.rating);
        json!({"@type": "AggregateRating", "ratingValue": value,
            "ratingCount": found.ratings, "bestRating": 5})
    });
    let isbns: Vec<&str> = page.editions.iter().map(|e| e.isbn.as_str()).collect();
    let isbn = isbns.into_iter().find(|isbn| !isbn.is_empty());
    let image =
        (!page.cover.is_empty()).then(|| format!("https://shlf.bid{}", page.cover));
    let mut data = json!({
        "@type": "Book",
        "name": page.title,
        "alternativeHeadline": page.subtitle,
        "url": format!("https://shlf.bid{}", page.link),
        "author": authors.collect::<Vec<_>>(),
        "inLanguage": page.code,
        "datePublished": year,
        "description": page.description,
        "image": image,
        "isbn": isbn,
        "isPartOf": series,
        "aggregateRating": rating,
    });
    extend(&mut data, book_lab_data(facts, page));
    linked_data(data)
}

fn render(template: impl Template) -> Response {
    Html(template.render().unwrap_or_default()).into_response()
}

pub fn not_found() -> Response {
    (StatusCode::NOT_FOUND, render(Message { text: "Not found." })).into_response()
}

fn respond(page: Option<Response>) -> Response {
    page.unwrap_or_else(|| {
        let text = "The catalogue is loading, try again in a minute.";
        let page = (StatusCode::SERVICE_UNAVAILABLE, render(Message { text }));
        with_cache(page.into_response(), NO_STORE)
    })
}

pub fn moved(target: String) -> Response {
    (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, target)]).into_response()
}

fn resolve(
    library: &Library,
    base: &str,
    id: u32,
    code: Option<&str>,
) -> Result<Member, Option<String>> {
    let suffix = code.map(|code| format!("/{code}")).unwrap_or_default();
    match library.choose(id, code) {
        Choice::Member(member) => Ok(member),
        Choice::Moved(to) => Err(Some(format!("{base}/{to}{suffix}"))),
        Choice::Missing if code.is_some() && library.display(id, None).is_some() => {
            Err(Some(format!("{base}/{id}")))
        }
        Choice::Missing => Err(None),
    }
}

fn books(count: usize) -> String {
    if count == 1 { "1 book".to_string() } else { format!("{count} books") }
}

pub fn cover_path(book: &Book, width: u32) -> Option<String> {
    cover_url(book)?;
    Some(format!("/b/{}/{}/{width}.avif", book.work, book.language))
}

pub fn photo_path(number: u32, width: u32) -> Option<String> {
    (number > 0 && is_open_library(number)).then(|| format!("/a/{number}/{width}.avif"))
}

pub fn book_link(library: &Library, member: Member) -> String {
    format!("/b/{}/{}", library.unified_of(member.work), library.code(member))
}

pub fn book_row(library: &Library, member: Member, book: &Book) -> Row {
    let names: Vec<&str> = book.authors.iter().take(2).map(|a| a.name.as_str()).collect();
    let names = names.join(", ");
    let year = (book.year > 0).then(|| book.year.to_string());
    let language = Some(language_name(&book.language).to_string());
    let parts = [Some(names), year, language, library.series_label(member)];
    let detail: Vec<String> =
        parts.into_iter().flatten().filter(|p| !p.is_empty()).collect();
    Row {
        link: book_link(library, member),
        title: book.title.clone(),
        subtitle: book.subtitle.clone(),
        author: book.authors.first().map(|a| a.name.clone()).unwrap_or_default(),
        detail: detail.join(" · "),
        rating: rating(library, member),
        cover: cover_path(book, THUMBNAIL).unwrap_or_default(),
    }
}

pub fn rows(library: &Library, members: &[Member]) -> Vec<Row> {
    let books =
        members.iter().filter_map(|&member| Some((member, library.book(member)?)));
    books.map(|(member, book)| book_row(library, member, &book)).collect()
}

/// The title of a work another language holds on a page in `code`: a Wikidata label or
/// a translated title the lab found, else a machine translation, marked `true`.
pub fn local_title(
    library: &Library,
    lab: &Lab,
    live: &Translated,
    member: Member,
    code: &str,
) -> Option<(String, bool)> {
    if library.code(member) == code {
        return None;
    }
    let extras = library.extras(member).unwrap_or_default();
    let label = extras.titles.into_iter().find(|(known, _)| known == code);
    let facts = lab.work(library.unified_of(member.work));
    let found = lab::all(facts, "title_translation").find(|fact| fact.detail == code);
    let real = label.map(|(_, title)| title).or_else(|| found.map(|f| f.value.clone()));
    let machine = || library.machine_title(member, code, live).map(|title| (title, true));
    real.map(|title| (title, false)).or_else(machine)
}

fn rows_in(
    library: &Library,
    lab: &Lab,
    live: &Translated,
    members: &[Member],
    code: &str,
) -> Vec<Row> {
    let row = |&member: &Member| {
        let mut row = book_row(library, member, &library.book(member)?);
        let Some((title, machine)) = local_title(library, lab, live, member, code) else {
            return Some(row);
        };
        row.subtitle = std::mem::replace(&mut row.title, title);
        if machine {
            row.detail = format!("{} · translated title", row.detail);
        }
        Some(row)
    };
    members.iter().filter_map(row).collect()
}

fn encode_query(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            b' ' => "+".to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn page_links(base: &str, page: usize, more: bool) -> (Option<String>, Option<String>) {
    let link = |page: usize| match page {
        0 => base.to_string(),
        _ => format!("{base}{}p={page}", if base.contains('?') { "&" } else { "?" }),
    };
    ((page > 0).then(|| link(page - 1)), more.then(|| link(page + 1)))
}

struct Pager {
    shown: Range<usize>,
    link: String,
    previous: Option<String>,
    next: Option<String>,
}

fn pager(base: &str, page: usize, total: usize) -> Option<Pager> {
    let start = page * LIST_PER_PAGE;
    if page > 0 && start >= total {
        return None;
    }
    let end = total.min(start + LIST_PER_PAGE);
    let (previous, next) = page_links(base, page, end < total);
    let link = if page == 0 { base.to_string() } else { format!("{base}?p={page}") };
    Some(Pager { shown: start..end, link, previous, next })
}

fn alternates<'a>(
    base: &str,
    codes: impl Iterator<Item = &'a str>,
) -> Vec<(String, String)> {
    codes.map(|code| (code.to_string(), format!("{base}/{code}"))).collect()
}

fn author_series(
    library: &Library,
    works: &[Member],
    code: &str,
) -> Vec<(String, String, usize)> {
    let mut found: Vec<(String, String, usize)> = Vec::new();
    for &member in works.iter().take(AUTHOR_SERIES_WORKS) {
        let Some(series) = library.series(member) else { continue };
        let link = series_link(library, &series, Some(code));
        let same = |known: &String| *known == link && !link.is_empty();
        let named = |name: &String| *name == series.name;
        if !found.iter().any(|(known, name, _)| same(known) || named(name)) {
            found.push((link, series.name, series.members.len()));
        }
    }
    found
}

fn external_links(identifiers: &[String]) -> Vec<Link> {
    let mut links: Vec<Link> = Vec::new();
    for (scheme, value) in identifiers.iter().filter_map(|id| id.split_once(':')) {
        let (label, url) = match scheme {
            "ol" if value.ends_with('A') => {
                ("Open Library", format!("https://openlibrary.org/authors/{value}"))
            }
            "ol" => ("Open Library", format!("https://openlibrary.org/works/{value}")),
            "wikidata" => ("Wikidata", format!("https://www.wikidata.org/wiki/{value}")),
            "pg" => {
                ("Project Gutenberg", format!("https://www.gutenberg.org/ebooks/{value}"))
            }
            "viaf" => ("VIAF", format!("https://viaf.org/viaf/{value}")),
            "gnd" => ("GND", format!("https://d-nb.info/gnd/{value}")),
            "isni" => ("ISNI", format!("https://isni.org/isni/{value}")),
            "lc" => (
                "Library of Congress",
                format!("https://id.loc.gov/authorities/names/{value}"),
            ),
            "bne" => ("BNE", format!("https://datos.bne.es/persona/{value}")),
            _ => continue,
        };
        let safe = !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if safe && !links.iter().any(|known| known.label == label) {
            links.push(Link { label: label.to_string(), url });
        }
    }
    links
}

fn all_links(identifiers: &[String], facts: &[Fact]) -> Vec<Link> {
    let mut links = external_links(identifiers);
    for (label, url) in lab::links(facts) {
        if !label.is_empty() && !links.iter().any(|known| known.label == label) {
            links.push(Link { label, url });
        }
    }
    links
}

fn series_link(library: &Library, series: &Series, code: Option<&str>) -> String {
    let suffix = code.map(|code| format!("/{code}")).unwrap_or_default();
    let resolves = |id: u32| match library.choose(id, code) {
        Choice::Member(member) => library.series(member).is_some(),
        _ => false,
    };
    let ids = series.members.iter().map(|member| library.unified_of(member.work));
    ids.into_iter()
        .find(|&id| resolves(id))
        .map_or_else(String::new, |id| format!("/series/{id}{suffix}"))
}

fn format_names(format: u8) -> String {
    let names =
        FORMATS.iter().filter(|(bit, _)| format & bit != 0).map(|(_, name)| *name);
    names.collect::<Vec<_>>().join(", ")
}

fn edition_language(code: &str) -> &'static str {
    if code.is_empty() { "" } else { language_name(code) }
}

fn rating(library: &Library, member: Member) -> String {
    let rated = library.popularity(member).filter(|found| found.ratings >= MIN_RATINGS);
    rated.map(|found| format!("★ {:.1}", found.rating)).unwrap_or_default()
}

fn grouped(count: u32) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn stats(library: &Library, member: Member) -> String {
    let Some(found) = library.popularity(member) else { return String::new() };
    let plural = |count: u32, word: &str| {
        let suffix = if count == 1 { "" } else { "s" };
        format!("{} {word}{suffix}", grouped(count))
    };
    let rating = (found.ratings >= MIN_RATINGS).then(|| {
        format!("★ {:.1} from {}", found.rating, plural(found.ratings, "rating"))
    });
    let readers = (found.readers > 0).then(|| plural(found.readers, "reader"));
    let editions = (found.editions > 1).then(|| plural(found.editions, "edition"));
    let parts = [rating, readers, editions].into_iter().flatten();
    parts.collect::<Vec<_>>().join(" · ")
}

fn millions(count: usize) -> String {
    match count {
        1_000_000.. => format!("{:.1} million", count as f64 / 1e6),
        _ => count.to_string(),
    }
}

fn today() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    elapsed.as_secs() / 86_400
}

fn top<K: Ord>(
    library: &Library,
    books: &[(Member, Book)],
    key: impl Fn(Member, &Book) -> Option<K>,
) -> Vec<Row> {
    let keyed =
        books.iter().filter_map(|(member, book)| Some((key(*member, book)?, *member)));
    let mut kept: Vec<(K, Member)> = keyed.collect();
    kept.sort_by(|a, b| b.0.cmp(&a.0));
    let members: Vec<Member> =
        kept.into_iter().take(DAILY_PICKS).map(|kept| kept.1).collect();
    rows(library, &members)
}

fn opens_series(library: &Library, member: Member) -> bool {
    let facts = library.catalogues[member.language].facts(member.work);
    facts.is_some_and(|facts| facts.position == 1)
}

fn rating_rank(library: &Library, member: Member) -> Option<u32> {
    let found = library.popularity(member).filter(|found| found.ratings >= WELL_RATED)?;
    Some((found.rating * 100.0) as u32)
}

static HOME_DATA: LazyLock<String> = LazyLock::new(|| {
    let screenshots = [
        crate::assets::APP_SEARCH,
        crate::assets::APP_READ,
        crate::assets::APP_LISTEN,
        crate::assets::APP_TRACK,
        crate::assets::APP_SCAN,
    ]
    .map(|path| format!("https://shlf.bid{path}"));
    linked_data(json!({"@graph": [
        {
            "@type": "MobileApplication",
            "name": "Shelf",
            "url": "https://shlf.bid/",
            "description": "Free, open source book app for Android: book tracker, ebook \
                reader and audiobook player with an offline catalogue of millions of books.",
            "applicationCategory": "BookApplication",
            "operatingSystem": "Android 8.0 or newer",
            "license": "https://opensource.org/licenses/MIT",
            "offers": {"@type": "Offer", "price": "0", "priceCurrency": "EUR"},
            "downloadUrl": APK,
            "image": format!("https://shlf.bid{}", crate::assets::THUMBNAIL),
            "screenshot": screenshots,
            "sameAs": [
                "https://github.com/tn3w/Shelf",
                "https://f-droid.org/packages/dev.tn3w.shelf/",
                "https://www.wikidata.org/wiki/Q142381561",
            ],
        },
        {
            "@type": "WebSite",
            "name": "Shelf",
            "url": "https://shlf.bid/",
            "potentialAction": {
                "@type": "SearchAction",
                "target": "https://shlf.bid/s?q={search_term_string}",
                "query-input": "required name=search_term_string",
            },
        },
        {
            "@type": "FAQPage",
            "mainEntity": FAQ.iter().map(|(question, answer)| json!({
                "@type": "Question",
                "name": question,
                "acceptedAnswer": {"@type": "Answer", "text": answer},
            })).collect::<Vec<_>>(),
        },
    ]}))
});

pub async fn home(State(app): Shared) -> Response {
    let day = today();
    let page = blocking(&app, move |library| {
        let languages = library.catalogues.iter().map(|catalogue| LanguageLink {
            code: catalogue.language.clone(),
            name: language_name(&catalogue.language),
            native: native_name(&catalogue.language),
            books: grouped(catalogue.work_count()),
        });
        let books = library.most_read();
        let home = Home {
            data: &HOME_DATA,
            works: millions(library.work_count),
            authors: millions(library.author_count),
            release: library.release.clone(),
            languages: languages.collect(),
            rows: rows(library, &library.daily(day, DAILY_PICKS)),
            recent: top(library, books, |_, book| Some(book.year)),
            starters: top(library, books, |member, _| {
                opens_series(library, member).then_some(())
            }),
            rated: top(library, books, |member, _| rating_rank(library, member)),
        };
        with_cache(render(home), CACHE_DAILY)
    });
    respond(page.await)
}

static LOST_PAGE: LazyLock<String> =
    LazyLock::new(|| LostPage.render().unwrap_or_default());

pub async fn api(State(app): Shared) -> Response {
    let page = blocking(&app, |library| {
        let page = ApiPage {
            works: millions(library.work_count),
            authors: millions(library.author_count),
            languages: library.catalogues.len(),
        };
        with_cache(render(page), CACHE_DAILY)
    });
    respond(page.await)
}

pub async fn lost_books() -> Response {
    Html(LOST_PAGE.as_str()).into_response()
}

pub fn is_named(words: &[String], name: &str) -> bool {
    let name = tokenize(name);
    words.iter().all(|word| name.iter().any(|part| part.starts_with(word)))
}

fn matching_authors(library: &Library, query: &str, hits: &[Hit]) -> Vec<AuthorHit> {
    let words = tokenize(query);
    let mut found: Vec<AuthorHit> = Vec::new();
    let books = hits.iter().take(AUTHOR_HITS).flat_map(|hit| &hit.books);
    for author in books.flat_map(|book| &book.authors) {
        let number = library.author_of(author.number);
        if !is_named(&words, &author.name) || found.iter().any(|known| known.id == number)
        {
            continue;
        }
        let Some(record) = library.author(number, None) else { continue };
        let born = (record.born > 0).then(|| format!("born {}", record.born));
        let books = Some(format!("{} books", record.works.len()));
        found.push(AuthorHit {
            id: number,
            name: author.name.clone(),
            detail: [born, books].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            photo: photo_path(number, SMALL_PHOTO).unwrap_or_default(),
        });
        if found.len() >= SEARCH_AUTHORS {
            break;
        }
    }
    found
}

pub fn hit_member<'a>(library: &Library, hit: &'a Hit) -> Option<(Member, &'a Book)> {
    let members = hit.books.iter().filter_map(|book| {
        Some((
            Member { language: library.language(&book.language)?, work: book.work },
            book,
        ))
    });
    members.min_by_key(|(member, _)| member.language)
}

pub async fn search(State(app): Shared, Query(params): Query<Params>) -> Response {
    let query = params.q.trim().to_string();
    if query.is_empty() {
        return Redirect::to("/").into_response();
    }
    let page = params.p.min(MAX_SEARCH_PAGE);
    let found = blocking(&app, move |library| {
        if let Some(member) = isbn_key(&query).and_then(|key| library.isbn(key)) {
            return Redirect::to(&book_link(library, member)).into_response();
        }
        let shown = (page + 1) * RESULTS_PER_PAGE;
        let hits = library.search(&query, shown + 1);
        let rows = hits.iter().skip(page * RESULTS_PER_PAGE).take(RESULTS_PER_PAGE);
        let rows = rows.filter_map(|hit| hit_member(library, hit));
        let base = format!("/s?q={}", encode_query(&query));
        let (previous, next) = page_links(&base, page, hits.len() > shown);
        let authors = match page {
            0 => matching_authors(library, &query, &hits),
            _ => Vec::new(),
        };
        render(Results {
            rows: rows.map(|(member, book)| book_row(library, member, book)).collect(),
            authors,
            query,
            previous,
            next,
        })
    });
    respond(found.await)
}

pub async fn isbn(State(app): Shared, Path(raw): Path<String>) -> Response {
    let found = blocking(&app, move |library| {
        match isbn_key(&raw).and_then(|key| library.isbn(key)) {
            Some(member) => Redirect::to(&book_link(library, member)).into_response(),
            None => not_found(),
        }
    });
    respond(found.await)
}

pub async fn random(State(app): Shared) -> Response {
    let seed = RandomState::new().hash_one(SystemTime::now()) as usize;
    let found = blocking(&app, move |library| {
        if library.catalogues.is_empty() {
            return not_found();
        }
        let language = seed % library.catalogues.len();
        let popular = library.pool(language);
        let Some(&(work, _)) =
            popular.get((seed >> 16) % popular.len().clamp(1, RANDOM_DEPTH))
        else {
            return not_found();
        };
        let target = book_link(library, Member { language, work });
        with_cache(Redirect::to(&target).into_response(), NO_STORE)
    });
    respond(found.await)
}

fn id_and_code(segments: Vec<String>) -> Option<(u32, Option<String>)> {
    let mut segments = segments.into_iter();
    Some((number(&segments.next()?)?, segments.next()))
}

pub async fn book(State(app): Shared, Path(segments): Path<Vec<String>>) -> Response {
    let Some((id, code)) = id_and_code(segments) else { return not_found() };
    let (lab, live) = (app.lab(), app.translated());
    let page = blocking(&app, move |library| {
        let member = match resolve(library, "/b", id, code.as_deref()) {
            Ok(member) => member,
            Err(target) => return target.map_or_else(not_found, moved),
        };
        let buy = crate::stores::for_book(library, member, lab.prices(id));
        let page = book_view(library, id, member, lab.work(id), &live, buy);
        page.map_or_else(not_found, render)
    });
    respond(page.await)
}

fn others(
    library: &Library,
    id: u32,
    member: Member,
    extras: &Extras,
    facts: &[Fact],
    page_title: &str,
) -> Vec<Other> {
    let members = library.members(id);
    let other_members = members.iter().filter(|&&other| other != member);
    let mut others: Vec<Other> = other_members
        .filter_map(|&other| {
            let book = library.book(other)?;
            let code = library.code(other);
            Some(Other {
                code: code.to_string(),
                language: language_name(code),
                link: format!("/b/{id}/{code}"),
                title: book.title,
                text: library
                    .description(other)
                    .map(|found| found.text)
                    .unwrap_or_default(),
            })
        })
        .collect();
    let covered: Vec<&str> = members.iter().map(|&member| library.code(member)).collect();
    let descriptions =
        extras.descriptions.iter().filter(|(code, _)| !covered.contains(&&**code));
    others.extend(descriptions.map(|(code, text)| row(code, text)));
    let own = library.code(member);
    for fact in lab::all(facts, "summary").filter(|fact| fact.language != own) {
        match others.iter_mut().find(|other| other.code == fact.language) {
            Some(other) if other.text.is_empty() => other.text = fact.value.clone(),
            Some(_) => {}
            None => others.push(row(&fact.language, &fact.value)),
        }
    }
    let labelled = extras.titles.iter().map(|(code, _)| code.as_str());
    let translated =
        lab::all(facts, "title_translation").map(|fact| fact.detail.as_str());
    for code in labelled.chain(translated).filter(|&code| code != own) {
        if !others.iter().any(|other| other.code == code) {
            others.push(row(code, ""));
        }
    }
    for other in &mut others {
        let titles = other_titles(extras, facts, &other.code);
        other.title = joined_titles(&titles, &other.title, page_title);
    }
    others.sort_by_key(|other| language_order(&other.code));
    others
}

fn row(code: &str, text: &str) -> Other {
    Other {
        code: code.to_string(),
        language: language_name(code),
        link: String::new(),
        title: String::new(),
        text: text.to_string(),
    }
}

fn language_order(code: &str) -> usize {
    builder::LANGUAGES.iter().position(|known| *known == code).unwrap_or(usize::MAX)
}

fn other_titles(extras: &Extras, facts: &[Fact], code: &str) -> Vec<String> {
    let labels = extras.titles.iter().filter(|(known, _)| known == code);
    let mut titles: Vec<String> = labels.map(|(_, title)| title.clone()).collect();
    let translated =
        lab::all(facts, "title_translation").filter(|fact| fact.detail == code);
    titles.extend(translated.map(|fact| fact.value.clone()));
    titles
}

fn distinct<'a>(titles: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut unique: Vec<&str> = Vec::new();
    for title in titles.filter(|title| !title.is_empty()) {
        if !unique.iter().any(|seen| seen.to_lowercase() == title.to_lowercase()) {
            unique.push(title);
        }
    }
    unique
}

fn joined_titles(titles: &[String], catalogue: &str, page_title: &str) -> String {
    let all = titles.iter().map(String::as_str).chain([catalogue]);
    let mut unique = distinct(all);
    if unique.len() > 1 {
        unique.retain(|title| title.to_lowercase() != page_title.to_lowercase());
    }
    unique.join(" / ")
}

fn merged(mut names: Vec<String>, facts: &[Fact], field: &str) -> Vec<String> {
    for fact in lab::all(facts, field) {
        let lower = fact.value.to_lowercase();
        if !names.iter().any(|known| known.to_lowercase().starts_with(&lower)) {
            names.push(lab::describe(fact));
        }
    }
    names
}

fn facts(
    book: &Book,
    extras: &Extras,
    lab_facts: &[Fact],
    code: &str,
) -> Vec<(&'static str, String)> {
    let own_titles = other_titles(extras, lab_facts, code);
    let page_title = book.title.to_lowercase();
    let titles = distinct(own_titles.iter().map(String::as_str));
    let titles: Vec<&str> =
        titles.into_iter().filter(|title| title.to_lowercase() != page_title).collect();
    let lab_original = lab::first(lab_facts, "original_title").map(|fact| &fact.value);
    let original = Some(&extras.original_title).filter(|title| !title.is_empty());
    let original = original.or(lab_original).filter(|title| **title != book.title);
    let words = lab::first(lab_facts, "word_count").map(|fact| fact.value.clone());
    let mut translators = extras.translators.clone();
    let credited = |wanted: &str| {
        let named = extras.contributors.iter().filter(|(role, _)| role == wanted);
        named.map(|(_, name)| name.clone()).collect::<Vec<_>>()
    };
    for name in credited("translator") {
        if !translators.iter().any(|known| known.starts_with(&name)) {
            translators.push(name);
        }
    }
    let translators = merged(translators, lab_facts, "translator");
    let illustrators = merged(credited("illustrator"), lab_facts, "illustrator");
    let facts = [
        ("Original title", original.cloned().unwrap_or_default()),
        ("Translated by", translators.join(", ")),
        ("Illustrated by", illustrators.join(", ")),
        ("Edited by", credited("editor").join(", ")),
        ("Narrated by", credited("narrator").join(", ")),
        ("Also titled", titles.join(" · ")),
        ("Words", words.unwrap_or_default()),
    ];
    facts.into_iter().filter(|(_, value)| !value.is_empty()).collect()
}

fn tags(
    library: &Library,
    id: u32,
    member: Member,
    book: &Book,
    chips: &[String],
) -> Vec<String> {
    let mut found = library.tags(member, book);
    for other in library.members(id).into_iter().filter(|&other| other != member) {
        let Some(theirs) = library.book(other) else { continue };
        for (slug, _) in library.tags(other, &theirs) {
            let known = found.iter().any(|(seen, _)| *seen == slug);
            let label = library.tag_label(member, &slug).filter(|_| !known);
            found.extend(label.map(|label| (slug, label)));
        }
    }
    let mut labels: Vec<String> = found.into_iter().map(|(_, label)| label).collect();
    for chip in chips {
        let same = |label: &String| lab::slugged(label) == lab::slugged(chip);
        if !labels.iter().any(same) {
            labels.push(chip.clone());
        }
    }
    labels
}

fn catalogue_link(library: &Library, title: &str, author: u32) -> String {
    let hits = library.search(title, 5);
    let found =
        hits.iter().filter_map(|hit| hit_member(library, hit)).find(|(_, book)| {
            book.title.eq_ignore_ascii_case(title)
                && book.authors.iter().any(|a| library.author_of(a.number) == author)
        });
    found.map(|(member, _)| book_link(library, member)).unwrap_or_default()
}

fn book_lab(
    library: &Library,
    facts: &[Fact],
    known: &[&str],
    year: u16,
    author: Option<u32>,
) -> View {
    let same_year = |fact: &&Fact| {
        fact.field == "first_published" && fact.year == Some(i32::from(year))
    };
    let shown: Vec<&Fact> = facts
        .iter()
        .filter(|fact| !known.contains(&fact.field) && !SECONDARY.contains(&fact.field))
        .filter(|fact| !same_year(fact))
        .collect();
    lab::view(&shown, &WORK_FIELDS, |fact| {
        let linkable = ["related_work", "comparable_work"].contains(&fact.field);
        match author.filter(|_| linkable) {
            Some(author) => catalogue_link(library, &fact.value, author),
            None => String::new(),
        }
    })
}

fn joined(parts: &[&str], separator: &str) -> String {
    let filled: Vec<&str> =
        parts.iter().copied().filter(|part| !part.is_empty()).collect();
    filled.join(separator)
}

fn summary(page: &BookPage) -> String {
    let lead = match page.free.is_empty() {
        true => page.headline.clone(),
        false => {
            format!("Free ebook: {}", page.headline.trim_end_matches(" · Free ebook"))
        }
    };
    let genres: Vec<&str> =
        page.tags.iter().take(SUMMARY_TAGS).map(String::as_str).collect();
    let known = joined(&[&page.overview, &genres.join(", "), &page.stats], " · ");
    format!("{lead}. {}", joined(&[&page.description, &known], " "))
}

fn book_view(
    library: &Library,
    id: u32,
    member: Member,
    lab_facts: &[Fact],
    live: &Translated,
    buy: Vec<crate::stores::Buy>,
) -> Option<BookPage> {
    let book = library.book(member)?;
    let code = library.code(member);
    let extras = library.work_extras(id, member);
    let own = extras.descriptions.iter().find(|(language, _)| language == code);
    let (description_text, translated) = match library.description(member) {
        Some(found) => (found.text, found.translated),
        None => (own.map(|(_, text)| text.clone()).unwrap_or_default(), false),
    };
    let mut known = Vec::new();
    if !description_text.is_empty() {
        known.push("summary");
    }
    let missing = description_text.is_empty();
    let native = lab::text_in(lab_facts, "summary", code).filter(|_| missing);
    let machine = live.text("translations", code, member.work);
    let machine = machine.filter(|_| missing && native.is_none()).map(str::to_string);
    let translated = translated || machine.is_some();
    let description = native.or(machine).unwrap_or(description_text);
    let series = library.series(member);
    if series.is_some() {
        known.push("series");
    }
    if !extras.original_title.is_empty() {
        known.push("original_title");
    }
    let mut shown: Vec<u32> = vec![id];
    let series_name = series.as_ref().map(|series| match series.position {
        0 => series.name.clone(),
        position => format!("{} #{position}", series.name),
    });
    let series = series.map(|series| {
        shown.extend(series.members.iter().map(|member| library.unified_of(member.work)));
        Shelf {
            link: series_link(library, &series, Some(code)),
            total: series.members.len(),
            rows: rows(library, &series.members[..series.members.len().min(SHELF_BOOKS)]),
            name: series.name,
        }
    });
    let first = book.authors.first().and_then(|author| {
        let found = library.author(author.number, Some(member.language))?;
        let works = found.works.into_iter().map(|work| library.unified_of(work.work));
        let works = works.filter(|id| !shown.contains(id));
        let works = works.filter_map(|id| library.display(id, Some(member.language)));
        Some(((found.number, author.name.clone()), works.take(SHELF_BOOKS).collect()))
    });
    let (author, author_works) = first.unzip();
    let author_works: Vec<Member> = author_works.unwrap_or_default();
    shown.extend(author_works.iter().map(|member| library.unified_of(member.work)));
    let similar = library.similar(member, &shown, SIMILAR_BOOKS);
    let year = (book.year > 0).then(|| book.year.to_string());
    let overview =
        [year.clone(), Some(language_name(code).to_string()), series_name.clone()];
    let editions = extras.editions.iter().map(|edition| EditionRow {
        year: edition.year,
        publisher: edition.publisher.clone(),
        format: format_names(edition.format),
        language: edition_language(&edition.language),
        price: edition.price.clone(),
        isbn: edition.isbn.clone(),
    });
    let links = all_links(&extras.identifiers, lab_facts);
    let free = links.iter().find(|link| link.label == "Project Gutenberg");
    let free = free.map(|link| link.url.clone()).unwrap_or_default();
    let author_name = book.authors.first().map(|first| first.name.as_str());
    let mut credited = HashSet::new();
    let authors = book
        .authors
        .iter()
        .map(|credit| (library.author_of(credit.number), credit.name.clone()));
    let authors = authors.filter(|(number, _)| credited.insert(*number)).collect();
    let listed = series_name.filter(|name| {
        let series = name.split(" #").next().unwrap_or(name);
        !book.title.contains(series)
    });
    let headline = [
        Some(book.title.clone()),
        listed.map(|name| format!("({name})")),
        author_name.filter(|name| !name.is_empty()).map(|name| format!("by {name}")),
        (!free.is_empty()).then(|| "· Free ebook".to_string()),
    ];
    let headline = headline.into_iter().flatten().collect::<Vec<_>>().join(" ");
    let others = others(library, id, member, &extras, lab_facts, &book.title);
    let (others, titled) = others.into_iter().partition(|other| !other.text.is_empty());
    let author_id = author.as_ref().map(|(number, _)| *number);
    let view = book_lab(library, lab_facts, &known, book.year as u16, author_id);
    let mut page = BookPage {
        headline,
        summary: String::new(),
        free,
        details: view.details,
        link: book_link(library, member),
        data: String::new(),
        crumbs: String::new(),
        code: code.to_string(),
        cover: cover_path(&book, COVER).unwrap_or_default(),
        icon: cover_path(&book, THUMBNAIL).unwrap_or_default(),
        authors,
        overview: overview.into_iter().flatten().collect::<Vec<_>>().join(" · "),
        stats: stats(library, member),
        links,
        buy,
        tags: tags(library, id, member, &book, &view.chips),
        facts: facts(&book, &extras, lab_facts, code),
        others,
        titled,
        author_rows: rows(library, &author_works),
        rows: rows(library, &similar),
        editions: editions.collect(),
        title: book.title.clone(),
        subtitle: book.subtitle.clone(),
        description,
        translated,
        series,
        author,
    };
    page.data = book_data(library, member, &page, year, lab_facts);
    page.crumbs = breadcrumbs(&page);
    page.summary = summary(&page);
    Some(page)
}

pub async fn author(
    State(app): Shared,
    Path(segments): Path<Vec<String>>,
    Query(params): Query<Params>,
) -> Response {
    let Some((number, code)) = id_and_code(segments) else { return not_found() };
    let page = params.p.min(MAX_PAGE);
    let (lab, live) = (app.lab(), app.translated());
    let found = blocking(&app, move |library| {
        let wanted = match code.as_deref().map(|code| library.language(code)) {
            Some(None) => return not_found(),
            found => found.flatten(),
        };
        let bare = code.is_none();
        let suffix = code.map(|code| format!("/{code}")).unwrap_or_default();
        if library.author_of(number) != number {
            return moved(format!("/a/{}{suffix}", library.author_of(number)));
        }
        let languages = library.author_languages(number);
        let Some(&first) = languages.first() else { return not_found() };
        let code_of = |language: usize| library.catalogues[language].language.as_str();
        let language = wanted.unwrap_or(first);
        if !languages.contains(&language) {
            return moved(format!("/a/{number}/{}", code_of(first)));
        }
        let page_code = code_of(language);
        let base = format!("/a/{number}/{page_code}");
        if bare {
            return moved(base);
        }
        let Some(author) = library.author(number, Some(language)) else {
            return not_found();
        };
        let total = author.works.len();
        let mut works = author.works.clone();
        works.sort_by_key(|&member| {
            match library.facts(member).map(|facts| facts.year) {
                Some(0) | None => u32::MAX,
                Some(year) => year,
            }
        });
        let codes = languages.iter().map(|&language| code_of(language));
        let alternates = alternates(&format!("/a/{number}"), codes);
        let series = author_series(library, &author.works, page_code);
        let Some(pager) = pager(&base, page, total) else { return moved(base) };
        let mut identifiers = author.person.identifiers;
        if photo_path(number, PHOTO).is_some() {
            identifiers.insert(0, format!("ol:OL{number}A"));
        }
        let dates = match (author.born, author.person.died) {
            (0, 0) => String::new(),
            (born, 0) => format!("Born {born}"),
            (0, died) => format!("Died {died}"),
            (born, died) => format!("{born}–{died}"),
        };
        let facts = lab.author(number);
        let stored = library.bio(number, &author.person.bio, page_code, &live);
        let native = lab::text_in(facts, "bio", page_code);
        let (bio, translated) = chosen_bio(stored, native, page_code);
        let bio = bio.replace("**", "");
        let pseudonyms = lab::values(facts, "pseudonym");
        let names = lab::aliases(&author.name, &author.person.names, &pseudonyms);
        let names = names.join(" · ");
        let links = all_links(&identifiers, facts);
        let same_as: Vec<&str> = links.iter().map(|link| link.url.as_str()).collect();
        let mut data = json!({
            "@type": "Person",
            "name": author.name,
            "url": format!("https://shlf.bid{base}"),
            "alternateName": author.person.names,
            "description": bio,
            "image": photo_path(number, PHOTO).map(|path| format!("https://shlf.bid{path}")),
            "sameAs": same_as,
        });
        extend(&mut data, person_lab_data(facts));
        let data = linked_data(data);
        render(AuthorPage {
            books: books(total),
            alternates,
            series,
            link: pager.link,
            data,
            name: author.name,
            dates,
            names,
            bio,
            translated,
            details: author_details(library, facts),
            missing: missing_works(facts),
            awards: author_awards(facts),
            others: author_others(library, number, facts, page_code),
            photo: photo_path(number, PHOTO).unwrap_or_default(),
            links,
            rows: rows_in(library, &lab, &live, &works[pager.shown], page_code),
            previous: pager.previous,
            next: pager.next,
        })
    });
    respond(found.await)
}

pub fn pretty_date(value: &str) -> String {
    const MONTHS: &str = "January February March April May June July August September \
        October November December";
    if let Some(rest) = value.strip_prefix('-') {
        let year = rest.split('-').next().unwrap_or(rest).trim_start_matches('0');
        return format!("{year} BC");
    }
    let parts: Vec<&str> = value.split('-').collect();
    let [year, month, day] = parts.as_slice() else { return value.to_string() };
    let month: usize = month.parse().unwrap_or(0);
    let day: u32 = day.parse().unwrap_or(0);
    match MONTHS.split_whitespace().nth(month.wrapping_sub(1)) {
        Some(name) if day > 0 => format!("{day} {name} {year}"),
        _ => value.to_string(),
    }
}

pub(crate) fn chosen_bio(
    stored: Description,
    native: Option<String>,
    code: &str,
) -> (String, bool) {
    match native {
        Some(text) if stored.text.is_empty() || code != "en" => (text, false),
        _ => (stored.text, stored.translated),
    }
}

fn author_link(library: &Library, name: &str) -> String {
    let hits = library.search(name, 5);
    let authors = hits.iter().flat_map(|hit| &hit.books).flat_map(|book| &book.authors);
    let found = authors.into_iter().find(|author| author.name.eq_ignore_ascii_case(name));
    let Some(author) = found else { return String::new() };
    let number = library.author_of(author.number);
    let Some(&language) = library.author_languages(number).first() else {
        return String::new();
    };
    format!("/a/{number}/{}", library.catalogues[language].language)
}

fn plain(label: &'static str, texts: Vec<String>) -> Option<Detail> {
    let items = texts.into_iter().filter(|text| !text.is_empty());
    let items: Vec<Item> = items.map(|text| Item { text, link: String::new() }).collect();
    (!items.is_empty()).then_some(Detail { label, items })
}

fn life(facts: &[Fact], date: &str, place: &str) -> Vec<String> {
    let date = lab::first(facts, date).map(|fact| pretty_date(&fact.value));
    let place = lab::first(facts, place).map(|fact| fact.value.clone());
    let joined: Vec<String> = [date, place].into_iter().flatten().collect();
    vec![joined.join(", ")]
}

fn author_details(library: &Library, facts: &[Fact]) -> Vec<Detail> {
    let described = |field: &str| lab::all(facts, field).map(lab::describe).collect();
    let influences = lab::all(facts, "influence").map(|fact| Item {
        text: fact.value.clone(),
        link: author_link(library, &fact.value),
    });
    let influences = influences.collect::<Vec<_>>();
    let influences = (!influences.is_empty())
        .then_some(Detail { label: "Influences", items: influences });
    [
        plain("Born", life(facts, "born", "birthplace")),
        plain("Died", life(facts, "died", "deathplace")),
        plain("Nationality", described("nationality")),
        plain("Writes in", described("writing_language")),
        plain("Movement", described("movement")),
        plain("Occupations", lab::occupations(&lab::values(facts, "occupation"))),
        plain("Education", described("education")),
        influences,
    ]
    .into_iter()
    .flatten()
    .collect()
}

const COMPANIONS: &str =
    "guide|companion|handbook|box set|boxed set|collection|omnibus|coloring|journal";

fn missing_works(facts: &[Fact]) -> Vec<Item> {
    let found = lab::all(facts, "missing_work").filter(|fact| {
        let lower = fact.value.to_lowercase();
        !COMPANIONS.split('|').any(|word| lower.contains(word))
    });
    found
        .map(|fact| Item {
            text: lab::describe(fact),
            link: fact.sources.first().cloned().unwrap_or_default(),
        })
        .collect()
}

type Outcome = (String, Option<i32>);

fn author_awards(facts: &[Fact]) -> Vec<(String, String)> {
    let mut groups: Vec<(String, Vec<Outcome>)> = Vec::new();
    let personal = lab::all(facts, "award").filter(|fact| !fact.value.contains(": "));
    for fact in personal {
        let result = if fact.detail.is_empty() { "won" } else { &fact.detail };
        let entry = (result.to_string(), fact.year);
        match groups.iter_mut().find(|(name, _)| *name == fact.value) {
            Some((_, entries)) => entries.push(entry),
            None => groups.push((fact.value.clone(), vec![entry])),
        }
    }
    groups.into_iter().map(|(name, entries)| (name, award_summary(entries))).collect()
}

fn award_summary(mut entries: Vec<Outcome>) -> String {
    entries.sort_by_key(|(result, year)| (result != "won", result.clone(), *year));
    let mut parts: Vec<String> = Vec::new();
    for (result, year) in &entries {
        let year = year.map(|year| year.to_string()).unwrap_or_default();
        let joined = parts.last_mut().filter(|part| part.starts_with(result.as_str()));
        match joined {
            Some(part) if !year.is_empty() => part.push_str(&format!(", {year}")),
            Some(_) => {}
            None => parts.push(format!("{result} {year}").trim().to_string()),
        }
    }
    parts.join("; ")
}

fn author_others(
    library: &Library,
    number: u32,
    facts: &[Fact],
    code: &str,
) -> Vec<Other> {
    let languages = library.author_languages(number);
    let pages: Vec<&str> = languages
        .iter()
        .map(|&language| library.catalogues[language].language.as_str())
        .collect();
    let bios = lab::all(facts, "bio").filter(|fact| fact.language != code);
    bios.map(|fact| Other {
        code: fact.language.clone(),
        language: language_name(&fact.language),
        link: match pages.contains(&fact.language.as_str()) {
            true => format!("/a/{number}/{}", fact.language),
            false => String::new(),
        },
        title: String::new(),
        text: fact.value.clone(),
    })
    .collect()
}

fn person_lab_data(facts: &[Fact]) -> Value {
    let place = |field: &str| {
        let found = lab::first(facts, field);
        found.map(|fact| json!({"@type": "Place", "name": fact.value}))
    };
    let mut names = lab::values(facts, "pseudonym");
    names.extend(lab::values(facts, "legal_name"));
    json!({
        "alternateName": names,
        "birthDate": lab::first(facts, "born").map(|fact| fact.value.clone()),
        "deathDate": lab::first(facts, "died").map(|fact| fact.value.clone()),
        "birthPlace": place("birthplace"),
        "deathPlace": place("deathplace"),
        "nationality": names_of(facts, "nationality", "Country"),
        "award": author_awards(facts)
            .into_iter()
            .map(|(name, summary)| format!("{name} ({summary})"))
            .collect::<Vec<_>>(),
        "jobTitle": lab::occupations(&lab::values(facts, "occupation")),
        "hasOccupation": lab::occupations(&lab::values(facts, "occupation"))
            .iter()
            .map(|name| json!({"@type": "Occupation", "name": name}))
            .collect::<Vec<_>>(),
        "alumniOf": names_of(facts, "education", "EducationalOrganization"),
    })
}

pub async fn series(
    State(app): Shared,
    Path(segments): Path<Vec<String>>,
    Query(params): Query<Params>,
) -> Response {
    let Some((id, code)) = id_and_code(segments) else { return not_found() };
    let page = params.p.min(MAX_PAGE);
    let found = blocking(&app, move |library| {
        let member = match resolve(library, "/series", id, code.as_deref()) {
            Ok(member) => member,
            Err(target) => return target.map_or_else(not_found, moved),
        };
        let codes = library
            .members(id)
            .into_iter()
            .filter(|&other| library.series(other).is_some());
        let codes: Vec<&str> = codes.map(|other| library.code(other)).collect();
        let Some(series) = library.series(member) else {
            let listed = codes.first().map(|code| format!("/series/{id}/{code}"));
            return listed.map_or_else(not_found, moved);
        };
        let base = format!("/series/{id}/{}", library.code(member));
        if code.is_none() {
            return moved(base);
        }
        let total = series.members.len();
        let Some(Pager { shown, link, previous, next }) = pager(&base, page, total)
        else {
            return moved(base);
        };
        let offset = &series.positions[shown.start..];
        let mut shown_rows = rows(library, &series.members[shown]);
        for (row, position) in shown_rows.iter_mut().zip(offset) {
            row.detail = format!("#{position} · {}", row.detail);
        }
        let authors = series_authors(library, &series.members);
        let by = authors.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>();
        let by = match by.is_empty() {
            true => String::new(),
            false => format!(" by {}", by.join(", ")),
        };
        let note = format!("{} in reading order{by}", books(total));
        let titles = shown_rows.iter().take(SUMMARY_TITLES);
        let titles: Vec<&str> = titles.map(|row| row.title.as_str()).collect();
        let summary = format!("{note}: {}", titles.join(", "));
        let data = series_data(&series.name, &link, &authors, &shown_rows, offset);
        render(SeriesPage {
            books: books(total),
            by: authors
                .first()
                .map(|(_, name)| format!(" by {name}"))
                .unwrap_or_default(),
            summary,
            alternates: alternates(&format!("/series/{id}"), codes.into_iter()),
            link,
            note,
            authors,
            data,
            name: series.name,
            rows: shown_rows,
            previous,
            next,
        })
    });
    respond(found.await)
}

fn series_authors(library: &Library, members: &[Member]) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    let books = members.iter().filter_map(|&member| library.book(member));
    for book in books {
        let Some(author) = book.authors.first() else { continue };
        let number = library.author_of(author.number);
        if seen.insert(number) {
            found.push((format!("/a/{number}/{}", book.language), author.name.clone()));
        }
    }
    found.truncate(3);
    found
}

fn series_data(
    name: &str,
    link: &str,
    authors: &[(String, String)],
    rows: &[Row],
    positions: &[u32],
) -> String {
    let parts = rows.iter().zip(positions).map(|(row, position)| {
        json!({"@type": "Book", "name": row.title, "position": position,
            "url": format!("https://shlf.bid{}", row.link)})
    });
    let authors = authors.iter().map(|(link, name)| {
        json!({"@type": "Person", "name": name, "url": format!("https://shlf.bid{link}")})
    });
    linked_data(json!({
        "@type": "BookSeries",
        "name": name,
        "url": format!("https://shlf.bid{link}"),
        "author": authors.collect::<Vec<_>>(),
        "hasPart": parts.collect::<Vec<_>>(),
    }))
}

const SITEMAP_BOOKS: usize = 15_000;

type Entry = (String, Option<String>);

fn sitemap_xml(tag: &str, links: impl Iterator<Item = Entry>) -> Response {
    let image = |path: String| {
        format!(
            "<image:image><image:loc>https://shlf.bid{path}</image:loc></image:image>"
        )
    };
    let entries: String = links
        .map(|(link, picture)| {
            let picture = picture.map(image).unwrap_or_default();
            format!("<{tag}><loc>https://shlf.bid{link}</loc>{picture}</{tag}>")
        })
        .collect();
    let set = if tag == "url" { "urlset" } else { "sitemapindex" };
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <{set} xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\" \
         xmlns:image=\"http://www.google.com/schemas/sitemap-image/1.1\">{entries}</{set}>"
    );
    let headers = [(header::CONTENT_TYPE, "application/xml; charset=utf-8")];
    with_cache((headers, body).into_response(), CACHE_DAILY)
}

pub async fn sitemaps(State(app): Shared) -> Response {
    let page = blocking(&app, |library| {
        let links = library.catalogues.iter().flat_map(|catalogue| {
            let chunks = (catalogue.work_count() as usize).div_ceil(SITEMAP_BOOKS);
            let code = &catalogue.language;
            (0..chunks).map(move |chunk| (format!("/sitemap/{code}-{chunk}.xml"), None))
        });
        let pages = std::iter::once(("/sitemap/pages.xml".to_string(), None));
        sitemap_xml("sitemap", pages.chain(links))
    });
    respond(page.await)
}

fn sitemap_chunk(file: &str) -> Option<(String, usize)> {
    let (code, chunk) = file.strip_suffix(".xml")?.rsplit_once('-')?;
    Some((code.to_string(), chunk.parse().ok()?))
}

pub async fn sitemap(State(app): Shared, Path(file): Path<String>) -> Response {
    if file == "pages.xml" {
        let pages = ["/", "/api", "/docs", "/lost-books"];
        return sitemap_xml(
            "url",
            pages.map(|page| (page.to_string(), None)).into_iter(),
        );
    }
    let Some((code, chunk)) = sitemap_chunk(&file) else { return not_found() };
    let page = blocking(&app, move |library| {
        let Some(language) = library.language(&code) else { return not_found() };
        let catalogue = &library.catalogues[language];
        let mut works = catalogue.works().to_vec();
        works.sort_by_cached_key(|&work| Reverse(catalogue.score(work) as u64));
        let Some(works) = works.chunks(SITEMAP_BOOKS).nth(chunk) else {
            return not_found();
        };
        let mut seen = HashSet::new();
        let first = (chunk == 0).then(|| (format!("/l/{code}"), None));
        let mut links: Vec<Entry> = first.into_iter().collect();
        for &work in works {
            let member = Member { language, work };
            let Some(book) = library.book(member) else { continue };
            let link = Some((book_link(library, member), cover_path(&book, COVER)));
            let author = book.authors.first().map(|a| library.author_of(a.number));
            let author = author
                .filter(|&id| id > 0)
                .map(|id| (format!("/a/{id}/{code}"), photo_path(id, PHOTO)));
            let series = library.series(member);
            let series = series.map(|s| series_link(library, &s, Some(&code)));
            let series = series.filter(|link| !link.is_empty()).map(|link| (link, None));
            let found = [link, author, series].into_iter().flatten();
            links.extend(found.filter(|(link, _)| seen.insert(link.clone())));
        }
        sitemap_xml("url", links.into_iter())
    });
    respond(page.await)
}

pub async fn catalogue(
    State(app): Shared,
    Path(code): Path<String>,
    Query(params): Query<Params>,
) -> Response {
    let page = params.p.min(MAX_PAGE);
    let found = blocking(&app, move |library| {
        let Some(language) = library.language(&code) else { return not_found() };
        let popular = library.pool(language);
        let base = format!("/l/{code}");
        let Some(Pager { shown, link, previous, next }) =
            pager(&base, page, popular.len())
        else {
            return moved(base);
        };
        let shown: Vec<Member> =
            popular[shown].iter().map(|&(work, _)| Member { language, work }).collect();
        let total = library.catalogues[language].work_count();
        render(ListPage {
            link,
            kind: format!("popular {} books", language_name(&code)),
            name: native_name(&code).to_string(),
            note: format!(
                "{} books in {}, most read first",
                grouped(total),
                language_name(&code)
            ),
            start: page * LIST_PER_PAGE + 1,
            rows: rows(library, &shown),
            previous,
            next,
        })
    });
    respond(found.await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_slice_the_list_and_link_their_neighbours() {
        let first = pager("/l/en", 0, 120).unwrap();
        assert_eq!((first.shown, first.link.as_str()), (0..50, "/l/en"));
        assert_eq!((first.previous, first.next.as_deref()), (None, Some("/l/en?p=1")));
        let last = pager("/l/en", 2, 120).unwrap();
        assert_eq!((last.shown, last.link.as_str()), (100..120, "/l/en?p=2"));
        assert_eq!((last.previous.as_deref(), last.next), (Some("/l/en?p=1"), None));
        assert!(pager("/l/en", 3, 120).is_none());
        assert!(pager("/l/en", 0, 0).is_some_and(|empty| empty.shown.is_empty()));
    }
}
