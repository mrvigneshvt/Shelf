use crate::http::{ApiError, NO_STORE, with_cache};
use crate::images::{Shape, cover_url, isbn10};
use crate::lab::{self, Fact};
use crate::library::{Choice, Library, Member, isbn_key, language_name};
use crate::pages::{
    COVER, MAX_PAGE, PHOTO, RANDOM_DEPTH, cover_path, extend, hit_member, is_named,
    moved, photo_path,
};
use crate::translated::Translated;
use crate::{App, blocking, number};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use builder::reader::{Book, isbn_of};
use builder::search::{Hit, tokenize};
use builder::sidecar::{Edition, Extras};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::Arc;

const SITE: &str = "https://shlf.bid";
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 50;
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
        self.language.is_none()
            && self.author.is_none()
            && self.tag.is_none()
            && self.years == (0, u32::MAX)
            && self.cover.is_none()
    }

    fn accepts(&self, library: &Library, member: Member, book: &Book) -> bool {
        let author = |wanted: u32| {
            book.authors.iter().any(|author| library.author_of(author.number) == wanted)
        };
        let tagged = |slug: &str| {
            library.tags(member, book).iter().any(|(known, _)| known == slug)
        };
        let dated = self.years == (0, u32::MAX)
            || book.year > 0 && (self.years.0..=self.years.1).contains(&book.year);
        self.language.as_deref().is_none_or(|code| library.code(member) == code)
            && self.author.is_none_or(author)
            && self.tag.as_deref().is_none_or(tagged)
            && dated
            && self.cover.is_none_or(|wanted| cover_url(book).is_some() == wanted)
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

fn strip(value: Value) -> Value {
    let filled = |value: &Value| !value.is_null() && value.as_str() != Some("");
    match value {
        Value::Object(map) => map
            .into_iter()
            .filter(|(_, value)| filled(value))
            .map(|(key, value)| (key, strip(value)))
            .collect(),
        Value::Array(items) => items.into_iter().map(strip).collect(),
        other => other,
    }
}

fn compact(body: impl Serialize) -> Response {
    Json(serde_json::to_value(body).map(strip).unwrap_or_default()).into_response()
}

fn reply<T: Serialize>(result: Option<Result<T, ApiError>>) -> Response {
    match result {
        Some(Ok(body)) => compact(body),
        Some(Err(error)) => error.into_response(),
        None => ApiError::unavailable().into_response(),
    }
}

fn work_url(id: u32, code: &str) -> String {
    format!("{SITE}/b/{id}/{code}")
}

fn images(
    path: Option<String>,
    shape: Shape,
    width: u32,
) -> Option<BTreeMap<u32, String>> {
    let path = path?;
    let prefix = path.strip_suffix(&format!("{width}.avif"))?;
    let urls =
        shape.widths().iter().map(|&each| (each, format!("{SITE}{prefix}{each}.avif")));
    Some(urls.collect())
}

fn objects(pairs: &[(String, String)], [first, second]: [&str; 2]) -> Vec<Value> {
    pairs.iter().map(|(one, two)| json!({ first: one, second: two })).collect()
}

fn present<T>(items: Vec<T>) -> Option<Vec<T>> {
    (!items.is_empty()).then_some(items)
}

fn summary(library: &Library, member: Member, book: &Book) -> Value {
    let id = library.unified_of(member.work);
    let code = library.code(member);
    let cover = cover_path(book, COVER);
    let authors = book.authors.iter();
    let authors = authors.map(|author| json!({"id": author.number, "name": author.name}));
    json!({
        "id": id,
        "language": code,
        "title": book.title,
        "subtitle": book.subtitle,
        "authors": authors.collect::<Vec<_>>(),
        "year": (book.year > 0).then_some(book.year),
        "covers": images(cover.clone(), Shape::Book, COVER),
        "cover": cover,
        "url": work_url(id, code),
    })
}

fn summary_of(library: &Library, member: Member) -> Option<Value> {
    Some(summary(library, member, &library.book(member)?))
}

fn summaries(library: &Library, members: &[Member]) -> Vec<Value> {
    members.iter().filter_map(|&member| summary_of(library, member)).collect()
}

fn page_of<T>(
    items: impl Iterator<Item = T>,
    page: usize,
    limit: usize,
) -> (Vec<T>, bool) {
    let mut shown: Vec<T> = items.skip((page - 1) * limit).take(limit + 1).collect();
    let more = shown.len() > limit;
    shown.truncate(limit);
    (shown, more)
}

fn series_ref(library: &Library, member: Member) -> Option<Value> {
    let series = library.series(member)?;
    let index = series.positions.iter().position(|&at| at == series.position);
    let neighbour = |offset: isize| {
        let at = index?.checked_add_signed(offset)?;
        series.members.get(at).map(|other| library.unified_of(other.work))
    };
    Some(json!({
        "id": series.first,
        "position": series.position,
        "previous": neighbour(-1),
        "next": neighbour(1),
        "name": series.name,
    }))
}

fn awards(facts: &[Fact]) -> Vec<Value> {
    let found = lab::all(facts, "award");
    let award = |fact: &Fact| {
        let (name, result, year) = (&fact.value, &fact.detail, fact.year);
        json!({"name": name, "result": result, "year": year})
    };
    found.map(award).collect()
}

fn link_refs(facts: &[Fact]) -> Vec<Value> {
    objects(&lab::links(facts), ["label", "url"])
}

fn add_texts(
    texts: &mut Vec<(String, String)>,
    facts: &[Fact],
    field: &str,
    by_detail: bool,
) {
    for fact in lab::all(facts, field) {
        let language = if by_detail { &fact.detail } else { &fact.language };
        if !language.is_empty() && !texts.iter().any(|(known, _)| known == language) {
            texts.push((language.clone(), fact.value.clone()));
        }
    }
}

fn add_tags(tags: &mut Vec<(String, String)>, facts: &[Fact]) {
    let chips =
        ["tag", "theme", "tone"].into_iter().flat_map(|field| lab::all(facts, field));
    for fact in chips {
        let slug = lab::slugged(&fact.value);
        if !tags.iter().any(|(known, _)| lab::slugged(known) == slug) {
            tags.push((slug.clone(), lab::humanize(&slug)));
        }
    }
}

fn add_names(names: &mut Vec<String>, facts: &[Fact], field: &str) {
    for fact in lab::all(facts, field) {
        let lower = fact.value.to_lowercase();
        if !names.iter().any(|known| known.to_lowercase().starts_with(&lower)) {
            names.push(fact.value.clone());
        }
    }
}

fn edition(edition: &Edition) -> Value {
    json!({
        "year": (edition.year > 0).then_some(edition.year),
        "publisher": edition.publisher,
        "isbn": edition.isbn,
        "format": edition.format,
        "cover": (edition.cover > 0).then_some(edition.cover),
        "language": edition.language,
        "price": edition.price,
    })
}

fn work_detail(
    library: &Library,
    id: u32,
    member: Member,
    facts: &[Fact],
    live: &Translated,
) -> Option<Value> {
    let book = library.book(member)?;
    let code = library.code(member);
    let Extras {
        mut descriptions,
        mut titles,
        mut translators,
        mut contributors,
        original_title,
        identifiers,
        editions,
        ..
    } = library.work_extras(id, member);
    let languages = library.members(id).into_iter().filter_map(|other| {
        let language = library.code(other);
        let title = library.book(other)?.title;
        Some(json!({"language": language, "title": title, "url": work_url(id, language)}))
    });
    let mut tags = library.tags(member, &book);
    add_tags(&mut tags, facts);
    add_texts(&mut descriptions, facts, "summary", false);
    add_texts(&mut titles, facts, "title_translation", true);
    add_names(&mut translators, facts, "translator");
    for fact in lab::all(facts, "illustrator") {
        if !contributors.iter().any(|(_, name)| *name == fact.value) {
            contributors.push(("illustrator".to_string(), fact.value.clone()));
        }
    }
    let original_title = match original_title.is_empty() {
        true => lab::first(facts, "original_title").map(|fact| fact.value.clone()),
        false => Some(original_title),
    };
    let first_published = lab::first(facts, "first_published")
        .and_then(|fact| fact.year)
        .filter(|&year| year != book.year as i32);
    let stats = library.popularity(member).filter(|found| found.readers > 0);
    let stats = stats.map(|found| {
        let rating = (found.rating * 100.0).round() / 100.0;
        json!({"readers": found.readers, "ratings": found.ratings, "rating": rating,
            "editions": found.editions})
    });
    let description = library.description(member);
    let stored = description.as_ref().is_some_and(|found| found.translated);
    let description = description.map(|found| found.text);
    let description = description.or_else(|| lab::text_in(facts, "summary", code));
    let machine =
        live.text("translations", code, member.work).filter(|_| description.is_none());
    let translated = stored || machine.is_some();
    let description = description.or(machine.map(str::to_string));
    let original_language = lab::first(facts, "original_language");
    let mut detail = summary(library, member, &book);
    let more = json!({
        "languages": languages.collect::<Vec<_>>(),
        "description": description.map(|text| json!({"language": code, "text": text})),
        "translated": translated,
        "tags": objects(&tags, ["slug", "label"]),
        "series": series_ref(library, member),
        "stats": stats,
        "descriptions": objects(&descriptions, ["language", "text"]),
        "titles": objects(&titles, ["language", "text"]),
        "original_title": original_title,
        "translators": translators,
        "contributors": objects(&contributors, ["role", "name"]),
        "identifiers": identifiers,
        "isbns": present(library.isbns(member)),
        "editions": editions.iter().map(edition).collect::<Vec<_>>(),
        "first_published": first_published,
        "original_language": original_language.map(|fact| &fact.value),
        "settings": present(lab::values(facts, "setting_place")),
        "characters": present(lab::values(facts, "main_character")),
        "awards": present(awards(facts)),
        "links": present(link_refs(facts)),
    });
    if let (Value::Object(detail), Value::Object(more)) = (&mut detail, more) {
        detail.extend(more);
    }
    Some(detail)
}

fn elsewhere(choice: Choice, path: &str, code: Option<&str>) -> Response {
    let Choice::Moved(to) = choice else {
        return ApiError::not_found("Work").into_response();
    };
    let query = code.map(|code| format!("?language={code}")).unwrap_or_default();
    moved(format!("/api/v1/{path}/{to}{query}"))
}

fn resolve(library: &Library, id: u32, code: Option<&str>) -> Option<Member> {
    match library.choose(id, code) {
        Choice::Member(member) => Some(member),
        Choice::Moved(to) => match library.choose(to, code) {
            Choice::Member(member) => Some(member),
            _ => None,
        },
        Choice::Missing => None,
    }
}

fn loaded(found: Option<Response>) -> Response {
    found.unwrap_or_else(|| ApiError::unavailable().into_response())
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
    code: Option<&str>,
) -> impl Iterator<Item = (Member, Book)> + 'a {
    let chosen = code.map(|code| library.language(code));
    let mut seen = HashSet::new();
    let languages = (0..library.catalogues.len())
        .filter(move |&language| chosen.is_none_or(|chosen| chosen == Some(language)));
    languages
        .flat_map(|language| {
            library.pool(language).iter().map(move |&(work, _)| Member { language, work })
        })
        .filter(move |member| seen.insert(member.work))
        .filter_map(|member| Some((member, library.book(member)?)))
}

