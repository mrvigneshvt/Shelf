use super::*;
use crate::{
    languages::english_name, random_number, search::Query as Search, words::words,
};
use axum::{
    extract::{Path, RawQuery},
    http::header::CACHE_CONTROL,
};

const SUGGESTED_BOOKS: usize = 6;
const SUGGESTED_AUTHORS: usize = 2;
const SEARCHED: usize = 50;
const DEFAULT_NAMES: usize = 5;
const MAX_NAMES: usize = 20;
const RANDOM_DEPTH: usize = 1000;

pub async fn search(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let paging = parameters.paging()?;
    if paging.0 + paging.1 > MAX_BOOKS {
        return Err(Error::invalid(format!("cursor + limit must be 1-{MAX_BOOKS}")));
    }
    let filter = parameters.filter(&shelf)?;
    let query = parameters.q.trim();
    if query.is_empty() {
        let page = Page::new(&shelf, filter.browse(&shelf), paging);
        return Ok(Json(page).into_response());
    }
    let wanted = paging.0 + paging.1 + 1;
    let hits = Search::new(&shelf.books, query)
        .search(wanted.min(MAX_BOOKS), |_, edition| filter.accepts(&shelf, edition));
    let found = hits.into_iter().map(|hit| hit.edition);
    Ok(Json(Page::new(&shelf, found, paging)).into_response())
}

/// Authors of found books whose name has all words of the query, each once.
pub fn named_authors<'a>(
    shelf: &'a Shelf,
    found: &[u32],
    query: &str,
) -> Vec<(u32, &'a str)> {
    let wanted = words(query);
    let mut authors: Vec<(u32, &str)> = Vec::new();
    for &number in found {
        for (author, name) in shelf.authors(&shelf.card(number).1) {
            let is_known = authors.iter().any(|(known, _)| *known == author);
            if !is_known && is_named(&wanted, name) {
                authors.push((author, name));
            }
        }
    }
    authors
}

fn is_named(wanted: &[String], name: &str) -> bool {
    let name = words(name);
    wanted.iter().all(|word| name.iter().any(|part| part.starts_with(word.as_str())))
}

pub async fn suggest(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    #[derive(Serialize)]
    struct Suggestion<'a> {
        kind: &'static str,
        id: u32,
        label: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<&'a str>,
        #[serde(skip_serializing_if = "str::is_empty")]
        author: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        year: Option<u16>,
    }
    let language = parameters.language(&shelf)?;
    let is_wanted =
        |_, edition: &Edition| language.is_none_or(|wanted| edition.language == wanted);
    let query = parameters.q.trim_start();
    let hits = Search::new(&shelf.books, query).search(SUGGESTED_BOOKS, is_wanted);
    let found: Vec<u32> = hits.iter().map(|hit| hit.edition).collect();
    let authors =
        named_authors(&shelf, &found, query).into_iter().take(SUGGESTED_AUTHORS);
    let authors = authors.map(|(author, label)| Suggestion {
        kind: "author",
        id: shelf.author_number(author),
        label,
        language: None,
        author: "",
        year: None,
    });
    let books = found.iter().map(|&number| {
        let (edition, card) = shelf.card(number);
        Suggestion {
            kind: "work",
            id: shelf.id(edition),
            label: card.title,
            language: Some(shelf.books.code(edition.language)),
            author: shelf.first_author(&card),
            year: (edition.year > 0).then_some(edition.year),
        }
    });
    let suggestions: Vec<Suggestion> = authors.chain(books).collect();
    Ok(Json(json!({ "suggestions": suggestions })).into_response())
}

pub async fn languages(Loaded(shelf): Loaded) -> Response {
    let mut languages: Vec<_> = shelf.books.languages.iter().zip(0..).collect();
    languages.sort_by_key(|&(_, index)| Reverse(shelf.books.listed(index).len()));
    let languages = languages.into_iter().map(|(language, index)| {
        let (code, works) = (&language.code, shelf.books.listed(index).len());
        json!({ "code": code, "name": english_name(code), "works": works })
    });
    Json(json!({ "languages": languages.collect::<Vec<_>>() })).into_response()
}

