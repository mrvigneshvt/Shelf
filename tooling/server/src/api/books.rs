use super::{lists::moved_to, *};
use crate::{
    books::{Details, Printing},
    facts::{About, TAG_FIELDS, humanized, slug},
    names::formats,
    shelf::{isbn10, now},
    stores::offers,
};
use axum::extract::{Path, RawQuery};

const MAX_SEEDS: usize = 10;
const DEFAULT_SIMILAR: usize = 12;
const MAX_SIMILAR: usize = 50;

/// The edition of a book in a language, or where the book is now.
fn chosen(shelf: &Shelf, id: u32, language: Option<u8>) -> Result<u32, Option<u32>> {
    match shelf.find(id) {
        Found::Book(group) => match language {
            Some(language) => shelf.books.member(group, language).ok_or(None),
            None => Ok(shelf.books.shown(group, None)),
        },
        Found::Moved(to) => Err(Some(to)),
        Found::Missing => Err(None),
    }
}

pub async fn one(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let language = parameters.language(&shelf)?;
    match chosen(&shelf, number("work id", &id)?, language) {
        Ok(found) => Ok(Json(detail(&shelf, found)).into_response()),
        Err(Some(to)) => Ok(moved_to("works", to, query)),
        Err(None) => Err(Error::not_found("Work")),
    }
}

fn detail(shelf: &Shelf, number: u32) -> Value {
    let (edition, card) = shelf.card(number);
    let code = shelf.books.code(edition.language);
    let own = &shelf.books.languages[usize::from(edition.language)];
    let (details, _) = shelf.details(number);
    let about = shelf.facts.work(shelf.id(edition));
    let members = shelf.books.members(edition.group).iter().map(|&member| {
        let (edition, card) = shelf.card(member);
        (shelf.books.code(edition.language), card.title)
    });
    let tags = card.tags.iter().filter_map(|&tag| own.tags.get(usize::from(tag)));
    let mut tags: Vec<(String, String)> =
        tags.map(|tag| (tag.slug.clone(), tag.label.clone())).collect();
    for fact in TAG_FIELDS.iter().flat_map(|field| about.all(field)) {
        let slug = slug(&fact.value);
        if !tags.iter().any(|(known, _)| *known == slug) {
            tags.push((slug.clone(), humanized(&slug)));
        }
    }
    let (description, is_translated) = shelf.description(edition, &details);
    let description = (!description.is_empty())
        .then(|| json!({ "language": code, "text": description }));
    let original_title = match details.original_title.as_str() {
        "" => about.value("original_title"),
        title => Some(title),
    };
    let first_published = about.first("first_published").and_then(|fact| fact.year);
    let count = |field| about.value(field).and_then(|value| value.parse::<u32>().ok());
    let more = filled(json!({
        "languages": pairs(["language", "title"], members),
        "description": description,
        "translated": is_translated.then_some(true),
        "tags": pairs(["slug", "label"], borrowed(&tags)),
        "series": series(shelf, edition),
        "descriptions": texts(&details.descriptions, about, "summary"),
        "titles": texts(&details.titles, about, "title_translation"),
        "original_title": original_title,
        "translators": translators(&details, about),
        "contributors": contributors(&details, about),
        "identifiers": details.identifiers,
        "records": records(&details.identifiers),
        "isbns": details.isbns.iter().map(|&key| isbn13(key)).collect::<Vec<_>>(),
        "editions": details.printings.iter().map(printing).collect::<Vec<_>>(),
        "first_published":
            first_published.filter(|&year| year != i32::from(edition.year)),
        "original_language": about.value("original_language"),
        "form": about.value("form"),
        "audience": about.value("audience"),
        "pages": count("page_count"),
        "words": count("word_count"),
        "narration": about.value("narration"),
        "pace": about.value("pace"),
        "settings": about.values("setting_place"),
        "periods": about.values("setting_period"),
        "characters": about.values("main_character"),
        "content_notes": about.values("content_note"),
        "adaptations": dated(about, "adaptation", ["title", "medium"]),
        "related": pairs(
            ["title", "relation"],
            about.all("related_work").map(|f| (f.value.as_str(), f.detail.as_str())),
        ).into_iter().map(filled).collect::<Vec<_>>(),
        "awards": awards(about),
        "links": pairs(["label", "url"], about.links()),
        "buy": buy(code, about),
    }));
    let mut detail = json!(summary(shelf, number));
    if let (Value::Object(detail), Value::Object(more)) = (&mut detail, more) {
        detail.extend(more);
    }
    detail
}

