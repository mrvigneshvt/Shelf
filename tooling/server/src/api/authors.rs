use super::{lists::named_authors, *};
use crate::{names::aliases, search::Query as Search};
use axum::extract::Path;

const SEARCHED: usize = 50;
const DEFAULT_NAMES: usize = 5;
const MAX_NAMES: usize = 20;

pub async fn search(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let limit = parameters.limit(DEFAULT_NAMES, MAX_NAMES)?;
    let query = parameters.q.trim();
    let hits = Search::new(&shelf.books, query).search(SEARCHED, |_, _| true);
    let found: Vec<u32> = hits.iter().map(|hit| hit.edition).collect();
    let authors = named_authors(&shelf, &found, query).into_iter().take(limit);
    let results = authors.map(|(index, _)| {
        let author = shelf.books.author(index);
        filled(json!({
            "id": author.number,
            "name": shelf.books.author_name(index, None),
            "born": (author.born > 0).then_some(author.born),
            "works": shelf.books.author_works(index).len(),
            "photo": is_open_library(author.number).then_some(true),
        }))
    });
    Ok(Json(json!({ "results": results.collect::<Vec<_>>() })).into_response())
}

fn index_of(shelf: &Shelf, id: &str) -> Result<u32, Error> {
    let index = shelf.books.author_of_number(number("author id", id)?);
    index.ok_or_else(|| Error::not_found("Author"))
}

pub async fn one(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let language = parameters.language(&shelf)?;
    let index = index_of(&shelf, &id)?;
    let author = shelf.books.author(index);
    let name = shelf.books.author_name(index, language);
    let person = shelf.books.person(index);
    let about = shelf.facts.author(author.number);
    let code = language.map_or("en", |language| shelf.books.code(language));
    let (bio, is_translated) = shelf.bio(author.number, &person, code);
    let bio =
        if bio.is_empty() { about.text_in("bio", code).unwrap_or_default() } else { bio };
    let names = aliases(name, &person.names, &about.values("pseudonym"));
    let bios = about.all("bio").map(|fact| (fact.language.as_str(), fact.value.as_str()));
    let body = filled(json!({
        "id": author.number,
        "name": name,
        "born": (author.born > 0).then_some(author.born),
        "died": (author.died > 0).then_some(author.died),
        "names": names,
        "bio": bio,
        "translated": is_translated.then_some(true),
        "identifiers": person.identifiers,
        "records": records(&person.identifiers),
        "photo": is_open_library(author.number).then_some(true),
        "work_count": shelf.books.author_works(index).len(),
        "birth_date": about.value("born"),
        "birthplace": about.value("birthplace"),
        "death_date": about.value("died"),
        "deathplace": about.value("deathplace"),
        "legal_name": about.value("legal_name"),
        "writing_languages": about.values("writing_language"),
        "nationality": about.values("nationality"),
        "occupations": about.occupations(),
        "education": about.values("education"),
        "influences": about.values("influence"),
        "movements": about.values("movement"),
        "awards": books::awards(about),
        "bios": pairs(["language", "text"], bios),
        "links": pairs(["label", "url"], about.links()),
    }));
    Ok(Json(body).into_response())
}

pub async fn works(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let (paging, order) = (parameters.paging()?, parameters.sort()?);
    let filter = parameters.filter(&shelf)?;
    let index = index_of(&shelf, &id)?;
    let works = shelf.author_works(index, filter.language).into_iter();
    let works =
        works.filter(|&number| filter.accepts(&shelf, shelf.books.edition(number)));
    let mut works: Vec<u32> = works.collect();
    let total = works.len();
    sort(&shelf, &mut works, order);
    let page = Page::new(&shelf, works.into_iter(), paging);
    Ok(Json(Page { total: Some(total), ..page }).into_response())
}
