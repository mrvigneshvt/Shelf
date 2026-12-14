use super::*;
use crate::{
    covers,
    edits::{ROLES, WORK},
    lists::added_number,
    shelf::{Printing, now},
};
use bookinfo::offline::{
    books::{Card, Details, Edition},
    facts::{TAG_FIELDS, WORK_FIELDS, slug},
    library::Found,
    stores::{Offer, offers},
};
use std::collections::HashMap;

const SHELF_BOOKS: usize = 12;
const SIMILAR_BOOKS: usize = 8;
const LINKED_WORKS: usize = 500;
const SUMMARY_TAGS: usize = 3;
/// Facts that have a place of their own on the page.
const PLACED: [&str; 10] = [
    "summary",
    "original_title",
    "title_translation",
    "translator",
    "illustrator",
    "word_count",
    "tag",
    "theme",
    "tone",
    "link",
];

struct Shown<'a> {
    link: String,
    name: &'a str,
    total: usize,
    rows: Vec<Row<'a>>,
}

#[derive(Template)]
#[template(path = "book.html")]
struct BookPage<'a> {
    headline: String,
    summary: String,
    link: String,
    code: &'a str,
    title: &'a str,
    subtitle: &'a str,
    cover: String,
    icon: String,
    authors: Vec<Item>,
    overview: String,
    stats: String,
    links: Vec<Link<'a>>,
    offers: Vec<Offer<'a>>,
    free: String,
    description: &'a str,
    is_translated: bool,
    tags: Vec<String>,
    details: Vec<Detail>,
    facts: Vec<(&'static str, String)>,
    others: Vec<Other<'a>>,
    titled: Vec<Other<'a>>,
    series: Option<Shown<'a>>,
    more: Option<Shown<'a>>,
    rows: Vec<Row<'a>>,
    printings: Vec<Printing>,
    data: String,
    crumbs: String,
}

pub async fn book_or_cover(
    Extension(site): Extension<Arc<Site>>,
    loaded: Loaded,
    Path(path): Path<String>,
) -> Response {
    if let Some((number, code)) = number_and_code(&path) {
        return book(&loaded.0, number, code);
    }
    let parts: Vec<&str> = path.split('/').collect();
    let [number, code, file] = parts[..] else { return not_found() };
    let Ok(number) = number.parse() else { return not_found() };
    covers::book(&site, loaded, (number, code, file)).await
}

fn book(shelf: &Shelf, id: u32, code: Option<&str>) -> Response {
    if let Some(number) = added_number(id) {
        return moved(format!("/n/{number}"));
    }
    if let Some(into) = shelf.changes.merged_into(WORK, id) {
        return moved(format!("/b/{into}"));
    }
    let group = match shelf.find(id) {
        Found::Book(group) => group,
        Found::Moved(to) => {
            let code = code.map(|code| format!("/{code}")).unwrap_or_default();
            return moved(format!("/b/{to}{code}"));
        }
        Found::Missing => return not_found(),
    };
    let Some(code) = code else {
        return page(shelf, shelf.books.shown(group, None));
    };
    let language = shelf.books.language(code);
    match language.and_then(|language| shelf.books.member(group, language)) {
        Some(number) => page(shelf, number),
        None => moved(format!("/b/{id}")),
    }
}

