use super::*;

pub async fn author(
    State(app): Shared,
    Path(segments): Path<Vec<String>>,
    Query(params): Query<Params>,
) -> Response {
    let Some((number, code)) = id_and_code(segments) else { return not_found() };
    let page = params.p.min(MAX_PAGE);
    let (lab, live) = (app.lab(), app.translated());
    let found = blocking(&app, move |library| {
        let wanted = match code.as_deref().map(|code| library.language(code)) {
            Some(None) => return not_found(),
            found => found.flatten(),
        };
        let bare = code.is_none();
        let suffix = code.map(|code| format!("/{code}")).unwrap_or_default();
        if library.author_of(number) != number {
            return moved(format!("/a/{}{suffix}", library.author_of(number)));
        }
        let languages = library.author_languages(number);
        let Some(&first) = languages.first() else { return not_found() };
        let code_of = |language: usize| library.catalogues[language].language.as_str();
        let language = wanted.unwrap_or(first);
        if !languages.contains(&language) {
            return moved(format!("/a/{number}/{}", code_of(first)));
        }
        let page_code = code_of(language);
        let base = format!("/a/{number}/{page_code}");
        if bare {
            return moved(base);
        }
        let Some(author) = library.author(number, Some(language)) else {
            return not_found();
        };
        let total = author.works.len();
        let mut works = author.works.clone();
        works.sort_by_key(|&member| {
            match library.facts(member).map(|facts| facts.year) {
                Some(0) | None => u32::MAX,
                Some(year) => year,
            }
        });
        let codes = languages.iter().map(|&language| code_of(language));
        let alternates = alternates(&format!("/a/{number}"), codes);
        let series = author_series(library, &author.works, page_code);
        let Some(pager) = pager(&base, page, total) else { return moved(base) };
        let mut identifiers = author.person.identifiers;
        if photo_path(number, PHOTO).is_some() {
            identifiers.insert(0, format!("ol:OL{number}A"));
        }
        let dates = match (author.born, author.person.died) {
            (0, 0) => String::new(),
            (born, 0) => format!("Born {born}"),
            (0, died) => format!("Died {died}"),
            (born, died) => format!("{born}–{died}"),
        };
        let facts = lab.author(number);
        let stored = library.bio(number, &author.person.bio, page_code, &live);
        let native = lab::text_in(facts, "bio", page_code);
        let (bio, translated) = chosen_bio(stored, native, page_code);
        let bio = bio.replace("**", "");
        let pseudonyms = lab::values(facts, "pseudonym");
        let names = lab::aliases(&author.name, &author.person.names, &pseudonyms);
        let names = names.join(" · ");
        let links = all_links(&identifiers, facts);
        let same_as: Vec<&str> = links.iter().map(|link| link.url.as_str()).collect();
        let mut data = json!({
            "@type": "Person",
            "name": author.name,
            "url": format!("https://shlf.bid{base}"),
            "alternateName": author.person.names,
            "description": bio,
            "image": photo_path(number, PHOTO).map(|path| format!("https://shlf.bid{path}")),
            "sameAs": same_as,
        });
        extend(&mut data, person_lab_data(facts));
        let data = linked_data(data);
        render(AuthorPage {
            books: books(total),
            alternates,
            series,
            link: pager.link,
            data,
            name: author.name,
            dates,
            names,
            bio,
            translated,
            details: author_details(library, facts),
            missing: missing_works(facts),
            awards: author_awards(facts),
            others: author_others(library, number, facts, page_code),
            photo: photo_path(number, PHOTO).unwrap_or_default(),
            links,
            rows: rows_in(library, &lab, &live, &works[pager.shown], page_code),
            previous: pager.previous,
            next: pager.next,
        })
    });
    respond(found.await)
}

pub fn pretty_date(value: &str) -> String {
    const MONTHS: &str = "January February March April May June July August September \
        October November December";
    if let Some(rest) = value.strip_prefix('-') {
        let year = rest.split('-').next().unwrap_or(rest).trim_start_matches('0');
        return format!("{year} BC");
    }
    let parts: Vec<&str> = value.split('-').collect();
    let [year, month, day] = parts.as_slice() else { return value.to_string() };
    let month: usize = month.parse().unwrap_or(0);
    let day: u32 = day.parse().unwrap_or(0);
    match MONTHS.split_whitespace().nth(month.wrapping_sub(1)) {
        Some(name) if day > 0 => format!("{day} {name} {year}"),
        _ => value.to_string(),
    }
}

pub(crate) fn chosen_bio(
    stored: Description,
    native: Option<String>,
    code: &str,
) -> (String, bool) {
    match native {
        Some(text) if stored.text.is_empty() || code != "en" => (text, false),
        _ => (stored.text, stored.translated),
    }
}

fn author_link(library: &Library, name: &str) -> String {
    let hits = library.search(name, 5);
    let authors = hits.iter().flat_map(|hit| &hit.books).flat_map(|book| &book.authors);
    let found = authors.into_iter().find(|author| author.name.eq_ignore_ascii_case(name));
    let Some(author) = found else { return String::new() };
    let number = library.author_of(author.number);
    let Some(&language) = library.author_languages(number).first() else {
        return String::new();
    };
    format!("/a/{number}/{}", library.catalogues[language].language)
}