pub async fn search(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let (page, limit) = paging(&params)?;
    let filter = filter_of(&params)?;
    let query = params.q.trim().to_string();
    let found = blocking(&app, move |library| {
        let wanted = page * limit + 1;
        let depth = if filter.is_open() { wanted } else { wanted.max(FILTERED_DEPTH) };
        let code = filter.language.as_deref();
        let (results, more) = if query.is_empty() {
            let matching = browse(library, code)
                .filter(|(member, book)| filter.accepts(library, *member, book))
                .map(|(member, book)| summary(library, member, &book));
            page_of(matching, page, limit)
        } else {
            let hits = library.search(&query, depth);
            let matching = hits
                .iter()
                .filter_map(|hit| pick(library, hit, code))
                .filter(|(member, book)| filter.accepts(library, *member, book))
                .map(|(member, book)| summary(library, member, book));
            page_of(matching, page, limit)
        };
        Ok(json!({
            "query": query,
            "page": page,
            "limit": limit,
            "more": more,
            "results": results,
        }))
    });
    Ok(reply(found.await))
}

pub async fn work(
    State(app): Shared,
    Path(raw): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let id = id_of("work id", &raw)?;
    let code = language_of(params.language.as_deref())?;
    let (lab, live) = (app.lab(), app.translated());
    let found = blocking(&app, move |library| {
        let member = match library.choose(id, code.as_deref()) {
            Choice::Member(member) => member,
            other => return elsewhere(other, "works", code.as_deref()),
        };
        match work_detail(library, id, member, lab.work(id), &live) {
            Some(mut detail) => {
                let buy = crate::stores::for_book(library, member, lab.prices(id));
                detail["buy"] = buy.iter().map(crate::stores::Buy::json).collect();
                compact(detail)
            }
            None => ApiError::not_found("Work").into_response(),
        }
    });
    Ok(loaded(found.await))
}

