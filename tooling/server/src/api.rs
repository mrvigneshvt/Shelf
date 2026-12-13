mod authors;
mod books;
mod lists;

use crate::{
    Loaded, MAX_PAGE,
    books::{COVERED, Edition, Tag},
    moved,
    names::record_page,
    shelf::{Found, Shelf, is_open_library, isbn_key, isbn13},
};
use axum::{
    Json, Router,
    extract::Query,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{cmp::Reverse, collections::HashSet, fmt::Display, str::FromStr};

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 250;
const MAX_BOOKS: usize = 2500;
const MAX_IDS: usize = 50;
/// How deep lists without a language look into each catalogue.
const MOST_READ: usize = 25_000;
const WELL_RATED: u32 = 50;
const SORTS: [&str; 5] = ["popular", "year", "newest", "title", "rating"];

pub use lists::named_authors;

type Answer = Result<Response, Error>;

pub fn router() -> Router {
    let api = Router::new()
        .route("/search", get(lists::search))
        .route("/suggest", get(lists::suggest))
        .route("/works", get(books::several))
        .route("/works/{id}", get(books::one))
        .route("/similar/{id}", get(books::similar))
        .route("/recommend", get(books::recommended))
        .route("/random", get(lists::random))
        .route("/authors", get(authors::search))
        .route("/authors/{id}", get(authors::one))
        .route("/authors/{id}/works", get(authors::works))
        .route("/series", get(lists::search_series))
        .route("/series/{id}", get(lists::series))
        .route("/isbn", get(books::isbns))
        .route("/isbn/{isbn}", get(books::isbn))
        .route("/isbn/{isbn}/check", get(books::checked_isbn))
        .route("/languages", get(lists::languages))
        .route("/tags", get(lists::tags))
        .route("/catalogue/{language}", get(lists::catalogue));
    Router::new()
        .nest("/api/v1", api)
        .route("/api/{*path}", get(|| async { Error::not_found("Endpoint") }))
        .route("/suggest", get(lists::suggest))
}

pub struct Error {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl Error {
    pub fn not_found(what: &str) -> Error {
        let message = format!("{what} not found");
        Error { status: StatusCode::NOT_FOUND, code: "not_found", message }
    }

    fn invalid(message: impl Into<String>) -> Error {
        let message = message.into();
        Error { status: StatusCode::BAD_REQUEST, code: "invalid_parameter", message }
    }

    pub fn unavailable() -> Error {
        Error {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "unavailable",
            message: "Catalogue is loading".into(),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let error = json!({ "code": self.code, "message": self.message });
        (self.status, Json(json!({ "error": error }))).into_response()
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Parameters {
    q: String,
    page: Option<String>,
    cursor: Option<String>,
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

fn number<T: FromStr + Display>(name: &str, text: &str) -> Result<T, Error> {
    let number = text.parse::<T>().ok().filter(|number| number.to_string() == text);
    number.ok_or_else(|| Error::invalid(format!("{name} must be a number")))
}

fn listed<'a>(name: &str, text: &'a Option<String>) -> Result<Vec<&'a str>, Error> {
    let items = text.as_deref().unwrap_or_default().split(',').map(str::trim);
    let items: Vec<&str> = items.filter(|item| !item.is_empty()).collect();
    match items.len() {
        1..=MAX_IDS => Ok(items),
        _ => Err(Error::invalid(format!("{name} needs 1-{MAX_IDS} values"))),
    }
}

impl Parameters {
    fn limit(&self, default: usize, max: usize) -> Result<usize, Error> {
        let limit = self.limit.as_deref();
        let limit = limit.map_or(Ok(default), |limit| number("limit", limit))?;
        match (1..=max).contains(&limit) {
            true => Ok(limit),
            false => Err(Error::invalid(format!("limit must be 1-{max}"))),
        }
    }

    /// The books before the wanted ones, and how many are wanted.
    fn paging(&self) -> Result<(usize, usize), Error> {
        let limit = self.limit(DEFAULT_LIMIT, MAX_LIMIT)?;
        if let Some(cursor) = self.cursor.as_deref() {
            return Ok((number::<u32>("cursor", cursor)? as usize, limit));
        }
        let page = self.page.as_deref().map_or(Ok(1), |page| number("page", page))?;
        if !(1..=MAX_PAGE).contains(&page) {
            return Err(Error::invalid(format!("page must be 1-{MAX_PAGE}")));
        }
        match page * limit <= MAX_BOOKS {
            true => Ok(((page - 1) * limit, limit)),
            false => Err(Error::invalid(format!("page * limit must be 1-{MAX_BOOKS}"))),
        }
    }

    fn language(&self, shelf: &Shelf) -> Result<Option<u8>, Error> {
        let code = self.language.as_deref().filter(|code| !code.is_empty());
        let Some(code) = code else { return Ok(None) };
        let language = shelf.books.language(code).map(Some);
        let message = "language must be a catalogue code like en or de";
        language.ok_or_else(|| Error::invalid(message))
    }

    fn sort(&self) -> Result<&str, Error> {
        let sort = self.sort.as_deref().unwrap_or("popular");
        let message = || format!("sort must be one of {}", SORTS.join(", "));
        SORTS.contains(&sort).then_some(sort).ok_or_else(|| Error::invalid(message()))
    }

    fn filter(&self, shelf: &Shelf) -> Result<Filter, Error> {
        let cover = match self.cover.as_deref() {
            None => None,
            Some("true") => Some(true),
            Some("false") => Some(false),
            Some(_) => return Err(Error::invalid("cover must be true or false")),
        };
        let author = self.author.as_deref();
        let author = author.map(|id| number::<u32>("author", id)).transpose()?;
        let year = |name, year: &Option<String>| {
            year.as_deref().map(|year| number::<u32>(name, year)).transpose()
        };
        let years =
            (year("year_from", &self.year_from)?, year("year_to", &self.year_to)?);
        let is_dated = years != (None, None);
        Ok(Filter {
            language: self.language(shelf)?,
            author: author.map(|id| shelf.books.author_of_number(id).unwrap_or(u32::MAX)),
            tag: self.tag.clone().filter(|tag| !tag.is_empty()),
            years: is_dated.then(|| (years.0.unwrap_or(0), years.1.unwrap_or(u32::MAX))),
            cover,
        })
    }
}

struct Filter {
    language: Option<u8>,
    author: Option<u32>,
    tag: Option<String>,
    years: Option<(u32, u32)>,
    cover: Option<bool>,
}

impl Filter {
    fn accepts_year(&self, year: u16, has_cover: bool) -> bool {
        let year = u32::from(year);
        let is_dated = |(from, to): (u32, u32)| year > 0 && (from..=to).contains(&year);
        self.cover.is_none_or(|cover| has_cover == cover)
            && self.years.is_none_or(is_dated)
    }

    fn tag<'a>(&self, shelf: &'a Shelf, language: u8) -> Option<Option<&'a Tag>> {
        let tags = &shelf.books.languages[usize::from(language)].tags;
        self.tag.as_ref().map(|slug| tags.iter().find(|tag| tag.slug == *slug))
    }

    fn accepts(&self, shelf: &Shelf, edition: &Edition) -> bool {
        let is_accepted =
            self.language.is_none_or(|language| edition.language == language)
                && self.accepts_year(edition.year, edition.has_cover());
        if !is_accepted || self.tag.is_none() && self.author.is_none() {
            return is_accepted;
        }
        let card = shelf.books.card(edition);
        let tags = &shelf.books.languages[usize::from(edition.language)].tags;
        let has_tag = |slug: &String| {
            let tags = card.tags.iter().filter_map(|&tag| tags.get(usize::from(tag)));
            tags.into_iter().any(|tag| tag.slug == *slug)
        };
        let mut authors =
            card.credits.iter().map(|&credit| shelf.books.credit_author(credit));
        self.author.is_none_or(|wanted| authors.any(|author| author == wanted))
            && self.tag.as_ref().is_none_or(has_tag)
    }

    /// The places of the books the filter allows among the first `depth` of a language.
    fn places(
        &self,
        shelf: &Shelf,
        language: u8,
        depth: usize,
    ) -> impl Iterator<Item = u32> {
        let years = shelf.books.years(language);
        let (all, tagged) = match self.tag(shelf, language) {
            None => (&years[..years.len().min(depth)], &[][..]),
            Some(tag) => {
                let tagged = tag.map_or(&[][..], |tag| shelf.books.tagged(tag));
                let end = tagged.partition_point(|&place| (place as usize) < depth);
                (&years[..0], &tagged[..end])
            }
        };
        let is_accepted =
            |year: u16| self.accepts_year(year & !COVERED, year & COVERED != 0);
        let all = all.iter().zip(0..).filter(move |(year, _)| is_accepted(**year));
        let tagged = tagged.iter().copied();
        let tagged = tagged.filter(move |&place| is_accepted(years[place as usize]));
        all.map(|(_, place)| place).chain(tagged)
    }

    /// How many books of a language the filter allows.
    fn count(&self, shelf: &Shelf, language: u8) -> usize {
        match self.author {
            Some(_) => self.browse(shelf).count(),
            None => self.places(shelf, language, usize::MAX).count(),
        }
    }

    /// The books the filter allows, most read first. Without a language those among the
    /// most read of each, language by language.
    fn browse<'a>(&'a self, shelf: &'a Shelf) -> Box<dyn Iterator<Item = u32> + 'a> {
        if let Some(author) = self.author {
            let is_known = author != u32::MAX;
            let works = is_known.then(|| shelf.author_works(author, self.language));
            let works = works.unwrap_or_default().into_iter();
            return Box::new(
                works.filter(|&number| self.accepts(shelf, shelf.books.edition(number))),
            );
        }
        let listed = |language: u8, depth: usize| {
            let listed = shelf.books.listed(language);
            self.places(shelf, language, depth).map(|place| listed[place as usize])
        };
        if let Some(language) = self.language {
            return Box::new(listed(language, usize::MAX));
        }
        let mut seen = HashSet::new();
        let languages = 0..shelf.books.languages.len() as u8;
        let found = languages.flat_map(move |language| listed(language, MOST_READ));
        Box::new(
            found.filter(move |&number| seen.insert(shelf.books.edition(number).group)),
        )
    }
}

#[derive(Serialize)]
struct Credit<'a> {
    id: u32,
    name: &'a str,
}

#[derive(Serialize)]
struct Stats {
    readers: u32,
    ratings: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    rating: Option<f64>,
    editions: u8,
}

/// A book as lists show it.
#[derive(Serialize)]
struct Summary<'a> {
    id: u32,
    language: &'a str,
    title: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    subtitle: &'a str,
    authors: Vec<Credit<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    year: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cover: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stats: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<u32>,
}

