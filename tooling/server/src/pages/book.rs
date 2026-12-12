use super::*;

pub async fn book(State(app): Shared, Path(segments): Path<Vec<String>>) -> Response {
    let Some((id, code)) = id_and_code(segments) else { return not_found() };
    let (lab, live) = (app.lab(), app.translated());
    let page = blocking(&app, move |library| {
        let member = match resolve(library, "/b", id, code.as_deref()) {
            Ok(member) => member,
            Err(target) => return target.map_or_else(not_found, moved),
        };
        let buy = crate::stores::for_book(library, member, lab.prices(id));
        let page = book_view(library, id, member, lab.work(id), &live, buy);
        page.map_or_else(not_found, render)
    });
    respond(page.await)
}

fn others(
    library: &Library,
    id: u32,
    member: Member,
    extras: &Extras,
    facts: &[Fact],
    page_title: &str,
) -> Vec<Other> {
    let members = library.members(id);
    let other_members = members.iter().filter(|&&other| other != member);
    let mut others: Vec<Other> = other_members
        .filter_map(|&other| {
            let book = library.book(other)?;
            let code = library.code(other);
            Some(Other {
                code: code.to_string(),
                language: language_name(code),
                link: format!("/b/{id}/{code}"),
                title: book.title,
                text: library
                    .description(other)
                    .map(|found| found.text)
                    .unwrap_or_default(),
            })
        })
        .collect();
    let covered: Vec<&str> = members.iter().map(|&member| library.code(member)).collect();
    let descriptions =
        extras.descriptions.iter().filter(|(code, _)| !covered.contains(&&**code));
    others.extend(descriptions.map(|(code, text)| row(code, text)));
    let own = library.code(member);
    for fact in lab::all(facts, "summary").filter(|fact| fact.language != own) {
        match others.iter_mut().find(|other| other.code == fact.language) {
            Some(other) if other.text.is_empty() => other.text = fact.value.clone(),
            Some(_) => {}
            None => others.push(row(&fact.language, &fact.value)),
        }
    }
    let labelled = extras.titles.iter().map(|(code, _)| code.as_str());
    let translated =
        lab::all(facts, "title_translation").map(|fact| fact.detail.as_str());
    for code in labelled.chain(translated).filter(|&code| code != own) {
        if !others.iter().any(|other| other.code == code) {
            others.push(row(code, ""));
        }
    }
    for other in &mut others {
        let titles = other_titles(extras, facts, &other.code);
        other.title = joined_titles(&titles, &other.title, page_title);
    }
    others.sort_by_key(|other| language_order(&other.code));
    others
}

fn row(code: &str, text: &str) -> Other {
    Other {
        code: code.to_string(),
        language: language_name(code),
        link: String::new(),
        title: String::new(),
        text: text.to_string(),
    }
}

fn language_order(code: &str) -> usize {
    builder::LANGUAGES.iter().position(|known| *known == code).unwrap_or(usize::MAX)
}

fn other_titles(extras: &Extras, facts: &[Fact], code: &str) -> Vec<String> {
    let labels = extras.titles.iter().filter(|(known, _)| known == code);
    let mut titles: Vec<String> = labels.map(|(_, title)| title.clone()).collect();
    let translated =
        lab::all(facts, "title_translation").filter(|fact| fact.detail == code);
    titles.extend(translated.map(|fact| fact.value.clone()));
    titles
}

fn distinct<'a>(titles: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut unique: Vec<&str> = Vec::new();
    for title in titles.filter(|title| !title.is_empty()) {
        if !unique.iter().any(|seen| seen.to_lowercase() == title.to_lowercase()) {
            unique.push(title);
        }
    }
    unique
}

fn joined_titles(titles: &[String], catalogue: &str, page_title: &str) -> String {
    let all = titles.iter().map(String::as_str).chain([catalogue]);
    let mut unique = distinct(all);
    if unique.len() > 1 {
        unique.retain(|title| title.to_lowercase() != page_title.to_lowercase());
    }
    unique.join(" / ")
}

fn merged(mut names: Vec<String>, facts: &[Fact], field: &str) -> Vec<String> {
    for fact in lab::all(facts, field) {
        let lower = fact.value.to_lowercase();
        if !names.iter().any(|known| known.to_lowercase().starts_with(&lower)) {
            names.push(lab::describe(fact));
        }
    }
    names
}