fn borrowed(pairs: &[(String, String)]) -> impl Iterator<Item = (&str, &str)> {
    pairs.iter().map(|(one, two)| (one.as_str(), two.as_str()))
}

fn series(shelf: &Shelf, edition: &Edition) -> Option<Value> {
    let series = shelf.series(edition)?;
    let at = series.volumes.iter().position(|(position, _)| *position == series.position);
    let neighbour = |offset: isize| {
        let (_, number) = series.volumes.get(at?.checked_add_signed(offset)?)?;
        Some(shelf.id(shelf.books.edition(*number)))
    };
    Some(filled(json!({
        "id": series.id,
        "position": series.position,
        "previous": neighbour(-1),
        "next": neighbour(1),
        "name": series.name,
    })))
}

/// Texts per language, those of the catalogue first.
fn texts(known: &[(String, String)], about: &About, field: &str) -> Vec<Value> {
    let mut texts: Vec<(&str, &str)> = borrowed(known).collect();
    for fact in about.all(field) {
        let is_title = field == "title_translation";
        let code = if is_title { &fact.detail } else { &fact.language };
        if !code.is_empty() && !texts.iter().any(|(known, _)| known == code) {
            texts.push((code, &fact.value));
        }
    }
    pairs(["language", "text"], texts)
}

fn translators<'a>(details: &'a Details, about: &'a About) -> Vec<&'a str> {
    let mut names: Vec<&str> = details.translators.iter().map(String::as_str).collect();
    for name in about.values("translator") {
        let lower = name.to_lowercase();
        if !names.iter().any(|known| known.to_lowercase().starts_with(&lower)) {
            names.push(name);
        }
    }
    names
}

fn contributors(details: &Details, about: &About) -> Vec<Value> {
    let mut found: Vec<(&str, &str)> = borrowed(&details.contributors).collect();
    for name in about.values("illustrator") {
        if !found.iter().any(|(_, known)| *known == name) {
            found.push(("illustrator", name));
        }
    }
    pairs(["role", "name"], found)
}

fn printing(printing: &Printing) -> Value {
    let formats = formats(printing.formats).map(str::to_lowercase);
    let mut body = filled(json!({
        "year": (printing.year > 0).then_some(printing.year),
        "publisher": printing.publisher,
        "isbn": printing.isbn,
        "identifier": printing.identifier,
        "cover": (printing.cover > 0).then_some(printing.cover),
        "language": printing.language,
        "price": printing.price,
        "list_price": list_price(&printing.price),
    }));
    body["formats"] = formats.collect();
    body
}

/// A price like `GBP 10.99` as amount and currency.
fn list_price(price: &str) -> Option<Value> {
    let (currency, amount) = price.split_once(' ')?;
    let is_price = currency.len() == 3 && amount.parse::<f64>().is_ok();
    is_price.then(|| json!({ "amount": amount, "currency": currency }))
}

fn dated(about: &About, field: &str, [value, detail]: [&str; 2]) -> Vec<Value> {
    let found = about.all(field).map(|fact| {
        filled(json!({ value: fact.value, detail: fact.detail, "year": fact.year }))
    });
    found.collect()
}

pub fn awards(about: &About) -> Vec<Value> {
    dated(about, "award", ["name", "result"])
}