fn plain(label: &'static str, texts: Vec<String>) -> Option<Detail> {
    let items = texts.into_iter().filter(|text| !text.is_empty());
    let items: Vec<Item> = items.map(|text| Item { text, link: String::new() }).collect();
    (!items.is_empty()).then_some(Detail { label, items })
}

fn life(facts: &[Fact], date: &str, place: &str) -> Vec<String> {
    let date = lab::first(facts, date).map(|fact| pretty_date(&fact.value));
    let place = lab::first(facts, place).map(|fact| fact.value.clone());
    let joined: Vec<String> = [date, place].into_iter().flatten().collect();
    vec![joined.join(", ")]
}

fn author_details(library: &Library, facts: &[Fact]) -> Vec<Detail> {
    let described = |field: &str| lab::all(facts, field).map(lab::describe).collect();
    let influences = lab::all(facts, "influence").map(|fact| Item {
        text: fact.value.clone(),
        link: author_link(library, &fact.value),
    });
    let influences = influences.collect::<Vec<_>>();
    let influences = (!influences.is_empty())
        .then_some(Detail { label: "Influences", items: influences });
    [
        plain("Born", life(facts, "born", "birthplace")),
        plain("Died", life(facts, "died", "deathplace")),
        plain("Nationality", described("nationality")),
        plain("Writes in", described("writing_language")),
        plain("Movement", described("movement")),
        plain("Occupations", lab::occupations(&lab::values(facts, "occupation"))),
        plain("Education", described("education")),
        influences,
    ]
    .into_iter()
    .flatten()
    .collect()
}

const COMPANIONS: &str =
    "guide|companion|handbook|box set|boxed set|collection|omnibus|coloring|journal";

fn missing_works(facts: &[Fact]) -> Vec<Item> {
    let found = lab::all(facts, "missing_work").filter(|fact| {
        let lower = fact.value.to_lowercase();
        !COMPANIONS.split('|').any(|word| lower.contains(word))
    });
    found
        .map(|fact| Item {
            text: lab::describe(fact),
            link: fact.sources.first().cloned().unwrap_or_default(),
        })
        .collect()
}

type Outcome = (String, Option<i32>);

fn author_awards(facts: &[Fact]) -> Vec<(String, String)> {
    let mut groups: Vec<(String, Vec<Outcome>)> = Vec::new();
    let personal = lab::all(facts, "award").filter(|fact| !fact.value.contains(": "));
    for fact in personal {
        let result = if fact.detail.is_empty() { "won" } else { &fact.detail };
        let entry = (result.to_string(), fact.year);
        match groups.iter_mut().find(|(name, _)| *name == fact.value) {
            Some((_, entries)) => entries.push(entry),
            None => groups.push((fact.value.clone(), vec![entry])),
        }
    }
    groups.into_iter().map(|(name, entries)| (name, award_summary(entries))).collect()
}

fn award_summary(mut entries: Vec<Outcome>) -> String {
    entries.sort_by_key(|(result, year)| (result != "won", result.clone(), *year));
    let mut parts: Vec<String> = Vec::new();
    for (result, year) in &entries {
        let year = year.map(|year| year.to_string()).unwrap_or_default();
        let joined = parts.last_mut().filter(|part| part.starts_with(result.as_str()));
        match joined {
            Some(part) if !year.is_empty() => part.push_str(&format!(", {year}")),
            Some(_) => {}
            None => parts.push(format!("{result} {year}").trim().to_string()),
        }
    }
    parts.join("; ")
}

fn author_others(
    library: &Library,
    number: u32,
    facts: &[Fact],
    code: &str,
) -> Vec<Other> {
    let languages = library.author_languages(number);
    let pages: Vec<&str> = languages
        .iter()
        .map(|&language| library.catalogues[language].language.as_str())
        .collect();
    let bios = lab::all(facts, "bio").filter(|fact| fact.language != code);
    bios.map(|fact| Other {
        code: fact.language.clone(),
        language: language_name(&fact.language),
        link: match pages.contains(&fact.language.as_str()) {
            true => format!("/a/{number}/{}", fact.language),
            false => String::new(),
        },
        title: String::new(),
        text: fact.value.clone(),
    })
    .collect()
}

fn person_lab_data(facts: &[Fact]) -> Value {
    let place = |field: &str| {
        let found = lab::first(facts, field);
        found.map(|fact| json!({"@type": "Place", "name": fact.value}))
    };
    let mut names = lab::values(facts, "pseudonym");
    names.extend(lab::values(facts, "legal_name"));
    json!({
        "alternateName": names,
        "birthDate": lab::first(facts, "born").map(|fact| fact.value.clone()),
        "deathDate": lab::first(facts, "died").map(|fact| fact.value.clone()),
        "birthPlace": place("birthplace"),
        "deathPlace": place("deathplace"),
        "nationality": names_of(facts, "nationality", "Country"),
        "award": author_awards(facts)
            .into_iter()
            .map(|(name, summary)| format!("{name} ({summary})"))
            .collect::<Vec<_>>(),
        "jobTitle": lab::occupations(&lab::values(facts, "occupation")),
        "hasOccupation": lab::occupations(&lab::values(facts, "occupation"))
            .iter()
            .map(|name| json!({"@type": "Occupation", "name": name}))
            .collect::<Vec<_>>(),
        "alumniOf": names_of(facts, "education", "EducationalOrganization"),
    })
}
