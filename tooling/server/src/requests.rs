use crate::shelf::Shelf;
use bookinfo::offline::facts::Fact;
use serde::Serialize;
use std::{collections::BTreeMap, fs, io, path::Path};

/// A text for `tooling/translate.py`.
#[derive(Serialize)]
struct Request<'a> {
    work: u32,
    title: &'a str,
    source_title: &'a str,
    authors: Vec<&'a str>,
    source_language: &'a str,
    text: &'a str,
}

type Requests<'a> = BTreeMap<String, Vec<Request<'a>>>;

/// Writes the researched descriptions and bios that a page still lacks in its language to
/// `requests-<language>.jsonl` and `bios-<language>.jsonl`.
pub fn write_requests(catalogue: &Path, data: &Path, output: &Path) -> io::Result<()> {
    let shelf = Shelf::open(catalogue, data)?;
    let mut requests = Requests::new();
    add_descriptions(&shelf, &mut requests);
    add_bios(&shelf, &mut requests);

    fs::create_dir_all(output)?;
    for file in fs::read_dir(output)?.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let outdated = name.strip_suffix(".jsonl");
        if outdated.is_some_and(|name| !requests.contains_key(name)) {
            fs::remove_file(file.path())?;
        }
    }
    for (name, requests) in requests {
        let lines = requests.iter().map(|request| {
            serde_json::to_string(request).expect("request is valid JSON") + "\n"
        });
        let partial = output.join(format!("{name}.partial"));
        fs::write(&partial, lines.collect::<String>())?;
        fs::rename(&partial, output.join(format!("{name}.jsonl")))?;
    }
    Ok(())
}

fn in_catalogue_language(shelf: &Shelf, fact: &&Fact) -> bool {
    shelf.books.language(&fact.language).is_some()
}

fn add_descriptions<'a>(shelf: &'a Shelf, requests: &mut Requests<'a>) {
    for (id, about) in shelf.facts.works() {
        let Some(group) = shelf.books.group(id) else { continue };
        let mut summaries = about.all("summary");
        let Some(source) = summaries.find(|fact| in_catalogue_language(shelf, fact))
        else {
            continue;
        };
        for &number in shelf.books.members(group) {
            let (edition, card) = shelf.card(number);
            let code = shelf.books.code(edition.language);
            let details = shelf.books.details(number);
            if !shelf.description(edition, &details).0.is_empty() {
                continue;
            }
            let language = shelf.books.language(&source.language);
            let original =
                language.and_then(|language| shelf.books.member(group, language));
            let original =
                original.map_or(card.title, |number| shelf.card(number).1.title);
            let authors = shelf.authors(&card).into_iter().map(|(_, name)| name);
            requests.entry(format!("requests-{code}")).or_default().push(Request {
                work: edition.work,
                title: card.title,
                source_title: original,
                authors: authors.collect(),
                source_language: &source.language,
                text: &source.value,
            });
        }
    }
}

fn add_bios<'a>(shelf: &'a Shelf, requests: &mut Requests<'a>) {
    for (number, about) in shelf.facts.authors() {
        let Some(index) = shelf.books.author_of_number(number) else { continue };
        let mut bios = about.all("bio").filter(|fact| in_catalogue_language(shelf, fact));
        let Some(source) = bios.next() else { continue };
        let person = shelf.books.person(index);
        for language in shelf.books.author_languages(index) {
            let code = shelf.books.code(language);
            let (bio, is_translated) = shelf.bio(number, &person, code);
            let is_native = person.bio_language.is_empty() || person.bio_language == code;
            let is_covered = is_translated || !bio.is_empty() && is_native;
            if is_covered || about.text_in("bio", code).is_some() {
                continue;
            }
            let name = shelf.books.author_name(index, Some(language));
            requests.entry(format!("bios-{code}")).or_default().push(Request {
                work: number,
                title: name,
                source_title: name,
                authors: vec![name],
                source_language: &source.language,
                text: &source.value,
            });
        }
    }
}