fn buy(code: &str, about: &About) -> Vec<Value> {
    let offers = offers(code, &about.prices, now());
    let offers = offers.iter().map(|offer| {
        let price = offer.price;
        let amount =
            json!({ "amount": price.amount, "currency": price.currency, "date": offer.date() });
        json!({ "store": offer.store, "url": price.url, "price": amount })
    });
    offers.collect()
}

pub async fn several(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let ids = listed("ids", &parameters.ids)?.into_iter();
    let ids = ids.map(|id| number("ids", id)).collect::<Result<Vec<u32>, _>>()?;
    let language = parameters.language(&shelf)?;
    let (mut results, mut missing) = (Vec::new(), Vec::new());
    for id in ids {
        match shelf.books.group(id) {
            Some(group) => {
                results.push(summary(&shelf, shelf.books.shown(group, language)))
            }
            None => missing.push(id),
        }
    }
    Ok(Json(json!({ "results": results, "missing": missing })).into_response())
}

pub async fn similar(
    Loaded(shelf): Loaded,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let limit = parameters.limit(DEFAULT_SIMILAR, MAX_SIMILAR)?;
    let language = parameters.language(&shelf)?;
    let found = match chosen(&shelf, number("work id", &id)?, language) {
        Ok(found) => found,
        Err(Some(to)) => return Ok(moved_to("similar", to, query)),
        Err(None) => return Err(Error::not_found("Work")),
    };
    let similar = shelf.similar(found, &[shelf.books.edition(found).group], limit);
    Ok(Json(json!({ "results": summaries(&shelf, &similar) })).into_response())
}

pub async fn recommended(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let ids = listed("ids", &parameters.ids)?.into_iter();
    let ids = ids.map(|id| number("ids", id)).collect::<Result<Vec<u32>, _>>()?;
    if ids.len() > MAX_SEEDS {
        return Err(Error::invalid(format!("ids needs 1-{MAX_SEEDS} values")));
    }
    let limit = parameters.limit(DEFAULT_SIMILAR, MAX_SIMILAR)?;
    let language = parameters.language(&shelf)?;
    let groups = ids.iter().filter_map(|&id| shelf.books.group(id));
    let seeds: Vec<u32> =
        groups.map(|group| shelf.books.shown(group, language)).collect();
    let found = shelf.recommended(&seeds, language, limit);
    Ok(Json(json!({ "results": summaries(&shelf, &found) })).into_response())
}

fn found_isbn(shelf: &Shelf, key: u32) -> Option<Value> {
    let book = summary(shelf, shelf.books.isbn(key)?);
    Some(json!({ "isbn": isbn13(key), "book": book }))
}

pub async fn isbn(Loaded(shelf): Loaded, Path(isbn): Path<String>) -> Answer {
    let key = isbn_key(&isbn).ok_or_else(|| Error::invalid("not a valid ISBN"))?;
    let found = found_isbn(&shelf, key).ok_or_else(|| Error::not_found("ISBN"))?;
    Ok(Json(found).into_response())
}

pub async fn isbns(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Answer {
    let (mut results, mut missing, mut invalid) = (Vec::new(), Vec::new(), Vec::new());
    for isbn in listed("isbns", &parameters.isbns)? {
        match isbn_key(isbn).map(|key| found_isbn(&shelf, key)) {
            Some(Some(found)) => results.push(found),
            Some(None) => missing.push(isbn),
            None => invalid.push(isbn),
        }
    }
    let body = json!({ "results": results, "missing": missing, "invalid": invalid });
    Ok(Json(body).into_response())
}

pub async fn checked_isbn(Path(isbn): Path<String>) -> Json<Value> {
    let key = isbn_key(&isbn);
    Json(filled(json!({
        "valid": key.is_some(),
        "isbn10": key.and_then(isbn10),
        "isbn13": key.map(isbn13),
    })))
}