pub async fn works(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let ids = ids_of(params.ids.as_deref())?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let mut missing = Vec::new();
        let mut results = Vec::new();
        for id in ids {
            let member = resolve(library, id, code.as_deref())
                .or_else(|| resolve(library, id, None));
            match member.and_then(|member| summary_of(library, member)) {
                Some(found) => results.push(found),
                None => missing.push(id),
            }
        }
        Ok(json!({ "results": results, "missing": missing }))
    });
    Ok(reply(found.await))
}

pub async fn similar(
    State(app): Shared,
    Path(raw): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let id = id_of("work id", &raw)?;
    let limit = bounded("limit", params.limit.as_deref(), SIMILAR_LIMIT, MAX_LIMIT)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let member = match library.choose(id, code.as_deref()) {
            Choice::Member(member) => member,
            other => return elsewhere(other, "similar", code.as_deref()),
        };
        let results = summaries(library, &library.similar(member, &[id], limit));
        compact(json!({ "work": id, "results": results }))
    });
    Ok(loaded(found.await))
}

fn recommended(
    library: &Library,
    seeds: &[u32],
    code: Option<&str>,
    limit: usize,
) -> Vec<Member> {
    let mut scores: HashMap<u32, (f64, Member)> = HashMap::new();
    let wanted = code.and_then(|code| library.language(code));
    let unified: Vec<u32> = seeds.iter().map(|&id| library.unified_of(id)).collect();
    for &seed in seeds {
        let Some(member) =
            resolve(library, seed, code).or_else(|| resolve(library, seed, None))
        else {
            continue;
        };
        for (rank, other) in
            library.similar(member, &unified, limit * 3).into_iter().enumerate()
        {
            let id = library.unified_of(other.work);
            let shown = library.display(id, wanted).unwrap_or(other);
            let entry = scores.entry(id).or_insert((0.0, shown));
            entry.0 += 1.0 / (RANK_DAMPING + rank as f64);
        }
    }
    let mut ranked: Vec<(u32, f64, Member)> =
        scores.into_iter().map(|(id, (score, member))| (id, score, member)).collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut authors = HashSet::new();
    let fresh = ranked.into_iter().filter(|(_, _, member)| {
        let book = library.book(*member);
        let author = book.and_then(|book| Some(book.authors.first()?.number));
        authors.insert(author.unwrap_or(0))
    });
    fresh.take(limit).map(|(_, _, member)| member).collect()
}