fn page(shelf: &Shelf, number: u32) -> Response {
    let books = &shelf.books;
    let (edition, card) = shelf.card(number);
    let code = books.code(edition.language);
    let about = shelf.facts.work(shelf.id(edition));
    let (details, descriptions) = shelf.details(number);
    let (description, is_translated) = shelf.description(edition, &details);
    let credits = shelf.credits(edition, &card);
    let authors = credits.iter().filter_map(|&(index, name)| Some((index?, name)));
    let authors: Vec<(u32, &str)> = authors.collect();
    let link = shelf.link(edition);

    let mut excluded = vec![edition.group];
    let series = shelf.series_of(edition).map(|series| {
        let groups =
            series.volumes.iter().map(|(_, number)| books.edition(*number).group);
        excluded.extend(groups);
        let shown = series.volumes.iter().take(SHELF_BOOKS);
        let number = edition.series().unwrap_or_default();
        Shown {
            link: shelf.series_link(number, edition.language),
            name: series.name,
            total: series.volumes.len(),
            rows: shown.map(|(_, number)| row(shelf, *number)).collect(),
        }
    });
    let more = authors.first().map(|&(author, name)| {
        let works = shelf.author_editions(author, Some(edition.language)).into_iter();
        let works = works.filter(|&work| !excluded.contains(&books.edition(work).group));
        let works: Vec<u32> = works.take(SHELF_BOOKS).collect();
        let rows = works.iter().map(|&work| row(shelf, work)).collect();
        excluded.extend(works.iter().map(|&work| books.edition(work).group));
        let link = format!("/a/{}/{code}", shelf.author_number(author));
        Shown { link, name, total: works.len(), rows }
    });
    let similar = shelf.similar_editions(number, &excluded, SIMILAR_BOOKS);
    let similar =
        similar.into_iter().filter(|&other| !shelf.is_merged(books.edition(other)));

    let links = external_links(&details.identifiers, about);
    let free = links.iter().find(|link| link.label == "Project Gutenberg");
    let free = free.map(|link| link.url.clone()).unwrap_or_default();
    let label = shelf.series_label(edition).unwrap_or_default();
    let headline = headline(
        &card,
        series.as_ref(),
        &label,
        shelf.first_author(edition, &card),
        &free,
    );
    let year = year(shelf, edition);
    let overview = joined(&[&year, english_name(code), &label], " · ");
    let stats = stats(edition);
    let tags = tags(shelf, number, &card, about);
    let others = others(shelf, number, &card, &details, &descriptions);
    let (others, titled) = others.into_iter().partition(|other| !other.text.is_empty());
    let printings = shelf.printings(shelf.id(edition), &details);
    let lead = match free.is_empty() {
        true => headline.clone(),
        false => format!("Free ebook: {}", headline.trim_end_matches(" · Free ebook")),
    };
    let genres = tags.iter().take(SUMMARY_TAGS).map(String::as_str).collect::<Vec<_>>();
    let known = joined(&[&overview, &genres.join(", "), &stats], " · ");
    let page = BookPage {
        summary: format!("{lead}. {}", joined(&[description, &known], " ")),
        headline,
        code,
        title: card.title,
        subtitle: card.subtitle,
        cover: shelf.cover(edition, COVER).unwrap_or_default(),
        icon: shelf.cover(edition, SMALL_COVER).unwrap_or_default(),
        overview,
        stats,
        links,
        offers: offers(code, &about.prices, now()),
        free,
        description,
        is_translated,
        details: researched(shelf, edition, &authors, about, &details),
        facts: facts(shelf, edition, &card, &details, about),
        others,
        titled,
        series,
        more,
        rows: similar.map(|number| row(shelf, number)).collect(),
        printings,
        authors: credits
            .iter()
            .map(|&(index, name)| Item {
                text: name.to_string(),
                link: index
                    .map(|index| format!("/a/{}/{code}", shelf.author_number(index)))
                    .unwrap_or_default(),
            })
            .collect(),
        tags,
        link,
        data: String::new(),
        crumbs: String::new(),
    };
    let (data, crumbs) = (data(&page, edition, &year, about), crumbs(&page));
    render(BookPage { data, crumbs, ..page })
}

fn headline(
    card: &Card,
    series: Option<&Shown>,
    label: &str,
    author: &str,
    free: &str,
) -> String {
    let is_named = series.is_some_and(|series| card.title.contains(series.name));
    let label = if is_named || label.is_empty() { "" } else { &format!("({label})") };
    let author = if author.is_empty() { "" } else { &format!("by {author}") };
    let free = if free.is_empty() { "" } else { "· Free ebook" };
    joined(&[card.title, label, author, free], " ")
}

