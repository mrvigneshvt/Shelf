use super::*;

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