fn facts(
    book: &Book,
    extras: &Extras,
    lab_facts: &[Fact],
    code: &str,
) -> Vec<(&'static str, String)> {
    let own_titles = other_titles(extras, lab_facts, code);
    let page_title = book.title.to_lowercase();
    let titles = distinct(own_titles.iter().map(String::as_str));
    let titles: Vec<&str> =
        titles.into_iter().filter(|title| title.to_lowercase() != page_title).collect();
    let lab_original = lab::first(lab_facts, "original_title").map(|fact| &fact.value);
    let original = Some(&extras.original_title).filter(|title| !title.is_empty());
    let original = original.or(lab_original).filter(|title| **title != book.title);
    let words = lab::first(lab_facts, "word_count").map(|fact| fact.value.clone());
    let mut translators = extras.translators.clone();
    let credited = |wanted: &str| {
        let named = extras.contributors.iter().filter(|(role, _)| role == wanted);
        named.map(|(_, name)| name.clone()).collect::<Vec<_>>()
    };
    for name in credited("translator") {
        if !translators.iter().any(|known| known.starts_with(&name)) {
            translators.push(name);
        }
    }
    let translators = merged(translators, lab_facts, "translator");
    let illustrators = merged(credited("illustrator"), lab_facts, "illustrator");
    let facts = [
        ("Original title", original.cloned().unwrap_or_default()),
        ("Translated by", translators.join(", ")),
        ("Illustrated by", illustrators.join(", ")),
        ("Edited by", credited("editor").join(", ")),
        ("Narrated by", credited("narrator").join(", ")),
        ("Also titled", titles.join(" · ")),
        ("Words", words.unwrap_or_default()),
    ];
    facts.into_iter().filter(|(_, value)| !value.is_empty()).collect()
}

fn tags(
    library: &Library,
    id: u32,
    member: Member,
    book: &Book,
    chips: &[String],
) -> Vec<String> {
    let mut found = library.tags(member, book);
    for other in library.members(id).into_iter().filter(|&other| other != member) {
        let Some(theirs) = library.book(other) else { continue };
        for (slug, _) in library.tags(other, &theirs) {
            let known = found.iter().any(|(seen, _)| *seen == slug);
            let label = library.tag_label(member, &slug).filter(|_| !known);
            found.extend(label.map(|label| (slug, label)));
        }
    }
    let mut labels: Vec<String> = found.into_iter().map(|(_, label)| label).collect();
    for chip in chips {
        let same = |label: &String| lab::slugged(label) == lab::slugged(chip);
        if !labels.iter().any(same) {
            labels.push(chip.clone());
        }
    }
    labels
}

fn catalogue_link(library: &Library, title: &str, author: u32) -> String {
    let hits = library.search(title, 5);
    let found =
        hits.iter().filter_map(|hit| hit_member(library, hit)).find(|(_, book)| {
            book.title.eq_ignore_ascii_case(title)
                && book.authors.iter().any(|a| library.author_of(a.number) == author)
        });
    found.map(|(member, _)| book_link(library, member)).unwrap_or_default()
}

fn book_lab(
    library: &Library,
    facts: &[Fact],
    known: &[&str],
    year: u16,
    author: Option<u32>,
) -> View {
    let same_year = |fact: &&Fact| {
        fact.field == "first_published" && fact.year == Some(i32::from(year))
    };
    let shown: Vec<&Fact> = facts
        .iter()
        .filter(|fact| !known.contains(&fact.field) && !SECONDARY.contains(&fact.field))
        .filter(|fact| !same_year(fact))
        .collect();
    lab::view(&shown, &WORK_FIELDS, |fact| {
        let linkable = ["related_work", "comparable_work"].contains(&fact.field);
        match author.filter(|_| linkable) {
            Some(author) => catalogue_link(library, &fact.value, author),
            None => String::new(),
        }
    })
}

fn joined(parts: &[&str], separator: &str) -> String {
    let filled: Vec<&str> =
        parts.iter().copied().filter(|part| !part.is_empty()).collect();
    filled.join(separator)
}

fn summary(page: &BookPage) -> String {
    let lead = match page.free.is_empty() {
        true => page.headline.clone(),
        false => {
            format!("Free ebook: {}", page.headline.trim_end_matches(" · Free ebook"))
        }
    };
    let genres: Vec<&str> =
        page.tags.iter().take(SUMMARY_TAGS).map(String::as_str).collect();
    let known = joined(&[&page.overview, &genres.join(", "), &page.stats], " · ");
    format!("{lead}. {}", joined(&[&page.description, &known], " "))
}

