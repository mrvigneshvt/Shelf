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

mod author;
mod book;
mod search;
mod series;

pub use author::*;
pub use book::*;
pub use search::*;
pub use series::*;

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
#[template(path = "missing.html")]
struct Missing;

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
    (StatusCode::NOT_FOUND, render(Missing)).into_response()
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

fn id_and_code(segments: Vec<String>) -> Option<(u32, Option<String>)> {
    let mut segments = segments.into_iter();
    Some((number(&segments.next()?)?, segments.next()))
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
