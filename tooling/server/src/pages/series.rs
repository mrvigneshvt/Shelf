use super::*;

pub async fn series(
    State(app): Shared,
    Path(segments): Path<Vec<String>>,
    Query(params): Query<Params>,
) -> Response {
    let Some((id, code)) = id_and_code(segments) else { return not_found() };
    let page = params.p.min(MAX_PAGE);
    let found = blocking(&app, move |library| {
        let member = match resolve(library, "/series", id, code.as_deref()) {
            Ok(member) => member,
            Err(target) => return target.map_or_else(not_found, moved),
        };
        let codes = library
            .members(id)
            .into_iter()
            .filter(|&other| library.series(other).is_some());
        let codes: Vec<&str> = codes.map(|other| library.code(other)).collect();
        let Some(series) = library.series(member) else {
            let listed = codes.first().map(|code| format!("/series/{id}/{code}"));
            return listed.map_or_else(not_found, moved);
        };
        let base = format!("/series/{id}/{}", library.code(member));
        if code.is_none() {
            return moved(base);
        }
        let total = series.members.len();
        let Some(Pager { shown, link, previous, next }) = pager(&base, page, total)
        else {
            return moved(base);
        };
        let offset = &series.positions[shown.start..];
        let mut shown_rows = rows(library, &series.members[shown]);
        for (row, position) in shown_rows.iter_mut().zip(offset) {
            row.detail = format!("#{position} · {}", row.detail);
        }
        let authors = series_authors(library, &series.members);
        let by = authors.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>();
        let by = match by.is_empty() {
            true => String::new(),
            false => format!(" by {}", by.join(", ")),
        };
        let note = format!("{} in reading order{by}", books(total));
        let titles = shown_rows.iter().take(SUMMARY_TITLES);
        let titles: Vec<&str> = titles.map(|row| row.title.as_str()).collect();
        let summary = format!("{note}: {}", titles.join(", "));
        let data = series_data(&series.name, &link, &authors, &shown_rows, offset);
        render(SeriesPage {
            books: books(total),
            by: authors
                .first()
                .map(|(_, name)| format!(" by {name}"))
                .unwrap_or_default(),
            summary,
            alternates: alternates(&format!("/series/{id}"), codes.into_iter()),
            link,
            note,
            authors,
            data,
            name: series.name,
            rows: shown_rows,
            previous,
            next,
        })
    });
    respond(found.await)
}

fn series_authors(library: &Library, members: &[Member]) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    let books = members.iter().filter_map(|&member| library.book(member));
    for book in books {
        let Some(author) = book.authors.first() else { continue };
        let number = library.author_of(author.number);
        if seen.insert(number) {
            found.push((format!("/a/{number}/{}", book.language), author.name.clone()));
        }
    }
    found.truncate(3);
    found
}

fn series_data(
    name: &str,
    link: &str,
    authors: &[(String, String)],
    rows: &[Row],
    positions: &[u32],
) -> String {
    let parts = rows.iter().zip(positions).map(|(row, position)| {
        json!({"@type": "Book", "name": row.title, "position": position,
            "url": format!("https://shlf.bid{}", row.link)})
    });
    let authors = authors.iter().map(|(link, name)| {
        json!({"@type": "Person", "name": name, "url": format!("https://shlf.bid{link}")})
    });
    linked_data(json!({
        "@type": "BookSeries",
        "name": name,
        "url": format!("https://shlf.bid{link}"),
        "author": authors.collect::<Vec<_>>(),
        "hasPart": parts.collect::<Vec<_>>(),
    }))
}

const SITEMAP_BOOKS: usize = 15_000;

type Entry = (String, Option<String>);

fn sitemap_xml(tag: &str, links: impl Iterator<Item = Entry>) -> Response {
    let image = |path: String| {
        format!(
            "<image:image><image:loc>https://shlf.bid{path}</image:loc></image:image>"
        )
    };
    let entries: String = links
        .map(|(link, picture)| {
            let picture = picture.map(image).unwrap_or_default();
            format!("<{tag}><loc>https://shlf.bid{link}</loc>{picture}</{tag}>")
        })
        .collect();
    let set = if tag == "url" { "urlset" } else { "sitemapindex" };
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <{set} xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\" \
         xmlns:image=\"http://www.google.com/schemas/sitemap-image/1.1\">{entries}</{set}>"
    );
    let headers = [(header::CONTENT_TYPE, "application/xml; charset=utf-8")];
    with_cache((headers, body).into_response(), CACHE_DAILY)
}

