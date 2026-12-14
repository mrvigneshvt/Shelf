use crate::{Loaded, MAX_PAGE, moved, shelf::Shelf};
use axum::{
    Json, Router,
    extract::{Path, Query, RawQuery},
    http::{StatusCode, header::CACHE_CONTROL},
    response::{IntoResponse, Response},
    routing::get,
};
use bookinfo::{
    Options, Sort,
    offline::{
        isbn::{check_isbn, isbn_key, isbn13},
        library::Found,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{fmt::Display, str::FromStr};

const MAX_LIMIT: u32 = 250;
const MAX_SIMILAR: u32 = 50;
const MAX_NAMES: u32 = 20;
const MAX_BOOKS: u32 = 2500;
const DEFAULT_LIMIT: u32 = 20;
const MAX_IDS: usize = 50;
const MAX_SEEDS: usize = 10;

type Answer = Result<Response, Error>;

pub fn router() -> Router {
    let api = Router::new()
        .route("/search", get(search))
        .route("/suggest", get(suggest))
        .route("/works", get(works))
        .route("/works/{id}", get(work))
        .route("/similar/{id}", get(similar))
        .route("/recommend", get(recommend))
        .route("/random", get(random))
        .route("/authors", get(search_authors))
        .route("/authors/{id}", get(author))
        .route("/authors/{id}/works", get(author_works))
        .route("/series", get(search_series))
        .route("/series/{id}", get(series))
        .route("/isbn", get(isbns))
        .route("/isbn/{isbn}", get(isbn))
        .route("/isbn/{isbn}/check", get(isbn_check))
        .route("/languages", get(languages))
        .route("/tags", get(tags))
        .route("/catalogue/{language}", get(catalogue));
    Router::new()
        .nest("/api/v1", api)
        .route("/api/{*path}", get(|| async { Error::not_found("Endpoint") }))
        .route("/suggest", get(suggest))
}

pub struct Error {
    status: StatusCode,
    code: String,
    message: String,
}

impl Error {
    pub fn not_found(what: &str) -> Error {
        let message = format!("{what} not found");
        Error { status: StatusCode::NOT_FOUND, code: "not_found".into(), message }
    }

    fn invalid(message: impl Into<String>) -> Error {
        let (code, message) = ("invalid_parameter".into(), message.into());
        Error { status: StatusCode::BAD_REQUEST, code, message }
    }

    pub fn unavailable() -> Error {
        Error {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "unavailable".into(),
            message: "Catalogue is loading".into(),
        }
    }
}

impl From<bookinfo::Error> for Error {
    fn from(error: bookinfo::Error) -> Error {
        let bookinfo::Error::Api { status, code, message } = error else {
            return Error::unavailable();
        };
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
        Error { status, code, message }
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

fn within(name: &str, text: &str, max: u32) -> Result<u32, Error> {
    let number = number::<u64>(name, text)?;
    let number = u32::try_from(number).ok().filter(|number| (1..=max).contains(number));
    number.ok_or_else(|| Error::invalid(format!("{name} must be 1-{max}")))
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
    /// The options without the place in a list.
    fn options(&self, max_limit: u32) -> Result<Options<'_>, Error> {
        let number = |name: &str, text: &Option<String>| {
            text.as_deref().map(|text| number::<u32>(name, text)).transpose()
        };
        let limit = self.limit.as_deref();
        let limit = limit.map(|limit| within("limit", limit, max_limit)).transpose()?;
        let cover = match self.cover.as_deref() {
            None => None,
            Some("true") => Some(true),
            Some("false") => Some(false),
            Some(_) => return Err(Error::invalid("cover must be true or false")),
        };
        let sort = match self.sort.as_deref() {
            None => None,
            Some("popular") => Some(Sort::Popular),
            Some("year") => Some(Sort::Year),
            Some("newest") => Some(Sort::Newest),
            Some("title") => Some(Sort::Title),
            Some("rating") => Some(Sort::Rating),
            Some(_) => {
                let names = "popular, year, newest, title, rating";
                return Err(Error::invalid(format!("sort must be one of {names}")));
            }
        };
        Ok(Options {
            language: self.language.as_deref(),
            author: number("author", &self.author)?,
            tag: self.tag.as_deref(),
            year_from: number("year_from", &self.year_from)?,
            year_to: number("year_to", &self.year_to)?,
            cover,
            sort,
            limit,
            ..Options::default()
        })
    }

    fn paged(&self) -> Result<Options<'_>, Error> {
        let options = self.options(MAX_LIMIT)?;
        if let Some(cursor) = self.cursor.as_deref() {
            return Ok(Options { cursor: Some(number("cursor", cursor)?), ..options });
        }
        let page = self.page.as_deref().unwrap_or("1");
        let page = within("page", page, MAX_PAGE as u32)?;
        match page * options.limit.unwrap_or(DEFAULT_LIMIT) <= MAX_BOOKS {
            true => Ok(Options { page: Some(page), ..options }),
            false => Err(Error::invalid(format!("page * limit must be 1-{MAX_BOOKS}"))),
        }
    }

    fn ids(&self) -> Result<Vec<u32>, Error> {
        listed("ids", &self.ids)?.into_iter().map(|id| number("ids", id)).collect()
    }
}

fn body(answer: impl Serialize) -> Answer {
    Ok(Json(answer).into_response())
}

fn results(results: impl Serialize) -> Answer {
    body(json!({ "results": results }))
}

/// Leads to the id that stands for the given one now, if that is another.
fn other_address(
    kind: &str,
    id: u32,
    current: Option<u32>,
    rest: &str,
    query: Option<String>,
) -> Option<Response> {
    let to = current.filter(|&current| current != id)?;
    let query = query.map(|query| format!("?{query}")).unwrap_or_default();
    Some(moved(format!("/api/v1/{kind}/{to}{rest}{query}")))
}

fn current_work(shelf: &Shelf, id: u32) -> Option<u32> {
    shelf.place(id, None).map(|place| shelf.place_id(place))
}

/// The author an edit says this one is. Other numbers of an author answer themselves.
fn current_author(shelf: &Shelf, id: u32) -> Option<u32> {
    let index = shelf.books.author_of_number(id)?;
    let current = shelf.merged_author(index);
    (current != index).then(|| shelf.author_number(current))
}

type Given = Query<Parameters>;

async fn search(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    let options = given.paged()?;
    let limit = options.limit.unwrap_or(DEFAULT_LIMIT);
    if options.cursor.is_some_and(|cursor| cursor.saturating_add(limit) > MAX_BOOKS) {
        return Err(Error::invalid(format!("cursor + limit must be 1-{MAX_BOOKS}")));
    }
    body(shelf.search(&given.q, options)?)
}

async fn suggest(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    let suggestions = shelf.suggest(&given.q, given.options(MAX_LIMIT)?)?;
    body(json!({ "suggestions": suggestions }))
}

async fn works(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    body(shelf.works(&given.ids()?, given.options(MAX_LIMIT)?)?)
}

async fn work(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(given): Given,
) -> Answer {
    let id = number("work id", &id)?;
    match other_address("works", id, current_work(&shelf, id), "", query) {
        Some(moved) => Ok(moved),
        None => body(shelf.work(id, given.options(MAX_LIMIT)?)?),
    }
}

async fn similar(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(given): Given,
) -> Answer {
    let id = number("work id", &id)?;
    match other_address("similar", id, current_work(&shelf, id), "", query) {
        Some(moved) => Ok(moved),
        None => results(shelf.similar(id, given.options(MAX_SIMILAR)?)?),
    }
}

async fn recommend(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    let ids = given.ids()?;
    if ids.len() > MAX_SEEDS {
        return Err(Error::invalid(format!("ids needs 1-{MAX_SEEDS} values")));
    }
    results(shelf.recommend(&ids, given.options(MAX_SIMILAR)?)?)
}

async fn random(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    let book = shelf.random(given.options(MAX_LIMIT)?)?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(book)).into_response())
}