fn stats(edition: &Edition) -> String {
    let ratings = counted(edition.ratings as usize, "rating");
    let rating = (edition.ratings >= MIN_RATINGS)
        .then(|| format!("★ {:.1} from {ratings}", edition.rating()));
    let readers =
        (edition.readers > 0).then(|| counted(edition.readers as usize, "reader"));
    let editions =
        (edition.editions > 1).then(|| counted(usize::from(edition.editions), "edition"));
    [rating, readers, editions].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The genres of the edition, then those of other editions, then researched ones.
fn tags(shelf: &Shelf, number: u32, card: &Card, about: &About) -> Vec<String> {
    let books = &shelf.books;
    let edition = books.edition(number);
    let own = &books.languages[usize::from(edition.language)].tags;
    let mut tags: Vec<usize> = card.tags.iter().map(|&tag| usize::from(tag)).collect();
    for &other in books.members(edition.group).iter().filter(|&&other| other != number) {
        let (other, card) = shelf.card(other);
        let theirs = &books.languages[usize::from(other.language)].tags;
        for tag in card.tags.iter().filter_map(|&tag| theirs.get(usize::from(tag))) {
            let known = own.iter().position(|known| known.slug == tag.slug);
            tags.extend(known.filter(|known| !tags.contains(known)));
        }
    }
    let tags = tags.into_iter().filter_map(|tag| own.get(tag));
    let mut labels: Vec<String> = tags.map(|tag| tag.label.clone()).collect();
    for label in TAG_FIELDS.iter().flat_map(|field| about.described(field)) {
        if !labels.iter().any(|known| slug(known) == slug(&label)) {
            labels.push(label);
        }
    }
    labels
}

/// The book in other languages: its editions, and what is known without one.
fn others<'a>(
    shelf: &'a Shelf,
    number: u32,
    card: &Card,
    details: &'a Details,
    descriptions: &HashMap<u32, String>,
) -> Vec<Other<'a>> {
    let edition = shelf.books.edition(number);
    let own = shelf.books.code(edition.language);
    let about = shelf.facts.work(shelf.id(edition));
    let members = shelf.books.members(edition.group).iter();
    let members = members.filter(|&&member| member != number).map(|&member| {
        let (edition, card) = shelf.card(member);
        Other {
            code: shelf.books.code(edition.language),
            link: shelf.link(edition),
            title: card.title.to_string(),
            text: descriptions.get(&member).cloned().unwrap_or_default(),
        }
    });
    let mut others: Vec<Other> = members.collect();
    let summaries = about.all("summary").map(|fact| (&fact.language, &fact.value));
    let written = details.descriptions.iter().map(|(code, text)| (code, text));
    for (code, text) in written.chain(summaries).filter(|(code, _)| *code != own) {
        match others.iter_mut().find(|other| other.code == code) {
            Some(other) if other.text.is_empty() => other.text.clone_from(text),
            Some(_) => {}
            None => others.push(named_only(code, text)),
        }
    }
    let titles = details.titles.iter().map(|(code, _)| code);
    let translated = about.all("title_translation").map(|fact| &fact.detail);
    for code in titles.chain(translated).filter(|code| *code != own) {
        if !others.iter().any(|other| other.code == code) {
            others.push(named_only(code, ""));
        }
    }
    for other in &mut others {
        let mut titles =
            distinct(titles_in(details, about, other.code).chain([other.title.as_str()]));
        if titles.len() > 1 {
            titles.retain(|title| title.to_lowercase() != card.title.to_lowercase());
        }
        other.title = titles.join(" / ");
    }
    others.sort_by_key(|other| shelf.books.language(other.code).unwrap_or(u8::MAX));
    others
}

fn named_only<'a>(code: &'a str, text: &str) -> Other<'a> {
    Other { code, link: String::new(), title: String::new(), text: text.to_string() }
}

fn titles_in<'a>(
    details: &'a Details,
    about: &'a About,
    code: &str,
) -> impl Iterator<Item = &'a str> {
    let known = details.titles.iter().filter(move |(known, _)| known == code);
    let researched =
        about.all("title_translation").filter(move |fact| fact.detail == code);
    known
        .map(|(_, title)| title.as_str())
        .chain(researched.map(|fact| fact.value.as_str()))
}

/// Texts without empty ones and those that differ only in case.
fn distinct<'a>(texts: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut found: Vec<&str> = Vec::new();
    for text in texts.filter(|text| !text.is_empty()) {
        if !found.iter().any(|known| known.to_lowercase() == text.to_lowercase()) {
            found.push(text);
        }
    }
    found
}

