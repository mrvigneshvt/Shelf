use crate::http::{ApiError, NO_STORE, with_cache};
use crate::images::{cover_url, isbn10};
use crate::lab::{self, Fact};
use crate::library::{Choice, Library, Member, isbn_key, language_name};
use crate::pages::{
    MAX_PAGE, PHOTO, RANDOM_DEPTH, extend, format_names, hit_member, is_named, moved,
    photo_path, rating_rank,
};
use crate::translated::Translated;
use crate::{App, blocking, number};
use axum::Json;
use axum::extract::{Path, Query, RawQuery, State};
use axum::response::{IntoResponse, Response};
use builder::reader::{Book, isbn_of};
use builder::search::{Hit, tokenize};
use builder::sidecar::{Edition, Extras};
use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Borrow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::Arc;

mod authors;
mod isbn;
mod works;

pub use authors::*;
pub use isbn::*;
pub use works::*;

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 250;
const MAX_SIMILAR: usize = 50;
const MAX_BOOKS: usize = 2500;
const MAX_IDS: usize = 50;
const MAX_SEEDS: usize = 10;
const SUGGEST_WORKS: usize = 6;
const SUGGEST_AUTHORS: usize = 2;
const SIMILAR_LIMIT: usize = 12;
const FILTERED_DEPTH: usize = 500;
const NAME_HITS: usize = 50;
const NAME_LIMIT: usize = 5;
const MAX_NAMES: usize = 20;
const RANK_DAMPING: f64 = 10.0;
const RANDOM_TRIES: usize = 200;
const RARE_MATCHES: usize = 50;
const SORTS: [&str; 5] = ["popular", "year", "newest", "title", "rating"];

type Shared = State<Arc<App>>;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Params {
    q: String,
    page: Option<String>,
    limit: Option<String>,
    language: Option<String>,
    author: Option<String>,
    tag: Option<String>,
    year_from: Option<String>,
    year_to: Option<String>,
    cover: Option<String>,
    sort: Option<String>,
    ids: Option<String>,
    isbns: Option<String>,
}

struct Filter {
    language: Option<String>,
    author: Option<u32>,
    tag: Option<String>,
    years: (u32, u32),
    cover: Option<bool>,
}

impl Filter {
    fn is_open(&self) -> bool {
        self.language.is_none() && self.keeps_whole_catalogue()
    }

    fn keeps_whole_catalogue(&self) -> bool {
        self.author.is_none()
            && self.tag.is_none()
            && self.years == (0, u32::MAX)
            && self.cover.is_none()
    }

    fn tagged(&self, library: &Library, member: Member, tags: &[u8]) -> bool {
        self.tag.as_deref().is_none_or(|slug| library.has_tag(member, tags, slug))
    }

    fn accepts(&self, library: &Library, member: Member, book: &Book) -> bool {
        let written_by = |wanted: u32| {
            book.authors.iter().any(|author| library.author_of(author.number) == wanted)
        };
        let dated = self.years == (0, u32::MAX)
            || book.year > 0 && (self.years.0..=self.years.1).contains(&book.year);
        dated
            && self.language.as_deref().is_none_or(|code| library.code(member) == code)
            && self.author.is_none_or(written_by)
            && self.cover.is_none_or(|wanted| cover_url(book).is_some() == wanted)
            && self.tagged(library, member, &book.tags)
    }
}

fn parsed<T: std::str::FromStr>(name: &str, raw: &str) -> Result<T, ApiError> {
    raw.parse().map_err(|_| ApiError::invalid(format!("{name} must be a number")))
}

fn id_of(name: &str, raw: &str) -> Result<u32, ApiError> {
    number(raw).ok_or_else(|| ApiError::invalid(format!("{name} must be a number")))
}