pub async fn sitemaps(State(app): Shared) -> Response {
    let page = blocking(&app, |library| {
        let links = library.catalogues.iter().flat_map(|catalogue| {
            let chunks = (catalogue.work_count() as usize).div_ceil(SITEMAP_BOOKS);
            let code = &catalogue.language;
            (0..chunks).map(move |chunk| (format!("/sitemap/{code}-{chunk}.xml"), None))
        });
        let pages = std::iter::once(("/sitemap/pages.xml".to_string(), None));
        sitemap_xml("sitemap", pages.chain(links))
    });
    respond(page.await)
}

fn sitemap_chunk(file: &str) -> Option<(String, usize)> {
    let (code, chunk) = file.strip_suffix(".xml")?.rsplit_once('-')?;
    Some((code.to_string(), chunk.parse().ok()?))
}

pub async fn sitemap(State(app): Shared, Path(file): Path<String>) -> Response {
    if file == "pages.xml" {
        let pages = ["/", "/api", "/docs", "/lost-books"];
        return sitemap_xml(
            "url",
            pages.map(|page| (page.to_string(), None)).into_iter(),
        );
    }
    let Some((code, chunk)) = sitemap_chunk(&file) else { return not_found() };
    let page = blocking(&app, move |library| {
        let Some(language) = library.language(&code) else { return not_found() };
        let catalogue = &library.catalogues[language];
        let mut works = catalogue.works().to_vec();
        works.sort_by_cached_key(|&work| Reverse(catalogue.score(work) as u64));
        let Some(works) = works.chunks(SITEMAP_BOOKS).nth(chunk) else {
            return not_found();
        };
        let mut seen = HashSet::new();
        let first = (chunk == 0).then(|| (format!("/l/{code}"), None));
        let mut links: Vec<Entry> = first.into_iter().collect();
        for &work in works {
            let member = Member { language, work };
            let Some(book) = library.book(member) else { continue };
            let link = Some((book_link(library, member), cover_path(&book, COVER)));
            let author = book.authors.first().map(|a| library.author_of(a.number));
            let author = author
                .filter(|&id| id > 0)
                .map(|id| (format!("/a/{id}/{code}"), photo_path(id, PHOTO)));
            let series = library.series(member);
            let series = series.map(|s| series_link(library, &s, Some(&code)));
            let series = series.filter(|link| !link.is_empty()).map(|link| (link, None));
            let found = [link, author, series].into_iter().flatten();
            links.extend(found.filter(|(link, _)| seen.insert(link.clone())));
        }
        sitemap_xml("url", links.into_iter())
    });
    respond(page.await)
}

pub async fn catalogue(
    State(app): Shared,
    Path(code): Path<String>,
    Query(params): Query<Params>,
) -> Response {
    let page = params.p.min(MAX_PAGE);
    let found = blocking(&app, move |library| {
        let Some(language) = library.language(&code) else { return not_found() };
        let popular = library.pool(language);
        let base = format!("/l/{code}");
        let Some(Pager { shown, link, previous, next }) =
            pager(&base, page, popular.len())
        else {
            return moved(base);
        };
        let shown: Vec<Member> =
            popular[shown].iter().map(|&(work, _)| Member { language, work }).collect();
        let total = library.catalogues[language].work_count();
        render(ListPage {
            link,
            kind: format!("popular {} books", language_name(&code)),
            name: native_name(&code).to_string(),
            note: format!(
                "{} books in {}, most read first",
                grouped(total),
                language_name(&code)
            ),
            start: page * LIST_PER_PAGE + 1,
            rows: rows(library, &shown),
            previous,
            next,
        })
    });
    respond(found.await)
}