fn facts(
    shelf: &Shelf,
    edition: &Edition,
    card: &Card,
    details: &Details,
    about: &About,
) -> Vec<(&'static str, String)> {
    let (id, code) = (shelf.id(edition), shelf.books.code(edition.language));
    let mut titles = distinct(titles_in(details, about, code));
    titles.retain(|title| title.to_lowercase() != card.title.to_lowercase());
    let original = match details.original_title.as_str() {
        "" => about.value("original_title").unwrap_or_default(),
        title => title,
    };
    let is_left =
        |field: &str, name: &str| !shelf.changes.removes(WORK, id, field, "", name);
    let credited = |role: &str, field: &str| -> Vec<String> {
        let credited = details.contributors.iter().filter(|(known, _)| known == role);
        let names = credited.map(|(_, name)| name.clone());
        names.filter(|name| is_left(field, name)).collect()
    };
    let translators = details.translators.iter().cloned();
    let translators = translators.filter(|name| is_left("translator", name));
    let translators = translators.chain(credited("translator", "translator"));
    let translators = completed(translators, about, "translator");
    let illustrators = credited("illustrator", "illustrator").into_iter();
    let illustrators = completed(illustrators, about, "illustrator");
    let original = if original == card.title { "" } else { original };
    let mut facts = vec![
        ("Original title", original.to_string()),
        ("Translated by", translators.join(", ")),
        ("Illustrated by", illustrators.join(", ")),
        ("Also titled", titles.join(" · ")),
        ("Words", about.value("word_count").unwrap_or_default().to_string()),
    ];
    for (role, label) in ROLES {
        let added = shelf.changes.about(WORK, id).filter(|edit| {
            (edit.field.as_str(), edit.detail.as_str()) == ("contributor", role)
        });
        let mut names = credited(role, "contributor");
        names.extend(added.map(|edit| edit.value.clone()));
        facts.push((label, names.join(", ")));
    }
    facts.retain(|(_, value)| !value.is_empty());
    facts
}

/// Names with the researched ones that are missing.
fn completed(
    names: impl Iterator<Item = String>,
    about: &About,
    field: &str,
) -> Vec<String> {
    let researched = about.all(field).map(|fact| (fact.value.clone(), fact.described()));
    let names = names.map(|name| (name.clone(), name));
    let mut found: Vec<String> = Vec::new();
    for (name, described) in names.chain(researched) {
        let name = name.to_lowercase();
        if !found.iter().any(|known| known.to_lowercase().starts_with(&name)) {
            found.push(described);
        }
    }
    found
}

/// The researched facts that have no other place on the page.
fn researched(
    shelf: &Shelf,
    edition: &Edition,
    authors: &[(u32, &str)],
    about: &About,
    details: &Details,
) -> Vec<Detail> {
    let has_series = shelf.series_place(edition).is_some();
    let is_shown = |fact: &&Fact| match fact.field {
        "series" => !has_series,
        "first_published" => fact.value != year(shelf, edition),
        "original_title" => details.original_title.is_empty(),
        _ => true,
    };
    let fields = WORK_FIELDS.iter().filter(|(field, _)| !PLACED.contains(field));
    let mut found: Vec<Detail> = fields
        .map(|&(field, label)| {
            let items = about
                .all(field)
                .filter(is_shown)
                .map(|fact| Item { text: fact.described(), link: String::new() });
            Detail { label, items: items.collect() }
        })
        .collect();
    let related = ["related_work", "comparable_work"];
    if let Some((author, _)) = authors.first()
        && related.iter().any(|field| about.first(field).is_some())
    {
        let links = links_by_title(shelf, *author);
        for (detail, field) in
            [("Related books", related[0]), ("Comparable books", related[1])]
        {
            let detail = found.iter_mut().find(|known| known.label == detail);
            let items = detail.into_iter().flat_map(|detail| &mut detail.items);
            for (item, title) in items.zip(about.values(field)) {
                let link = links.get(&title.to_lowercase());
                item.link = link.map(|edition| shelf.link(edition)).unwrap_or_default();
            }
        }
    }
    found.retain(|detail| !detail.items.is_empty());
    found
}

