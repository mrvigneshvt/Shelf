use super::*;

fn series_ref(library: &Library, member: Member) -> Option<Value> {
    let series = library.series(member)?;
    let index = series.positions.iter().position(|&at| at == series.position);
    let neighbour = |offset: isize| {
        let at = index?.checked_add_signed(offset)?;
        series.members.get(at).map(|other| library.unified_of(other.work))
    };
    Some(strip(json!({
        "id": series.first,
        "position": series.position,
        "previous": neighbour(-1),
        "next": neighbour(1),
        "name": series.name,
    })))
}

pub(super) fn awards(facts: &[Fact]) -> Vec<Value> {
    let found = lab::all(facts, "award");
    let award = |fact: &Fact| {
        strip(json!({"name": fact.value, "result": fact.detail, "year": fact.year}))
    };
    found.map(award).collect()
}

fn adaptations(facts: &[Fact]) -> Vec<Value> {
    let found = lab::all(facts, "adaptation");
    let adaptation = |fact: &Fact| {
        strip(json!({"title": fact.value, "medium": fact.detail, "year": fact.year}))
    };
    found.map(adaptation).collect()
}

fn related(facts: &[Fact]) -> Vec<Value> {
    let found = lab::all(facts, "related_work");
    found
        .map(|fact| strip(json!({"title": fact.value, "relation": fact.detail})))
        .collect()
}

pub(super) fn link_refs(facts: &[Fact]) -> Vec<Value> {
    objects(&lab::links(facts), ["label", "url"])
}

pub(super) fn add_texts(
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
    let formats = format_names(edition.format).map(str::to_lowercase);
    strip(json!({
        "year": (edition.year > 0).then_some(edition.year),
        "publisher": edition.publisher,
        "isbn": edition.isbn,
        "formats": formats.collect::<Vec<_>>(),
        "identifier": edition.identifier,
        "cover": (edition.cover > 0).then_some(edition.cover),
        "language": edition.language,
        "price": edition.price,
    }))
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
        Some(json!({"language": language, "title": title}))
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
    let description = library.description(member);
    let stored = description.as_ref().is_some_and(|found| found.translated);
    let description = description.map(|found| found.text);
    let description = description.or_else(|| lab::text_in(facts, "summary", code));
    let machine =
        live.text("translations", code, member.work).filter(|_| description.is_none());
    let translated = stored || machine.is_some();
    let description = description.or(machine.map(str::to_string));
    let values = |field: &str| lab::values(facts, field);
    let first = |field: &str| lab::first(facts, field).map(|fact| &fact.value);
    let count = |field: &str| first(field).and_then(|value| value.parse::<u32>().ok());
    let mut detail = summary(library, member, &book);
    let more = json!({
        "languages": languages.collect::<Vec<_>>(),
        "description": description.map(|text| json!({"language": code, "text": text})),
        "translated": translated.then_some(true),
        "tags": objects(&tags, ["slug", "label"]),
        "series": series_ref(library, member),
        "descriptions": objects(&descriptions, ["language", "text"]),
        "titles": objects(&titles, ["language", "text"]),
        "original_title": original_title,
        "translators": translators,
        "contributors": objects(&contributors, ["role", "name"]),
        "identifiers": identifiers,
        "isbns": library.isbns(member),
        "editions": editions.iter().map(edition).collect::<Vec<_>>(),
        "first_published": first_published,
        "original_language": first("original_language"),
        "form": first("form"),
        "audience": first("audience"),
        "pages": count("page_count"),
        "words": count("word_count"),
        "narration": first("narration"),
        "pace": first("pace"),
        "settings": values("setting_place"),
        "periods": values("setting_period"),
        "characters": values("main_character"),
        "content_notes": values("content_note"),
        "adaptations": adaptations(facts),
        "related": related(facts),
        "awards": awards(facts),
        "links": link_refs(facts),
    });
    extend(&mut detail, more);
    Some(detail)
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

pub async fn work(
    State(app): Shared,
    Path(raw): Path<String>,
    RawQuery(query): RawQuery,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let id = id_of("work id", &raw)?;
    let code = language_of(params.language.as_deref())?;
    let (lab, live) = (app.lab(), app.translated());
    let found = blocking(&app, move |library| {
        let member = match library.choose(id, code.as_deref()) {
            Choice::Member(member) => member,
            other => return elsewhere(other, "Work", "works", query.as_deref()),
        };
        match work_detail(library, id, member, lab.work(id), &live) {
            Some(mut detail) => {
                let buy = crate::stores::for_book(library, member, lab.prices(id));
                let buy: Vec<Value> = buy.iter().map(|buy| strip(buy.json())).collect();
                extend(&mut detail, json!({ "buy": buy }));
                Json(detail).into_response()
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
    RawQuery(query): RawQuery,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let id = id_of("work id", &raw)?;
    let limit = bounded("limit", params.limit.as_deref(), SIMILAR_LIMIT, MAX_SIMILAR)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let member = match library.choose(id, code.as_deref()) {
            Choice::Member(member) => member,
            other => return elsewhere(other, "Work", "similar", query.as_deref()),
        };
        let results = summaries(library, &library.similar(member, &[id], limit));
        Json(json!({ "results": results })).into_response()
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
    let limit = bounded("limit", params.limit.as_deref(), SIMILAR_LIMIT, MAX_SIMILAR)?;
    let code = language_of(params.language.as_deref())?;
    let found = blocking(&app, move |library| {
        let members = recommended(library, &seeds, code.as_deref(), limit);
        Ok(json!({ "results": summaries(library, &members) }))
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
    let rare: Vec<(Member, Book)> = browse(library, filter).take(RARE_MATCHES).collect();
    rare.get(seed as usize % rare.len().max(1)).map(|&(member, _)| member)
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
            Some(found) => with_cache(Json(found).into_response(), NO_STORE),
            None => ApiError::not_found("Matching work").into_response(),
        }
    });
    Ok(loaded(found.await))
}