pub async fn tags(Loaded(shelf): Loaded, Query(parameters): Query<Parameters>) -> Answer {
    let language = parameters.language(&shelf)?.unwrap_or(0);
    let tags = shelf.books.languages[usize::from(language)].tags.iter();
    let mut tags: Vec<_> = tags.filter(|tag| tag.works > 0).collect();
    tags.sort_by(|a, b| b.works.cmp(&a.works).then_with(|| a.slug.cmp(&b.slug)));
    let tags = tags.iter().map(|tag| {
        json!({
            "slug": tag.slug,
            "label": tag.label,
            "category": tag.category,
            "works": tag.works,
        })
    });
    Ok(Json(json!({ "tags": tags.collect::<Vec<_>>() })).into_response())
}

pub async fn catalogue(
    Loaded(shelf): Loaded,
    Path(code): Path<String>,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let parameters = Parameters { language: Some(code), ..parameters };
    let (paging, order) = (parameters.paging()?, parameters.sort()?);
    let filter = parameters.filter(&shelf)?;
    let language = filter.language.ok_or_else(|| Error::not_found("Language"))?;
    let total = filter.count(&shelf, language);
    let page = match order {
        "popular" => Page::new(&shelf, filter.browse(&shelf), paging),
        order => {
            let mut found: Vec<u32> = filter.browse(&shelf).take(MAX_BOOKS).collect();
            sort(&shelf, &mut found, order);
            Page::new(&shelf, found.into_iter(), paging)
        }
    };
    Ok(Json(Page { total: Some(total), ..page }).into_response())
}

pub async fn random(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let filter = parameters.filter(&shelf)?;
    let languages = match filter.language {
        Some(language) => language..language + 1,
        None => 0..shelf.books.languages.len() as u8,
    };
    let popular = languages.flat_map(|language| {
        shelf.books.listed(language).iter().take(RANDOM_DEPTH).copied()
    });
    let mut popular: Vec<u32> = popular.collect();
    let accepts = |&number: &u32| filter.accepts(&shelf, shelf.books.edition(number));
    let mut found = None;
    while found.is_none() && !popular.is_empty() {
        let chosen = popular.swap_remove(random_number() as usize % popular.len());
        found = Some(chosen).filter(accepts);
    }
    let found = found.or_else(|| filter.browse(&shelf).next());
    let found = found.ok_or_else(|| Error::not_found("Matching work"))?;
    let headers = [(CACHE_CONTROL, "no-store")];
    Ok((headers, Json(summary(&shelf, found))).into_response())
}

pub async fn search_series(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let limit = parameters.limit(DEFAULT_NAMES, MAX_NAMES)?;
    let language = parameters.language(&shelf)?;
    let is_wanted = |_, edition: &Edition| {
        edition.series().is_some()
            && language.is_none_or(|wanted| edition.language == wanted)
    };
    let hits = Search::new(&shelf.books, parameters.q.trim()).search(SEARCHED, is_wanted);
    let mut seen = HashSet::new();
    let editions = hits.iter().map(|hit| shelf.books.edition(hit.edition));
    let series = editions.filter_map(|edition| Some((edition, shelf.series(edition)?)));
    let series = series.filter(|(_, series)| seen.insert(series.id)).take(limit);
    let results = series.map(|(edition, series)| {
        json!({
            "id": series.id,
            "name": series.name,
            "language": shelf.books.code(edition.language),
            "volumes": series.volumes.len(),
        })
    });
    Ok(Json(json!({ "results": results.collect::<Vec<_>>() })).into_response())
}

pub async fn series(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let id = number("series id", &id)?;
    let language = parameters.language(&shelf)?;
    let group = match shelf.find(id) {
        Found::Book(group) => group,
        Found::Moved(to) => return Ok(moved_to("series", to, query)),
        Found::Missing => return Err(Error::not_found("Series")),
    };
    let preferred = language.and_then(|language| shelf.books.member(group, language));
    let members = preferred.into_iter().chain(shelf.books.members(group).iter().copied());
    let mut editions = members.map(|number| shelf.books.edition(number));
    let series = editions.find_map(|edition| shelf.series(edition));
    let series = series.ok_or_else(|| Error::not_found("Series"))?;
    let first = shelf.books.edition(series.volumes[0].1);
    let works = series.volumes.iter().map(|&(position, number)| Summary {
        position: Some(position),
        ..summary(&shelf, number)
    });
    let body = json!({
        "id": series.id,
        "name": series.name,
        "language": shelf.books.code(first.language),
        "works": works.collect::<Vec<_>>(),
    });
    Ok(Json(body).into_response())
}

pub fn moved_to(kind: &str, id: u32, query: Option<String>) -> Response {
    let query = query.map(|query| format!("?{query}")).unwrap_or_default();
    moved(format!("/api/v1/{kind}/{id}{query}"))
}