pub async fn recommend(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let seeds = ids_of(params.ids.as_deref())?;
    if seeds.len() > MAX_SEEDS {
        return Err(ApiError::invalid(format!("ids needs 1-{MAX_SEEDS} values")));
    }
    let limit = bounded("limit", params.limit.as_deref(), SIMILAR_LIMIT, MAX_LIMIT)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let members = recommended(library, &seeds, code.as_deref(), limit);
        Ok(json!({ "seeds": seeds, "results": summaries(library, &members) }))
    });
    Ok(reply(found.await))
}

fn random_member(library: &Library, filter: &Filter, mut seed: u64) -> Option<Member> {
    let hasher = std::hash::RandomState::new();
    let languages: Vec<usize> = match filter.language.as_deref() {
        Some(code) => vec![library.language(code)?],
        None => (0..library.catalogues.len()).collect(),
    };
    for _ in 0..RANDOM_TRIES {
        seed = hasher.hash_one(seed);
        let language = *languages.get(seed as usize % languages.len().max(1))?;
        let pool = library.pool(language);
        let Some((work, _)) =
            pool.get((seed >> 20) as usize % pool.len().clamp(1, RANDOM_DEPTH))
        else {
            continue;
        };
        let member = Member { language, work: *work };
        let book = library.book(member)?;
        if filter.accepts(library, member, &book) {
            return Some(member);
        }
    }
    None
}

