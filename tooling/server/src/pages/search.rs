use super::*;

pub fn is_named(words: &[String], name: &str) -> bool {
    let name = tokenize(name);
    words.iter().all(|word| name.iter().any(|part| part.starts_with(word)))
}

fn matching_authors(library: &Library, query: &str, hits: &[Hit]) -> Vec<AuthorHit> {
    let words = tokenize(query);
    let mut found: Vec<AuthorHit> = Vec::new();
    let books = hits.iter().take(AUTHOR_HITS).flat_map(|hit| &hit.books);
    for author in books.flat_map(|book| &book.authors) {
        let number = library.author_of(author.number);
        if !is_named(&words, &author.name) || found.iter().any(|known| known.id == number)
        {
            continue;
        }
        let Some(record) = library.author(number, None) else { continue };
        let born = (record.born > 0).then(|| format!("born {}", record.born));
        let books = Some(format!("{} books", record.works.len()));
        found.push(AuthorHit {
            id: number,
            name: author.name.clone(),
            detail: [born, books].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            photo: photo_path(number, SMALL_PHOTO).unwrap_or_default(),
        });
        if found.len() >= SEARCH_AUTHORS {
            break;
        }
    }
    found
}

pub fn hit_member<'a>(library: &Library, hit: &'a Hit) -> Option<(Member, &'a Book)> {
    let members = hit.books.iter().filter_map(|book| {
        Some((
            Member { language: library.language(&book.language)?, work: book.work },
            book,
        ))
    });
    members.min_by_key(|(member, _)| member.language)
}

pub async fn search(State(app): Shared, Query(params): Query<Params>) -> Response {
    let query = params.q.trim().to_string();
    if query.is_empty() {
        return Redirect::to("/").into_response();
    }
    let page = params.p.min(MAX_SEARCH_PAGE);
    let found = blocking(&app, move |library| {
        if let Some(member) = isbn_key(&query).and_then(|key| library.isbn(key)) {
            return Redirect::to(&book_link(library, member)).into_response();
        }
        let shown = (page + 1) * RESULTS_PER_PAGE;
        let hits = library.search(&query, shown + 1);
        let rows = hits.iter().skip(page * RESULTS_PER_PAGE).take(RESULTS_PER_PAGE);
        let rows = rows.filter_map(|hit| hit_member(library, hit));
        let base = format!("/s?q={}", encode_query(&query));
        let (previous, next) = page_links(&base, page, hits.len() > shown);
        let authors = match page {
            0 => matching_authors(library, &query, &hits),
            _ => Vec::new(),
        };
        render(Results {
            rows: rows.map(|(member, book)| book_row(library, member, book)).collect(),
            authors,
            query,
            previous,
            next,
        })
    });
    respond(found.await)
}

pub async fn isbn(State(app): Shared, Path(raw): Path<String>) -> Response {
    let found = blocking(&app, move |library| {
        match isbn_key(&raw).and_then(|key| library.isbn(key)) {
            Some(member) => Redirect::to(&book_link(library, member)).into_response(),
            None => not_found(),
        }
    });
    respond(found.await)
}

pub async fn random(State(app): Shared) -> Response {
    let seed = RandomState::new().hash_one(SystemTime::now()) as usize;
    let found = blocking(&app, move |library| {
        if library.catalogues.is_empty() {
            return not_found();
        }
        let language = seed % library.catalogues.len();
        let popular = library.pool(language);
        let Some(&(work, _)) =
            popular.get((seed >> 16) % popular.len().clamp(1, RANDOM_DEPTH))
        else {
            return not_found();
        };
        let target = book_link(library, Member { language, work });
        with_cache(Redirect::to(&target).into_response(), NO_STORE)
    });
    respond(found.await)
}
