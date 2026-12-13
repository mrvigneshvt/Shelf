use super::*;
use crate::random_number;
use axum::http::header::CACHE_CONTROL;
use bookinfo::offline::{
    books::POPULAR, isbn::isbn_key, languages::native_name, library::Found,
    search::Query as Search,
};
use std::collections::HashSet;

const RESULTS_PER_PAGE: usize = 20;
const MAX_RESULTS_PAGE: usize = 11;
const FOUND_AUTHORS: usize = 3;
const SEARCHED_FOR_AUTHORS: usize = 20;
const SERIES_AUTHORS: usize = 3;
const SUMMARY_TITLES: usize = 6;
const RANDOM_DEPTH: u64 = 1000;

struct FoundAuthor<'a> {
    number: u32,
    name: &'a str,
    detail: String,
    photo: String,
}

#[derive(Template)]
#[template(path = "results.html")]
struct Results<'a> {
    query: &'a str,
    encoded: String,
    authors: Vec<FoundAuthor<'a>>,
    rows: Vec<Row<'a>>,
    previous: Option<String>,
    next: Option<String>,
}

#[derive(Template)]
#[template(path = "list.html")]
struct List<'a> {
    link: String,
    kind: String,
    name: &'static str,
    note: String,
    start: usize,
    rows: Vec<Row<'a>>,
    previous: Option<String>,
    next: Option<String>,
}

#[derive(Template)]
#[template(path = "series.html")]
struct SeriesPage<'a> {
    name: &'a str,
    books: String,
    by: String,
    note: String,
    text: &'a str,
    summary: String,
    authors: Vec<(String, &'a str)>,
    alternates: Vec<(String, String)>,
    link: String,
    data: String,
    rows: Vec<Row<'a>>,
    previous: Option<String>,
    next: Option<String>,
}

pub async fn search(
    Loaded(shelf): Loaded,
    Query(parameters): Query<Parameters>,
) -> Response {
    let query = parameters.q.trim();
    if query.is_empty() {
        return Redirect::to("/").into_response();
    }
    if let Some(found) = isbn_key(query).and_then(|key| shelf.books.isbn(key)) {
        return Redirect::to(&shelf.link(shelf.books.edition(found))).into_response();
    }
    let page = parameters.p.min(MAX_RESULTS_PAGE);
    let (start, end) = (page * RESULTS_PER_PAGE, (page + 1) * RESULTS_PER_PAGE);
    let hits = Search::new(&shelf.books, query).search(end + 1, |_, _| true);
    let found = hits.iter().map(|hit| hit.edition);
    let found = found.filter(|&hit| !shelf.is_merged(shelf.books.edition(hit)));
    let found: Vec<u32> = found.collect();
    let mut authors = Vec::new();
    if page == 0 {
        let searched = &found[..found.len().min(SEARCHED_FOR_AUTHORS)];
        authors = shelf.named_authors(searched, query);
        authors.truncate(FOUND_AUTHORS);
    }
    let authors = authors.into_iter().map(|(index, name)| {
        let author = shelf.books.author(index);
        let born = (author.born > 0).then(|| format!("born {}", author.born));
        let books = counted(shelf.books.author_works(index).len(), "book");
        FoundAuthor {
            number: author.number,
            name,
            detail: joined(&[&born.unwrap_or_default(), &books], " · "),
            photo: shelf.photo(author.number, SMALL_PHOTO).unwrap_or_default(),
        }
    });
    let base = format!("/s?q={}", encoded(query));
    let lowered = query.to_lowercase();
    let added = super::new::rows(&shelf, |title, authors| {
        let text = format!("{title} {}", authors.join(" ")).to_lowercase();
        page == 0 && lowered.split_whitespace().all(|word| text.contains(word))
    });
    let rows = found.iter().take(end).skip(start).map(|&number| row(&shelf, number));
    render(Results {
        query,
        encoded: encoded(query),
        authors: authors.collect(),
        rows: added.into_iter().chain(rows).collect(),
        previous: page.checked_sub(1).map(|page| page_link(&base, page)),
        next: (found.len() > end).then(|| page_link(&base, page + 1)),
    })
}

fn encoded(text: &str) -> String {
    let encode = |byte: u8| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
            char::from(byte).to_string()
        }
        b' ' => "+".to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(encode).collect()
}

pub async fn isbn(Loaded(shelf): Loaded, Path(isbn): Path<String>) -> Response {
    let digits: String = isbn.chars().filter(char::is_ascii_digit).collect();
    if let Some(book) = shelf.changes.book_of(&digits) {
        return Redirect::to(&format!("/b/{book}")).into_response();
    }
    match isbn_key(&isbn).and_then(|key| shelf.books.isbn(key)) {
        Some(found) => {
            Redirect::to(&shelf.link(shelf.books.edition(found))).into_response()
        }
        None => not_found(),
    }
}

pub async fn random(Loaded(shelf): Loaded) -> Response {
    let language = random_number() % shelf.books.languages.len() as u64;
    let listed = shelf.books.listed(language as u8);
    let depth = RANDOM_DEPTH.min(listed.len() as u64);
    let chosen = listed[(random_number() % depth) as usize];
    let link = shelf.link(shelf.books.edition(chosen));
    ([(CACHE_CONTROL, "no-store")], Redirect::to(&link)).into_response()
}