fn book_view(
    library: &Library,
    id: u32,
    member: Member,
    lab_facts: &[Fact],
    live: &Translated,
    buy: Vec<crate::stores::Buy>,
) -> Option<BookPage> {
    let book = library.book(member)?;
    let code = library.code(member);
    let extras = library.work_extras(id, member);
    let own = extras.descriptions.iter().find(|(language, _)| language == code);
    let (description_text, translated) = match library.description(member) {
        Some(found) => (found.text, found.translated),
        None => (own.map(|(_, text)| text.clone()).unwrap_or_default(), false),
    };
    let mut known = Vec::new();
    if !description_text.is_empty() {
        known.push("summary");
    }
    let missing = description_text.is_empty();
    let native = lab::text_in(lab_facts, "summary", code).filter(|_| missing);
    let machine = live.text("translations", code, member.work);
    let machine = machine.filter(|_| missing && native.is_none()).map(str::to_string);
    let translated = translated || machine.is_some();
    let description = native.or(machine).unwrap_or(description_text);
    let series = library.series(member);
    if series.is_some() {
        known.push("series");
    }
    if !extras.original_title.is_empty() {
        known.push("original_title");
    }
    let mut shown: Vec<u32> = vec![id];
    let series_name = series.as_ref().map(|series| match series.position {
        0 => series.name.clone(),
        position => format!("{} #{position}", series.name),
    });
    let series = series.map(|series| {
        shown.extend(series.members.iter().map(|member| library.unified_of(member.work)));
        Shelf {
            link: series_link(library, &series, Some(code)),
            total: series.members.len(),
            rows: rows(library, &series.members[..series.members.len().min(SHELF_BOOKS)]),
            name: series.name,
        }
    });
    let first = book.authors.first().and_then(|author| {
        let found = library.author(author.number, Some(member.language))?;
        let works = found.works.into_iter().map(|work| library.unified_of(work.work));
        let works = works.filter(|id| !shown.contains(id));
        let works = works.filter_map(|id| library.display(id, Some(member.language)));
        Some(((found.number, author.name.clone()), works.take(SHELF_BOOKS).collect()))
    });
    let (author, author_works) = first.unzip();
    let author_works: Vec<Member> = author_works.unwrap_or_default();
    shown.extend(author_works.iter().map(|member| library.unified_of(member.work)));
    let similar = library.similar(member, &shown, SIMILAR_BOOKS);
    let year = (book.year > 0).then(|| book.year.to_string());
    let overview =
        [year.clone(), Some(language_name(code).to_string()), series_name.clone()];
    let editions = extras.editions.iter().map(|edition| EditionRow {
        year: edition.year,
        publisher: edition.publisher.clone(),
        format: format_names(edition.format).collect::<Vec<_>>().join(", "),
        language: edition_language(&edition.language),
        price: edition.price.clone(),
        isbn: edition.isbn.clone(),
    });
    let links = all_links(&extras.identifiers, lab_facts);
    let free = links.iter().find(|link| link.label == "Project Gutenberg");
    let free = free.map(|link| link.url.clone()).unwrap_or_default();
    let author_name = book.authors.first().map(|first| first.name.as_str());
    let mut credited = HashSet::new();
    let authors = book
        .authors
        .iter()
        .map(|credit| (library.author_of(credit.number), credit.name.clone()));
    let authors = authors.filter(|(number, _)| credited.insert(*number)).collect();
    let listed = series_name.filter(|name| {
        let series = name.split(" #").next().unwrap_or(name);
        !book.title.contains(series)
    });
    let headline = [
        Some(book.title.clone()),
        listed.map(|name| format!("({name})")),
        author_name.filter(|name| !name.is_empty()).map(|name| format!("by {name}")),
        (!free.is_empty()).then(|| "· Free ebook".to_string()),
    ];
    let headline = headline.into_iter().flatten().collect::<Vec<_>>().join(" ");
    let others = others(library, id, member, &extras, lab_facts, &book.title);
    let (others, titled) = others.into_iter().partition(|other| !other.text.is_empty());
    let author_id = author.as_ref().map(|(number, _)| *number);
    let view = book_lab(library, lab_facts, &known, book.year as u16, author_id);
    let mut page = BookPage {
        headline,
        summary: String::new(),
        free,
        details: view.details,
        link: book_link(library, member),
        data: String::new(),
        crumbs: String::new(),
        code: code.to_string(),
        cover: cover_path(&book, COVER).unwrap_or_default(),
        icon: cover_path(&book, THUMBNAIL).unwrap_or_default(),
        authors,
        overview: overview.into_iter().flatten().collect::<Vec<_>>().join(" · "),
        stats: stats(library, member),
        links,
        buy,
        tags: tags(library, id, member, &book, &view.chips),
        facts: facts(&book, &extras, lab_facts, code),
        others,
        titled,
        author_rows: rows(library, &author_works),
        rows: rows(library, &similar),
        editions: editions.collect(),
        title: book.title.clone(),
        subtitle: book.subtitle.clone(),
        description,
        translated,
        series,
        author,
    };
    page.data = book_data(library, member, &page, year, lab_facts);
    page.crumbs = breadcrumbs(&page);
    page.summary = summary(&page);
    Some(page)
}