pub async fn random(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let filter = filter_of(&params)?;
    let seed = std::hash::RandomState::new().hash_one(std::time::SystemTime::now());
    let found = blocking(&app, move |library| {
        let member = random_member(library, &filter, seed);
        let found = member.and_then(|member| summary_of(library, member));
        match found {
            Some(found) => with_cache(compact(found), NO_STORE),
            None => ApiError::not_found("Matching work").into_response(),
        }
    });
    Ok(loaded(found.await))
}

fn author_body(
    library: &Library,
    id: u32,
    code: Option<&str>,
    facts: &lab::Lab,
    live: &Translated,
) -> Result<Value, ApiError> {
    let wanted = code.and_then(|code| library.language(code));
    let author =
        library.author(id, wanted).ok_or_else(|| ApiError::not_found("Author"))?;
    let works: Vec<u32> =
        author.works.iter().map(|member| library.unified_of(member.work)).collect();
    let person = author.person;
    let stored = library.bio(author.number, &person.bio, code.unwrap_or("en"), live);
    let photo = photo_path(author.number, PHOTO);
    let facts = facts.author(author.number);
    let pseudonyms = lab::values(facts, "pseudonym");
    let names = lab::aliases(&author.name, &person.names, &pseudonyms);
    let code = code.unwrap_or("en");
    let bio = match stored.text.is_empty() {
        true => lab::text_in(facts, "bio", code).unwrap_or_default(),
        false => stored.text,
    };
    let mut bios = Vec::new();
    add_texts(&mut bios, facts, "bio", false);
    let first = |field: &str| lab::first(facts, field).map(|fact| fact.value.clone());
    let mut body = json!({
        "id": author.number,
        "name": author.name,
        "born": (author.born > 0).then_some(author.born),
        "died": (person.died > 0).then_some(person.died),
        "names": names,
        "bio": bio,
        "translated": stored.translated.then_some(true),
        "identifiers": person.identifiers,
        "url": format!("{SITE}/a/{}", author.number),
        "photos": images(photo.clone(), Shape::Author, PHOTO),
        "photo": photo,
        "works": works,
    });
    let more = json!({
        "birth_date": first("born"),
        "birthplace": first("birthplace"),
        "death_date": first("died"),
        "deathplace": first("deathplace"),
        "nationality": lab::values(facts, "nationality"),
        "occupations": lab::occupations(&lab::values(facts, "occupation")),
        "education": lab::values(facts, "education"),
        "influences": lab::values(facts, "influence"),
        "movements": lab::values(facts, "movement"),
        "awards": awards(facts),
        "bios": objects(&bios, ["language", "text"]),
        "links": link_refs(facts),
    });
    extend(&mut body, more);
    Ok(body)
}

pub async fn author(
    State(app): Shared,
    Path(raw): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let id = id_of("author id", &raw)?;
    let code = language_of(params.language.as_deref())?;
    let (lab, live) = (app.lab(), app.translated());
    let found = blocking(&app, move |library| {
        author_body(library, id, code.as_deref(), &lab, &live)
    });
    Ok(reply(found.await))
}

fn sorted(library: &Library, works: Vec<Member>, sort: &str) -> Vec<(Member, Book)> {
    let mut books: Vec<(Member, Book)> = works
        .into_iter()
        .filter_map(|member| Some((member, library.book(member)?)))
        .collect();
    let year = |book: &Book| if book.year == 0 { u32::MAX } else { book.year };
    match sort {
        "year" => books.sort_by_key(|(_, book)| year(book)),
        "newest" => books.sort_by_key(|(_, book)| std::cmp::Reverse(book.year)),
        "title" => books.sort_by_key(|(_, book)| book.title.to_lowercase()),
        _ => {}
    }
    books
}