async fn search_authors(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    results(shelf.search_authors(&given.q, given.options(MAX_NAMES)?)?)
}

async fn author(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(given): Given,
) -> Answer {
    let id = number("author id", &id)?;
    match other_address("authors", id, current_author(&shelf, id), "", query) {
        Some(moved) => Ok(moved),
        None => body(shelf.author(id, given.options(MAX_LIMIT)?)?),
    }
}

async fn author_works(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(given): Given,
) -> Answer {
    let id = number("author id", &id)?;
    match other_address("authors", id, current_author(&shelf, id), "/works", query) {
        Some(moved) => Ok(moved),
        None => body(shelf.author_works(id, given.paged()?)?),
    }
}

async fn search_series(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    results(shelf.search_series(&given.q, given.options(MAX_NAMES)?)?)
}

async fn series(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(given): Given,
) -> Answer {
    let id = number("series id", &id)?;
    let current = match shelf.find(id) {
        Found::Moved(to) => Some(to),
        _ => None,
    };
    match other_address("series", id, current, "", query) {
        Some(moved) => Ok(moved),
        None => body(shelf.series(id, given.options(MAX_LIMIT)?)?),
    }
}

async fn isbn(Loaded(shelf): Loaded, Path(isbn): Path<String>) -> Answer {
    let book = shelf.isbn(&isbn)?;
    body(json!({ "isbn": isbn_key(&isbn).map(isbn13), "book": book }))
}

async fn isbns(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    body(shelf.isbns(&listed("isbns", &given.isbns)?))
}

async fn isbn_check(Path(isbn): Path<String>) -> Answer {
    body(check_isbn(&isbn))
}

async fn languages(Loaded(shelf): Loaded) -> Answer {
    body(json!({ "languages": shelf.languages() }))
}

async fn tags(Loaded(shelf): Loaded, Query(given): Given) -> Answer {
    body(json!({ "tags": shelf.tags(given.options(MAX_LIMIT)?)? }))
}

async fn catalogue(
    Loaded(shelf): Loaded,
    Path(code): Path<String>,
    Query(given): Given,
) -> Answer {
    body(shelf.catalogue(&code, given.paged()?)?)
}