pub async fn language(
    Loaded(shelf): Loaded,
    Path(code): Path<String>,
    Query(parameters): Query<Parameters>,
) -> Response {
    let Some(index) = shelf.books.language(&code) else { return not_found() };
    let listed = shelf.books.listed(index);
    let popular = &listed[..listed.len().min(POPULAR)];
    let base = format!("/l/{code}");
    let page = parameters.p.min(MAX_PAGE);
    let Some(pager) = Pager::new(&base, page, popular.len()) else {
        return moved(base);
    };
    let name = english_name(&code);
    let shown = popular[pager.shown.clone()].iter();
    render(List {
        link: pager.link,
        kind: format!("popular {name} books"),
        name: native_name(&code),
        note: format!(
            "{} books in {name}, most read first",
            grouped(listed.len() as u32)
        ),
        start: pager.shown.start,
        rows: shown.map(|&number| row(&shelf, number)).collect(),
        previous: pager.previous,
        next: pager.next,
    })
}

pub async fn series(
    Loaded(shelf): Loaded,
    Path(path): Path<String>,
    Query(parameters): Query<Parameters>,
) -> Response {
    let Some((id, code)) = number_and_code(&path) else { return not_found() };
    let group = match shelf.find(id) {
        Found::Book(group) => group,
        Found::Moved(to) => {
            let code = code.map(|code| format!("/{code}")).unwrap_or_default();
            return moved(format!("/series/{to}{code}"));
        }
        Found::Missing => return not_found(),
    };
    let members =
        shelf.books.members(group).iter().map(|&member| shelf.books.edition(member));
    let listed = members.filter(|edition| edition.series().is_some());
    let languages: Vec<u8> = listed.map(|edition| edition.language).collect();
    let Some(&first) = languages.first() else { return not_found() };
    let wanted = code.and_then(|code| shelf.books.language(code));
    let language =
        wanted.filter(|language| languages.contains(language)).unwrap_or(first);
    let base = format!("/series/{id}/{}", shelf.books.code(language));
    if code != Some(shelf.books.code(language)) {
        return moved(base);
    }

    let edition = shelf.books.edition(shelf.books.shown(group, Some(language)));
    let Some(series) = shelf.series_of(edition) else { return not_found() };
    let total = series.volumes.len();
    let page = parameters.p.min(MAX_PAGE);
    let Some(pager) = Pager::new(&base, page, total) else { return moved(base) };
    let shown = &series.volumes[pager.shown];
    let rows = shown.iter().map(|&(position, number)| {
        let row = row(&shelf, number);
        Row { detail: format!("#{position} · {}", row.detail), ..row }
    });
    let rows: Vec<Row> = rows.collect();
    let authors = series_authors(&shelf, &series.volumes);
    let names: Vec<&str> = authors.iter().map(|(_, name)| *name).collect();
    let by = |names: &str| match names {
        "" => String::new(),
        names => format!(" by {names}"),
    };
    let books = counted(total, "book");
    let note = format!("{books} in reading order{}", by(&names.join(", ")));
    let titles = rows.iter().take(SUMMARY_TITLES).map(|row| row.title.as_str());
    let parts = rows.iter().zip(shown).map(|(row, (position, _))| {
        let url = format!("{SITE}{}", row.link);
        json!({ "@type": "Book", "name": row.title, "position": position, "url": url })
    });
    let writers = authors.iter().map(|(link, name)| {
        json!({ "@type": "Person", "name": name, "url": format!("{SITE}{link}") })
    });
    let data = linked_data(json!({
        "@type": "BookSeries",
        "name": series.name,
        "url": format!("{SITE}{}", pager.link),
        "author": writers.collect::<Vec<_>>(),
        "hasPart": parts.collect::<Vec<_>>(),
    }));
    render(SeriesPage {
        name: series.name,
        by: by(names.first().copied().unwrap_or_default()),
        summary: format!("{note}: {}", titles.collect::<Vec<_>>().join(", ")),
        books,
        note,
        text: shelf.series_text(edition),
        alternates: alternates(&shelf, &format!("/series/{id}"), languages.into_iter()),
        link: pager.link,
        data,
        authors,
        rows,
        previous: pager.previous,
        next: pager.next,
    })
}

fn series_authors<'a>(
    shelf: &'a Shelf,
    volumes: &[(u32, u32)],
) -> Vec<(String, &'a str)> {
    let mut seen = HashSet::new();
    let authors = volumes.iter().filter_map(|&(_, number)| {
        let (edition, card) = shelf.card(number);
        let credits = shelf.credits(edition, &card);
        let (author, name) =
            credits.first().and_then(|(author, name)| Some(((*author)?, *name)))?;
        let code = shelf.books.code(edition.language);
        let link = format!("/a/{}/{code}", shelf.author_number(author));
        seen.insert(author).then_some((link, name))
    });
    authors.take(SERIES_AUTHORS).collect()
}