pub async fn author_works(
    State(app): Shared,
    Path(raw): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let sort = params.sort.clone().unwrap_or_else(|| "popular".to_string());
    if !["popular", "year", "newest", "title"].contains(&sort.as_str()) {
        return Err(ApiError::invalid("sort must be popular, year, newest or title"));
    }
    let id = id_of("author id", &raw)?;
    let (page, limit) = paging(&params)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let wanted = code.as_deref().and_then(|code| library.language(code));
        let author =
            library.author(id, wanted).ok_or_else(|| ApiError::not_found("Author"))?;
        let total = author.works.len();
        let books = sorted(library, author.works, &sort);
        let shown = books.iter().map(|(member, book)| summary(library, *member, book));
        let (results, more) = page_of(shown, page, limit);
        Ok(json!({
            "author": author.number,
            "sort": sort,
            "total": total,
            "page": page,
            "limit": limit,
            "more": more,
            "results": results,
        }))
    });
    Ok(reply(found.await))
}

fn named_authors(library: &Library, query: &str, limit: usize) -> Vec<Value> {
    let words = tokenize(query);
    let hits = library.search(query, NAME_HITS);
    let mut seen = HashSet::new();
    let credited = hits.iter().flat_map(|hit| &hit.books).flat_map(|book| &book.authors);
    let named = credited.filter(|author| is_named(&words, &author.name));
    let numbers = named.map(|author| library.author_of(author.number));
    let fresh = numbers.filter(|&number| seen.insert(number)).take(limit);
    let found = fresh.filter_map(|number| {
        let author = library.author(number, None)?;
        Some(json!({
            "id": author.number,
            "name": author.name,
            "born": (author.born > 0).then_some(author.born),
            "works": author.works.len(),
            "url": format!("{SITE}/a/{}", author.number),
            "photo": photo_path(author.number, PHOTO),
        }))
    });
    found.collect()
}

pub async fn authors(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let limit = bounded("limit", params.limit.as_deref(), NAME_LIMIT, MAX_NAMES)?;
    let query = params.q.trim().to_string();
    let found = blocking(&app, move |library| {
        let results = named_authors(library, &query, limit);
        Ok(json!({ "query": query, "results": results }))
    });
    Ok(reply(found.await))
}

fn series_body(
    library: &Library,
    id: u32,
    code: Option<&str>,
) -> Result<Value, ApiError> {
    let members = library.members(id);
    let wanted = code.and_then(|code| library.language(code));
    let preferred = members.iter().find(|member| Some(member.language) == wanted);
    let ordered = preferred.into_iter().chain(&members);
    let series = ordered.clone().find_map(|&member| library.series(member));
    let series = series.ok_or_else(|| ApiError::not_found("Series"))?;
    let language = series.members.first().map(|&member| library.code(member).to_string());
    let works =
        series.members.iter().zip(&series.positions).filter_map(|(member, &at)| {
            let mut entry = summary_of(library, *member)?;
            entry["work"] = json!(library.unified_of(member.work));
            entry["position"] = json!(at);
            Some(entry)
        });
    let link = language.as_ref().map_or(String::new(), |code| format!("/{code}"));
    Ok(json!({
        "id": series.first,
        "name": series.name,
        "language": language,
        "url": format!("{SITE}/series/{}{link}", series.first),
        "works": works.collect::<Vec<_>>(),
    }))
}

pub async fn series(
    State(app): Shared,
    Path(raw): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let id = id_of("series id", &raw)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| series_body(library, id, code.as_deref()));
    Ok(reply(found.await))
}

pub async fn series_search(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let limit = bounded("limit", params.limit.as_deref(), NAME_LIMIT, MAX_NAMES)?;
    let query = params.q.trim().to_string();
    let found = blocking(&app, move |library| {
        let hits = library.search(&query, NAME_HITS);
        let mut seen = HashSet::new();
        let found = hits
            .iter()
            .filter_map(|hit| hit_member(library, hit))
            .filter_map(|(member, _)| Some((member, library.series(member)?)))
            .filter(|(_, series)| seen.insert(series.first))
            .take(limit)
            .map(|(member, series)| {
                let code = library.code(member);
                json!({
                    "id": series.first,
                    "name": series.name,
                    "language": code,
                    "volumes": series.members.len(),
                    "url": format!("{SITE}/series/{}/{code}", series.first),
                })
            });
        Ok(json!({ "query": query, "results": found.collect::<Vec<_>>() }))
    });
    Ok(reply(found.await))
}

fn isbn_body(library: &Library, key: u32) -> Option<Value> {
    let member = library.isbn(key)?;
    let isbn = isbn_of(key);
    Some(json!({
        "isbn10": isbn10(&isbn),
        "isbn": isbn,
        "work": library.unified_of(member.work),
        "language": library.code(member),
        "book": summary_of(library, member),
    }))
}

