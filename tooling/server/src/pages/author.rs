use super::*;
use crate::{covers, edits::AUTHOR, lists::Place};
use bookinfo::offline::names::aliases;

const SERIES_WORKS: usize = 100;
const COMPANIONS: [&str; 10] = [
    "guide",
    "companion",
    "handbook",
    "box set",
    "boxed set",
    "collection",
    "omnibus",
    "coloring",
    "journal",
    "workbook",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Template)]
#[template(path = "author.html")]
struct AuthorPage<'a> {
    name: &'a str,
    books: String,
    dates: String,
    names: String,
    photo: String,
    bio: String,
    is_translated: bool,
    others: Vec<Other<'a>>,
    details: Vec<Detail>,
    links: Vec<Link<'a>>,
    awards: Vec<(&'a str, String)>,
    missing: Vec<Item>,
    series: Vec<(String, &'a str, usize)>,
    alternates: Vec<(String, String)>,
    link: String,
    data: String,
    rows: Vec<Row<'a>>,
    added: Vec<Row<'a>>,
    previous: Option<String>,
    next: Option<String>,
}

pub async fn author_or_photo(
    Extension(site): Extension<Arc<Site>>,
    loaded: Loaded,
    Path(path): Path<String>,
    Query(parameters): Query<Parameters>,
) -> Response {
    match number_and_code(&path) {
        Some((number, Some(file))) if file.ends_with(".avif") => {
            covers::author(&site, loaded, number, file).await
        }
        Some((number, code)) => {
            author(&loaded.0, number, code, parameters.p.min(MAX_PAGE))
        }
        None => not_found(),
    }
}

fn author(shelf: &Shelf, number: u32, code: Option<&str>, page: usize) -> Response {
    let books = &shelf.books;
    let into = shelf.changes.merged_into(AUTHOR, number);
    if let Some(into) = into.filter(|&into| books.author_of_number(into).is_some()) {
        return moved(format!("/a/{into}"));
    }
    let Some(index) = books.author_of_number(number) else { return not_found() };
    let wanted = code.map(|code| books.language(code));
    if wanted == Some(None) {
        return not_found();
    }
    let author = books.author(index);
    let languages: Vec<u8> = books.author_languages(index).collect();
    let language = wanted.flatten().filter(|language| languages.contains(language));
    let language = language.unwrap_or(languages[0]);
    let own_code = books.code(language);
    let base = format!("/a/{}/{own_code}", author.number);
    if author.number != number || code != Some(own_code) {
        return moved(base);
    }
    let mut shown = shelf.author_editions(index, Some(language));
    let count = shown.len();
    let Some(pager) = Pager::new(&base, page, count) else { return moved(base) };

    let series = author_series(shelf, &shown, language);
    shown.sort_by_key(|&number| {
        let edition = books.edition(number);
        (shelf.year(edition).wrapping_sub(1), edition.language != language)
    });
    let rows = shown[pager.shown.clone()].iter().map(|&number| {
        let mut row = row(shelf, number);
        if let Some((title, is_machine)) = shelf.translated_title(number, own_code) {
            row.subtitle = std::mem::replace(&mut row.title, title);
            row.detail += if is_machine { " · translated title" } else { "" };
        }
        row
    });

    let added = shelf.author_places(index, Some(language)).into_iter();
    let added = added.filter_map(|place| match place {
        Place::Added(number) if page == 0 => Some(super::new::row(shelf, number)),
        _ => None,
    });
    let about = shelf.facts.author(number);
    let name = shelf.author_name(index, Some(language));
    let person = books.person(index);
    let (bio, is_translated) = shelf.shown_bio(number, &person, own_code);
    let photo = shelf.photo(number, PHOTO);
    let mut identifiers = person.identifiers;
    if photo.is_some() {
        identifiers.insert(0, format!("ol:OL{number}A"));
    }
    let links = external_links(&identifiers, about);
    let awards = awards(about);
    let others = about.all("bio").filter(|fact| fact.language != own_code).map(|fact| {
        let known = books.language(&fact.language);
        let has_page = known.is_some_and(|language| languages.contains(&language));
        Other {
            code: &fact.language,
            link: match has_page {
                true => format!("/a/{number}/{}", fact.language),
                false => String::new(),
            },
            title: String::new(),
            text: fact.value.clone(),
        }
    });
    let mut other_names: Vec<&str> = person.names.iter().map(String::as_str).collect();
    other_names.extend(about.values("pseudonym"));
    other_names.extend(about.values("legal_name"));
    let data = json!({
        "@type": "Person",
        "name": name,
        "url": format!("{SITE}{base}"),
        "alternateName": other_names,
        "description": bio,
        "image": photo.as_ref().map(|photo| format!("{SITE}{photo}")),
        "sameAs": links.iter().map(|link| link.url.as_str()).collect::<Vec<_>>(),
        "birthDate": about.value("born"),
        "deathDate": about.value("died"),
        "birthPlace": place(about, "birthplace"),
        "deathPlace": place(about, "deathplace"),
        "nationality": named(about, "nationality", "Country"),
        "award": awards.iter().map(|(name, summary)| format!("{name} ({summary})"))
            .collect::<Vec<_>>(),
        "jobTitle": about.occupations(),
        "hasOccupation": about.occupations().iter()
            .map(|name| json!({ "@type": "Occupation", "name": name }))
            .collect::<Vec<_>>(),
        "alumniOf": named(about, "education", "EducationalOrganization"),
    });
    render(AuthorPage {
        name,
        books: counted(count, "book"),
        dates: match (author.born, author.died) {
            (0, 0) => String::new(),
            (born, 0) => format!("Born {born}"),
            (0, died) => format!("Died {died}"),
            (born, died) => format!("{born}–{died}"),
        },
        names: aliases(name, &person.names, &about.values("pseudonym")).join(" · "),
        photo: photo.unwrap_or_default(),
        bio,
        is_translated,
        others: others.collect(),
        details: details(shelf, about),
        links,
        missing: missing(about),
        series,
        alternates: alternates(shelf, &format!("/a/{number}"), languages.iter().copied()),
        link: pager.link,
        data: linked_data(data),
        rows: rows.collect(),
        added: added.collect(),
        previous: pager.previous,
        next: pager.next,
        awards,
    })
}

/// The series among the most read books as link, name and number of books.
fn author_series<'a>(
    shelf: &'a Shelf,
    works: &[u32],
    language: u8,
) -> Vec<(String, &'a str, usize)> {
    let mut found: Vec<(String, &str, usize)> = Vec::new();
    for &number in works.iter().take(SERIES_WORKS) {
        let Some(series) = shelf.books.edition(number).series() else { continue };
        let name = shelf.books.series_name(series);
        let link = shelf.series_link(series, language);
        let is_known = |(known, other, _): &(String, &str, usize)| {
            *other == name || !link.is_empty() && *known == link
        };
        if !found.iter().any(is_known) {
            found.push((link, name, shelf.books.volumes(series).len()));
        }
    }
    found
}