fn summary(shelf: &Shelf, number: u32) -> Summary<'_> {
    let (edition, card) = shelf.card(number);
    let authors = shelf.authors(&card).into_iter();
    let authors =
        authors.map(|(index, name)| Credit { id: shelf.author_number(index), name });
    Summary {
        id: shelf.id(edition),
        language: shelf.books.code(edition.language),
        title: card.title,
        subtitle: card.subtitle,
        authors: authors.collect(),
        year: (edition.year > 0).then_some(edition.year),
        cover: edition.has_cover().then_some(true),
        stats: (edition.readers > 0).then(|| Stats {
            readers: edition.readers,
            ratings: edition.ratings,
            rating: (edition.ratings > 0).then(|| edition.rating()),
            editions: edition.editions,
        }),
        position: None,
    }
}

fn summaries<'a>(shelf: &'a Shelf, numbers: &[u32]) -> Vec<Summary<'a>> {
    numbers.iter().map(|&number| summary(shelf, number)).collect()
}

#[derive(Serialize)]
struct Page<'a> {
    more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    results: Vec<Summary<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<usize>,
}

impl<'a> Page<'a> {
    fn new(
        shelf: &'a Shelf,
        numbers: impl Iterator<Item = u32>,
        (skipped, limit): (usize, usize),
    ) -> Page<'a> {
        let mut numbers: Vec<u32> = numbers.skip(skipped).take(limit + 1).collect();
        let more = numbers.len() > limit;
        numbers.truncate(limit);
        let next = more.then(|| (skipped + limit).to_string());
        Page { more, next, results: summaries(shelf, &numbers), total: None }
    }
}