fn bounded(
    name: &str,
    raw: Option<&str>,
    default: usize,
    max: usize,
) -> Result<usize, ApiError> {
    let value = raw.map_or(Ok(default), |raw| parsed(name, raw))?;
    if !(1..=max).contains(&value) {
        return Err(ApiError::invalid(format!("{name} must be 1-{max}")));
    }
    Ok(value)
}

fn paging(params: &Params) -> Result<(usize, usize), ApiError> {
    let page = bounded("page", params.page.as_deref(), 1, MAX_PAGE)?;
    let limit = bounded("limit", params.limit.as_deref(), DEFAULT_LIMIT, MAX_LIMIT)?;
    if page * limit > MAX_BOOKS {
        return Err(ApiError::invalid(format!("page * limit must be 1-{MAX_BOOKS}")));
    }
    Ok((page, limit))
}

fn language_of(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    match raw.filter(|code| !code.is_empty()) {
        Some(code) if !builder::LANGUAGES.contains(&code) => {
            Err(ApiError::invalid("language must be a catalogue code like en or de"))
        }
        code => Ok(code.map(str::to_string)),
    }
}

fn year_of(name: &str, raw: Option<&str>, default: u32) -> Result<u32, ApiError> {
    raw.map_or(Ok(default), |raw| id_of(name, raw))
}

fn filter_of(params: &Params) -> Result<Filter, ApiError> {
    let cover = match params.cover.as_deref() {
        None => None,
        Some("true") => Some(true),
        Some("false") => Some(false),
        Some(_) => return Err(ApiError::invalid("cover must be true or false")),
    };
    let author = params.author.as_deref().map(|raw| id_of("author", raw)).transpose()?;
    let years = (
        year_of("year_from", params.year_from.as_deref(), 0)?,
        year_of("year_to", params.year_to.as_deref(), u32::MAX)?,
    );
    Ok(Filter {
        language: language_of(params.language.as_deref())?,
        author,
        tag: params.tag.clone().filter(|tag| !tag.is_empty()),
        years,
        cover,
    })
}

fn sort_of(raw: Option<&str>) -> Result<String, ApiError> {
    let sort = raw.unwrap_or("popular");
    if !SORTS.contains(&sort) {
        return Err(ApiError::invalid(format!(
            "sort must be one of {}",
            SORTS.join(", ")
        )));
    }
    Ok(sort.to_string())
}

fn list_of(name: &str, raw: Option<&str>) -> Result<Vec<String>, ApiError> {
    let items: Vec<String> = raw
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect();
    if !(1..=MAX_IDS).contains(&items.len()) {
        return Err(ApiError::invalid(format!("{name} needs 1-{MAX_IDS} values")));
    }
    Ok(items)
}

fn ids_of(raw: Option<&str>) -> Result<Vec<u32>, ApiError> {
    list_of("ids", raw)?.iter().map(|id| id_of("ids", id)).collect()
}

fn strip(mut value: Value) -> Value {
    if let Value::Object(fields) = &mut value {
        fields.retain(|_, field| !field.is_null() && field.as_str() != Some(""));
    }
    value
}

fn reply(result: Option<Result<Value, ApiError>>) -> Response {
    match result {
        Some(Ok(body)) => Json(body).into_response(),
        Some(Err(error)) => error.into_response(),
        None => ApiError::unavailable().into_response(),
    }
}

fn loaded(found: Option<Response>) -> Response {
    found.unwrap_or_else(|| ApiError::unavailable().into_response())
}

fn elsewhere(choice: Choice, what: &str, path: &str, query: Option<&str>) -> Response {
    let Choice::Moved(to) = choice else {
        return ApiError::not_found(what).into_response();
    };
    let query = query.map(|query| format!("?{query}")).unwrap_or_default();
    moved(format!("/api/v1/{path}/{to}{query}"))
}

fn objects(pairs: &[(String, String)], [first, second]: [&str; 2]) -> Vec<Value> {
    pairs.iter().map(|(one, two)| json!({ first: one, second: two })).collect()
}