fn place(about: &About, field: &str) -> Option<Value> {
    about.value(field).map(|name| json!({ "@type": "Place", "name": name }))
}

fn details(shelf: &Shelf, about: &About) -> Vec<Detail> {
    let life = |date: &str, place: &str| {
        let date = about.value(date).map(date_text).unwrap_or_default();
        vec![joined(&[&date, about.value(place).unwrap_or_default()], ", ")]
    };
    let texts = [
        ("Born", life("born", "birthplace")),
        ("Died", life("died", "deathplace")),
        ("Nationality", about.described("nationality")),
        ("Writes in", about.described("writing_language")),
        ("Movement", about.described("movement")),
        ("Occupations", about.occupations()),
        ("Education", about.described("education")),
    ];
    let texts = texts.into_iter().map(|(label, texts)| {
        let texts = texts.into_iter().filter(|text| !text.is_empty());
        let items = texts.map(|text| Item { text, link: String::new() });
        Detail { label, items: items.collect() }
    });
    let influences = about.values("influence").into_iter().map(|name| Item {
        text: name.to_string(),
        link: author_link(shelf, name).unwrap_or_default(),
    });
    let influences = Detail { label: "Influences", items: influences.collect() };
    texts.chain([influences]).filter(|detail| !detail.items.is_empty()).collect()
}

fn author_link(shelf: &Shelf, name: &str) -> Option<String> {
    let index = shelf.books.author_of_name(name)?;
    let language = shelf.books.author_languages(index).next()?;
    let code = shelf.books.code(language);
    Some(format!("/a/{}/{code}", shelf.author_number(index)))
}

fn date_text(date: &str) -> String {
    if let Some(year) = date.strip_prefix('-') {
        let year = year.split('-').next().unwrap_or_default();
        return format!("{} BC", year.trim_start_matches('0'));
    }
    let parts: Vec<&str> = date.split('-').collect();
    let [year, month, day] = parts[..] else { return date.to_string() };
    let month =
        month.parse::<usize>().ok().and_then(|month| MONTHS.get(month.wrapping_sub(1)));
    match (month, day.parse()) {
        (Some(month), Ok(1_u8..)) => {
            format!("{} {month} {year}", day.trim_start_matches('0'))
        }
        _ => date.to_string(),
    }
}

fn missing(about: &About) -> Vec<Item> {
    let is_companion = |fact: &&Fact| {
        let title = fact.value.to_lowercase();
        COMPANIONS.iter().any(|word| title.contains(word))
    };
    let missing = about.all("missing_work").filter(|fact| !is_companion(fact));
    let items = missing.map(|fact| Item {
        text: fact.described(),
        link: fact.source.clone().unwrap_or_default(),
    });
    items.collect()
}

/// The awards of the author, not of single books, each with a summary like
/// `won 1966, 1970; nominated 1980`.
fn awards(about: &About) -> Vec<(&str, String)> {
    type Results<'a> = Vec<(&'a str, Option<i32>)>;
    let mut groups: Vec<(&str, Results)> = Vec::new();
    for fact in about.all("award").filter(|fact| !fact.value.contains(": ")) {
        let result = if fact.detail.is_empty() { "won" } else { &fact.detail };
        match groups.iter_mut().find(|(name, _)| *name == fact.value) {
            Some((_, results)) => results.push((result, fact.year)),
            None => groups.push((&fact.value, vec![(result, fact.year)])),
        }
    }
    let groups = groups.into_iter().map(|(name, mut results)| {
        results.sort_by_key(|&(result, year)| (result != "won", result, year));
        let same = results.chunk_by(|(left, _), (right, _)| left == right);
        let summaries = same.map(|same| {
            let years =
                same.iter().filter_map(|(_, year)| year.map(|year| year.to_string()));
            let years = years.collect::<Vec<_>>().join(", ");
            format!("{} {years}", same[0].0).trim().to_string()
        });
        (name, summaries.collect::<Vec<_>>().join("; "))
    });
    groups.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_written_out() {
        assert_eq!(date_text("1965-07-31"), "31 July 1965");
        assert_eq!(date_text("1965-07-01"), "1 July 1965");
        assert_eq!(date_text("-0428-01-01"), "428 BC");
        for unclear in ["1965", "1965-07", "1965-00-00"] {
            assert_eq!(date_text(unclear), unclear);
        }
    }
}