fn sort(shelf: &Shelf, numbers: &mut [u32], sort: &str) {
    let edition = |number: &u32| shelf.books.edition(*number);
    let rating = |number: &u32| {
        let is_rated = edition(number).ratings >= WELL_RATED;
        is_rated.then(|| (edition(number).rating() * 100.0) as u32)
    };
    match sort {
        "year" => numbers.sort_by_key(|number| edition(number).year.wrapping_sub(1)),
        "newest" => numbers.sort_by_key(|number| Reverse(edition(number).year)),
        "rating" => numbers.sort_by_key(|number| Reverse(rating(number))),
        "title" => numbers
            .sort_by_cached_key(|number| shelf.card(*number).1.title.to_lowercase()),
        _ => {}
    }
}

/// An object without its empty values.
fn filled(value: Value) -> Value {
    let Value::Object(fields) = value else { return value };
    let is_filled = |value: &Value| match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => true,
    };
    fields.into_iter().filter(|(_, value)| is_filled(value)).collect::<Map<_, _>>().into()
}

fn pairs<'a>(
    [first, second]: [&str; 2],
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<Value> {
    pairs.into_iter().map(|(one, two)| json!({ first: one, second: two })).collect()
}

/// Identifiers like `viaf:12345` with the page of each record.
fn records(identifiers: &[String]) -> Vec<Value> {
    let records = identifiers.iter().filter_map(|identifier| {
        let (source, id) = identifier.split_once(':')?;
        let url = record_page(source, id).map(|(_, url)| url);
        Some(filled(json!({ "source": source, "id": id, "url": url })))
    });
    records.collect()
}