fn stats(library: &Library, member: Member) -> Option<Value> {
    let found = library.popularity(member).filter(|found| found.readers > 0)?;
    let rating = (found.rating * 100.0).round() / 100.0;
    Some(strip(json!({
        "readers": found.readers,
        "ratings": found.ratings,
        "rating": (found.ratings > 0).then_some(rating),
        "editions": found.editions,
    })))
}

fn summary(library: &Library, member: Member, book: &Book) -> Value {
    let authors = book.authors.iter();
    let authors = authors.map(|author| json!({"id": author.number, "name": author.name}));
    strip(json!({
        "id": library.unified_of(member.work),
        "language": library.code(member),
        "title": book.title,
        "subtitle": book.subtitle,
        "authors": authors.collect::<Vec<_>>(),
        "year": (book.year > 0).then_some(book.year),
        "cover": cover_url(book).map(|_| true),
        "stats": stats(library, member),
    }))
}

fn summary_of(library: &Library, member: Member) -> Option<Value> {
    Some(summary(library, member, &library.book(member)?))
}

fn summaries(library: &Library, members: &[Member]) -> Vec<Value> {
    members.iter().filter_map(|&member| summary_of(library, member)).collect()
}

fn listing<B: Borrow<Book>>(
    library: &Library,
    books: impl Iterator<Item = (Member, B)>,
    (page, limit): (usize, usize),
) -> Value {
    let mut shown: Vec<_> = books.skip((page - 1) * limit).take(limit + 1).collect();
    let more = shown.len() > limit;
    shown.truncate(limit);
    let results = shown.iter();
    let results = results.map(|(member, book)| summary(library, *member, book.borrow()));
    json!({ "more": more, "results": results.collect::<Vec<_>>() })
}

fn ordered<'a>(
    library: &Library,
    books: impl Iterator<Item = (Member, Book)> + 'a,
    sort: &str,
) -> Box<dyn Iterator<Item = (Member, Book)> + 'a> {
    if sort == "popular" {
        return Box::new(books);
    }
    let mut books: Vec<(Member, Book)> = books.collect();
    let year = |book: &Book| if book.year == 0 { u32::MAX } else { book.year };
    match sort {
        "year" => books.sort_by_key(|(_, book)| year(book)),
        "newest" => books.sort_by_key(|(_, book)| Reverse(book.year)),
        "rating" => {
            books.sort_by_key(|&(member, _)| Reverse(rating_rank(library, member)))
        }
        _ => books.sort_by_cached_key(|(_, book)| book.title.to_lowercase()),
    }
    Box::new(books.into_iter())
}

fn pick<'a>(
    library: &Library,
    hit: &'a Hit,
    code: Option<&str>,
) -> Option<(Member, &'a Book)> {
    let Some(code) = code else { return hit_member(library, hit) };
    let book = hit.books.iter().find(|book| book.language == code)?;
    Some((Member { language: library.language(code)?, work: book.work }, book))
}

fn browse<'a>(
    library: &'a Library,
    filter: &'a Filter,
) -> impl Iterator<Item = (Member, Book)> + 'a {
    let chosen = filter.language.as_deref().map(|code| library.language(code));
    let mut seen = HashSet::new();
    (0..library.catalogues.len())
        .filter(move |&language| chosen.is_none_or(|chosen| chosen == Some(language)))
        .flat_map(|language| {
            let pool = library.pool(language).iter();
            pool.map(move |(work, tags)| (Member { language, work: *work }, tags))
        })
        .filter(|(member, tags)| filter.tagged(library, *member, tags))
        .filter_map(|(member, _)| Some((member, library.book(member)?)))
        .filter(|(member, book)| filter.accepts(library, *member, book))
        .filter(move |(member, _)| seen.insert(library.unified_of(member.work)))
}