fn links_by_title(shelf: &Shelf, author: u32) -> HashMap<String, &Edition> {
    let works = shelf.books.author_works(author).iter().take(LINKED_WORKS);
    let members = works.flat_map(|&group| shelf.books.members(group));
    let mut links = HashMap::new();
    for &member in members {
        let (edition, card) = shelf.card(member);
        links.entry(card.title.to_lowercase()).or_insert(edition);
    }
    links
}

fn crumbs(page: &BookPage) -> String {
    let series = page.series.as_ref().map(|series| (series.name, series.link.clone()));
    let trail = [
        Some(("Books", "/".to_string())),
        Some((english_name(page.code), format!("/l/{}", page.code))),
        series,
        Some((page.title, page.link.clone())),
    ];
    let items = trail.into_iter().flatten().zip(1..).map(|((name, link), position)| {
        let item = format!("{SITE}{link}");
        json!({ "@type": "ListItem", "position": position, "name": name, "item": item })
    });
    let items: Vec<Value> = items.collect();
    linked_data(json!({ "@type": "BreadcrumbList", "itemListElement": items }))
}

fn data(page: &BookPage, edition: &Edition, year: &str, about: &About) -> String {
    let authors = page.authors.iter().map(|author| {
        let url = (!author.link.is_empty()).then(|| format!("{SITE}{}", author.link));
        json!({ "@type": "Person", "name": author.text, "url": url })
    });
    let series = page.series.as_ref().map(|series| {
        let url = format!("{SITE}{}", series.link);
        json!({ "@type": "BookSeries", "name": series.name, "url": url })
    });
    let researched = about.first("series").filter(|_| series.is_none());
    let researched_series =
        researched.map(|fact| json!({ "@type": "BookSeries", "name": fact.value }));
    let position = researched.map(|fact| fact.detail.as_str()).unwrap_or_default();
    let rating = (edition.ratings >= MIN_RATINGS).then(|| {
        json!({
            "@type": "AggregateRating",
            "ratingValue": format!("{:.1}", edition.rating()),
            "ratingCount": edition.ratings,
            "bestRating": 5,
        })
    });
    let audience = about.value("audience").map(|audience| {
        let age = match audience {
            "middle-grade" => Some(8),
            "young-adult" => Some(12),
            "adult" => Some(18),
            _ => None,
        };
        json!({ "@type": "PeopleAudience", "audienceType": audience, "suggestedMinAge": age })
    });
    let original = about.value("original_language").filter(|code| *code != page.code);
    let original = original.map(|code| {
        let title = about.value("original_title");
        json!({ "@type": "Book", "inLanguage": code, "name": title })
    });
    let translations = about.all("title_translation").map(
        |fact| json!({ "@type": "Book", "name": fact.value, "inLanguage": fact.detail }),
    );
    let themes = ["theme", "tone"].iter().flat_map(|field| about.described(field));
    let themes = themes.map(|name| json!({ "@type": "Thing", "name": name }));
    let isbns = page.printings.iter().map(|printing| printing.isbn.as_str());
    let image = (!page.cover.is_empty()).then(|| format!("{SITE}{}", page.cover));
    let published = match year {
        "" => about.value("first_published").unwrap_or_default(),
        year => year,
    };
    linked_data(json!({
        "@type": "Book",
        "name": page.title,
        "alternativeHeadline": page.subtitle,
        "url": format!("{SITE}{}", page.link),
        "author": authors.collect::<Vec<_>>(),
        "inLanguage": page.code,
        "datePublished": published,
        "description": page.description,
        "image": image,
        "isbn": isbns.into_iter().find(|isbn| !isbn.is_empty()),
        "isPartOf": series.or(researched_series),
        "position": position,
        "aggregateRating": rating,
        "genre": page.tags,
        "keywords": page.tags.join(", "),
        "sameAs": page.links.iter().map(|link| link.url.as_str()).collect::<Vec<_>>(),
        "translator": named(about, "translator", "Person"),
        "award": about.described("award"),
        "character": named(about, "main_character", "Person"),
        "contentLocation": named(about, "setting_place", "Place"),
        "about": themes.collect::<Vec<_>>(),
        "audience": audience,
        "numberOfPages": about.value("page_count").and_then(|pages| pages.parse::<u32>().ok()),
        "translationOfWork": original,
        "workTranslation": translations.collect::<Vec<_>>(),
    }))
}