pub async fn isbn(State(app): Shared, Path(raw): Path<String>) -> Response {
    let Some(key) = isbn_key(&raw) else {
        return ApiError::invalid("not a valid ISBN").into_response();
    };
    let found = blocking(&app, move |library| {
        isbn_body(library, key).ok_or_else(|| ApiError::not_found("ISBN"))
    });
    reply(found.await)
}

pub async fn isbns(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let inputs = list_of("isbns", params.isbns.as_deref())?;
    let found = blocking(&app, move |library| {
        let (mut results, mut missing, mut invalid) =
            (Vec::new(), Vec::new(), Vec::new());
        for input in inputs {
            match isbn_key(&input) {
                None => invalid.push(input),
                Some(key) => match isbn_body(library, key) {
                    Some(found) => results.push(found),
                    None => missing.push(input),
                },
            }
        }
        Ok(json!({ "results": results, "missing": missing, "invalid": invalid }))
    });
    Ok(reply(found.await))
}

pub async fn isbn_check(Path(raw): Path<String>) -> Response {
    let isbn = isbn_key(&raw).map(isbn_of);
    compact(json!({
        "input": raw,
        "valid": isbn.is_some(),
        "isbn10": isbn.as_deref().and_then(isbn10),
        "isbn13": isbn,
    }))
}

fn suggestions(library: &Library, query: &str) -> Vec<Value> {
    let hits = library.search(query, SUGGEST_WORKS);
    let words = tokenize(query);
    let mut seen = HashSet::new();
    let credited = hits.iter().flat_map(|hit| &hit.books).flat_map(|book| &book.authors);
    let named = credited
        .filter(|author| is_named(&words, &author.name) && seen.insert(author.number));
    let authors = named.take(SUGGEST_AUTHORS).map(|author| {
        json!({"kind": "author", "id": author.number, "label": author.name,
            "detail": "Author"})
    });
    let works = hits.iter().take(SUGGEST_WORKS).filter_map(|hit| {
        let (member, book) = hit_member(library, hit)?;
        let author = book.authors.first().map(|author| author.name.clone());
        let year = (book.year > 0).then(|| book.year.to_string());
        let detail = author.into_iter().chain(year).collect::<Vec<_>>().join(" · ");
        Some(json!({"kind": "work", "id": hit.work, "language": library.code(member),
            "label": book.title, "detail": detail}))
    });
    authors.chain(works).collect()
}

pub async fn suggest(State(app): Shared, Query(params): Query<Params>) -> Response {
    let query = params.q.trim_start().to_string();
    let found = blocking(&app, move |library| {
        let suggestions = suggestions(library, &query);
        Ok(json!({ "query": query, "suggestions": suggestions }))
    });
    reply(found.await)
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
                    "url": format!("{SITE}/l/{code}"),
                })
            })
            .collect();
        languages.sort_by_key(|language| std::cmp::Reverse(language["works"].as_u64()));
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
        Ok(json!({ "language": code, "tags": tags.collect::<Vec<_>>() }))
    });
    Ok(reply(found.await))
}

pub async fn catalogue(
    State(app): Shared,
    Path(code): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let (page, limit) = paging(&params)?;
    let code = language_of(Some(&code))?;
    let filter = filter_of(&Params { language: None, ..params })?;
    let code = code.ok_or_else(|| ApiError::invalid("language"))?;
    let found = blocking(&app, move |library| {
        let language =
            library.language(&code).ok_or_else(|| ApiError::not_found("Language"))?;
        let matching = library
            .pool(language)
            .iter()
            .map(|&(work, _)| Member { language, work })
            .filter_map(|member| Some((member, library.book(member)?)))
            .filter(|(member, book)| filter.accepts(library, *member, book))
            .map(|(member, book)| summary(library, member, &book));
        let (results, more) = page_of(matching, page, limit);
        Ok(json!({
            "language": code,
            "total": library.catalogues[language].work_count(),
            "page": page,
            "limit": limit,
            "more": more,
            "results": results,
        }))
    });
    Ok(reply(found.await))
}

pub async fn fallback() -> ApiError {
    ApiError::not_found("Endpoint")
}