pub async fn search(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let (page, limit) = paging(&params)?;
    let filter = filter_of(&params)?;
    let query = params.q.trim().to_string();
    let found = blocking(&app, move |library| {
        if query.is_empty() {
            return Ok(listing(library, browse(library, &filter), (page, limit)));
        }
        let wanted = page * limit + 1;
        let depth = if filter.is_open() { wanted } else { wanted.max(FILTERED_DEPTH) };
        let hits = library.search(&query, depth);
        let matching = hits
            .iter()
            .filter_map(|hit| pick(library, hit, filter.language.as_deref()))
            .filter(|(member, book)| filter.accepts(library, *member, book));
        Ok(listing(library, matching, (page, limit)))
    });
    Ok(reply(found.await))
}

fn suggestions(library: &Library, query: &str, code: Option<&str>) -> Vec<Value> {
    let depth = if code.is_some() { NAME_HITS } else { SUGGEST_WORKS };
    let hits = library.search(query, depth);
    let words = tokenize(query);
    let mut seen = HashSet::new();
    let credited = hits.iter().flat_map(|hit| &hit.books).flat_map(|book| &book.authors);
    let named = credited
        .filter(|author| is_named(&words, &author.name) && seen.insert(author.number));
    let authors = named.take(SUGGEST_AUTHORS).map(
        |author| json!({"kind": "author", "id": author.number, "label": author.name}),
    );
    let found = hits.iter().filter_map(|hit| Some((hit.work, pick(library, hit, code)?)));
    let works = found.take(SUGGEST_WORKS).map(|(work, (member, book))| {
        strip(json!({
            "kind": "work",
            "id": work,
            "language": library.code(member),
            "label": book.title,
            "author": book.authors.first().map(|author| &author.name),
            "year": (book.year > 0).then_some(book.year),
        }))
    });
    authors.chain(works).collect()
}

pub async fn suggest(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let found = suggestions(library, params.q.trim_start(), code.as_deref());
        Ok(json!({ "suggestions": found }))
    });
    Ok(reply(found.await))
}

pub async fn languages(State(app): Shared) -> Response {
    let found = blocking(&app, |library| {
        let mut languages: Vec<Value> = library
            .catalogues
            .iter()
            .map(|catalogue| {
                let code = &catalogue.language;
                json!({
                    "code": code,
                    "name": language_name(code),
                    "works": catalogue.work_count(),
                })
            })
            .collect();
        languages.sort_by_key(|language| Reverse(language["works"].as_u64()));
        Ok(json!({ "languages": languages }))
    });
    reply(found.await)
}

pub async fn tags(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let code = language_of(params.language.as_deref())?.unwrap_or_else(|| "en".into());
    let found = blocking(&app, move |library| {
        let language =
            library.language(&code).ok_or_else(|| ApiError::not_found("Language"))?;
        let tags = library.tag_list(language).into_iter();
        let tags = tags.map(|(slug, label, kind, works)| {
            json!({ "slug": slug, "label": label, "category": kind, "works": works })
        });
        Ok(json!({ "tags": tags.collect::<Vec<_>>() }))
    });
    Ok(reply(found.await))
}

pub async fn catalogue(
    State(app): Shared,
    Path(code): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let paging = paging(&params)?;
    let sort = sort_of(params.sort.as_deref())?;
    let filter = filter_of(&Params { language: Some(code.clone()), ..params })?;
    let found = blocking(&app, move |library| {
        let language =
            library.language(&code).ok_or_else(|| ApiError::not_found("Language"))?;
        let books: Vec<_> = browse(library, &filter).collect();
        let total = match filter.keeps_whole_catalogue() {
            true => library.catalogues[language].work_count() as usize,
            false => books.len(),
        };
        let books = ordered(library, books.into_iter(), &sort);
        let mut body = listing(library, books, paging);
        body["total"] = json!(total);
        Ok(body)
    });
    Ok(reply(found.await))
}

pub async fn fallback() -> ApiError {
    ApiError::not_found("Endpoint")
}
