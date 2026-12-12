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
    let person = author.person;
    let stored = library.bio(author.number, &person.bio, code.unwrap_or("en"), live);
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
    let mut body = strip(json!({
        "id": author.number,
        "name": author.name,
        "born": (author.born > 0).then_some(author.born),
        "died": (person.died > 0).then_some(person.died),
        "names": names,
        "bio": bio,
        "translated": stored.translated.then_some(true),
        "identifiers": person.identifiers,
        "photo": photo_path(author.number, PHOTO).map(|_| true),
        "work_count": author.works.len(),
    }));
    let more = json!({
        "birth_date": first("born"),
        "birthplace": first("birthplace"),
        "death_date": first("died"),
        "deathplace": first("deathplace"),
        "legal_name": first("legal_name"),
        "writing_languages": lab::values(facts, "writing_language"),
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

pub async fn author_works(
    State(app): Shared,
    Path(raw): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let sort = sort_of(params.sort.as_deref())?;
    let id = id_of("author id", &raw)?;
    let paging = paging(&params)?;
    let filter = filter_of(&params)?;
    let found = blocking(&app, move |library| {
        let wanted = filter.language.as_deref().and_then(|code| library.language(code));
        let author =
            library.author(id, wanted).ok_or_else(|| ApiError::not_found("Author"))?;
        let members = author.works.into_iter();
        let books: Vec<_> = members
            .filter_map(|member| Some((member, library.book(member)?)))
            .filter(|(member, book)| filter.accepts(library, *member, book))
            .collect();
        let total = books.len();
        let books = ordered(library, books.into_iter(), &sort);
        let mut body = listing(library, books, paging);
        body["total"] = json!(total);
        Ok(body)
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
        Some(strip(json!({
            "id": author.number,
            "name": author.name,
            "born": (author.born > 0).then_some(author.born),
            "works": author.works.len(),
            "photo": photo_path(author.number, PHOTO).map(|_| true),
        })))
    });
    found.collect()
}

pub async fn authors(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let limit = bounded("limit", params.limit.as_deref(), NAME_LIMIT, MAX_NAMES)?;
    let found = blocking(&app, move |library| {
        Ok(json!({ "results": named_authors(library, params.q.trim(), limit) }))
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
            entry["position"] = json!(at);
            Some(entry)
        });
    Ok(json!({
        "id": series.first,
        "name": series.name,
        "language": language,
        "works": works.collect::<Vec<_>>(),
    }))
}

pub async fn series(
    State(app): Shared,
    Path(raw): Path<String>,
    RawQuery(query): RawQuery,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let id = id_of("series id", &raw)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| match library.choose(id, None) {
        Choice::Member(_) => reply(Some(series_body(library, id, code.as_deref()))),
        other => elsewhere(other, "Series", "series", query.as_deref()),
    });
    Ok(loaded(found.await))
}

pub async fn series_search(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let limit = bounded("limit", params.limit.as_deref(), NAME_LIMIT, MAX_NAMES)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let hits = library.search(params.q.trim(), NAME_HITS);
        let mut seen = HashSet::new();
        let found = hits
            .iter()
            .filter_map(|hit| pick(library, hit, code.as_deref()))
            .filter_map(|(member, _)| Some((member, library.series(member)?)))
            .filter(|(_, series)| seen.insert(series.first))
            .take(limit)
            .map(|(member, series)| {
                json!({
                    "id": series.first,
                    "name": series.name,
                    "language": library.code(member),
                    "volumes": series.members.len(),
                })
            });
        Ok(json!({ "results": found.collect::<Vec<_>>() }))
    });
    Ok(reply(found.await))
}
