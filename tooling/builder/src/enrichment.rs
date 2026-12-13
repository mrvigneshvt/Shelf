use crate::catalog;
use crate::dumps::{self, Authors, Book, Titles};
use crate::libraries::{clean, is_open_library, match_key, normalized_name, writer_key};
use crate::tags;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;

const ENTITY: &str = "http://www.wikidata.org/entity/Q";
const GUTENBERG_SEPARATOR: &[u8] = b"</rdf:RDF>";
const SUMMARY_NOTE: &str = "(This is an automatically generated summary.)";
const AUTHORITIES: [&str; 3] = ["gnd", "viaf", "isni"];
const LABEL_LANGUAGES: [(&str, &str); 1] = [("nb", "no")];

#[derive(Clone, Default)]
pub struct WikidataWork {
    pub item: u32,
    pub language: String,
    pub gutenberg: Vec<u32>,
    pub labels: Vec<(String, String)>,
    pub subjects: Vec<String>,
    pub series: Vec<WikidataSeries>,
    pub year: u16,
}

#[derive(Clone, Default)]
pub struct WikidataSeries {
    pub language: String,
    pub name: String,
    pub position: u16,
}

#[derive(Default)]
pub struct Wikidata {
    pub works: HashMap<u32, WikidataWork>,
    pub authors: HashMap<u32, Vec<String>>,
    pub author_labels: HashMap<u32, Vec<(String, String)>>,
    /// Publication years by Open Library author and `title_key`.
    written: HashMap<(u32, String), u16>,
}

#[derive(Clone, Default)]
pub struct GutenbergBook {
    pub id: u32,
    pub title: String,
    pub author: String,
    pub summary: String,
}

#[derive(Default)]
pub struct Enrichment {
    pub wikidata: Wikidata,
    pub gutenberg: HashMap<u32, Vec<GutenbergBook>>,
}

fn item_number(field: &str) -> Option<u32> {
    let inner = field.trim_start_matches('<').trim_end_matches('>');
    inner.strip_prefix(ENTITY)?.parse().ok()
}

fn catalogue_language(tag: &str) -> &str {
    let known = LABEL_LANGUAGES.iter().find(|(label, _)| *label == tag);
    known.map_or(tag, |&(_, language)| language)
}

fn literal(field: &str) -> (&str, &str) {
    let field = field.trim();
    let Some(body) = field.strip_prefix('"') else {
        return (field.trim_matches(['<', '>']), "");
    };
    match body.rsplit_once('"') {
        Some((text, tail)) => (text, catalogue_language(tail.trim_start_matches('@'))),
        None => (body, ""),
    }
}

fn rows(path: &Path, mut each: impl FnMut(u32, &str, &str)) {
    let Ok(file) = std::fs::File::open(path) else {
        eprintln!("{}: missing, skipped", path.display());
        return;
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Some((item, value)) = line.split_once('\t') else {
            continue;
        };
        let Some(item) = item_number(item) else {
            continue;
        };
        let (text, language) = literal(value);
        each(item, &text.replace("\\\"", "\""), language);
    }
}

/// Rows of item, labelled series name and volume number; numbered volumes first.
fn series_rows(path: &Path, items: &mut HashMap<u32, WikidataWork>) {
    let Ok(file) = std::fs::File::open(path) else {
        eprintln!("{}: missing, skipped", path.display());
        return;
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let mut fields = line.split('\t');
        let item = fields.next().and_then(item_number);
        let Some(linked) = item.and_then(|item| items.get_mut(&item)) else {
            continue;
        };
        let (name, language) = literal(fields.next().unwrap_or_default());
        let (number, _) = literal(fields.next().unwrap_or_default());
        let position = number.parse().unwrap_or(0);
        linked.series.push(WikidataSeries {
            language: language.to_string(),
            name: clean(&name.replace("\\\"", "\"")),
            position,
        });
        linked.series.sort_by_key(|series| series.position == 0);
    }
}

/// Years of the works of known authors, which need no link to Open Library of their own.
/// Titles an author used for several works prove nothing.
fn written_years(path: &Path) -> HashMap<(u32, String), u16> {
    let mut found: HashMap<(u32, String), (u32, u16)> = HashMap::new();
    let Ok(file) = std::fs::File::open(path) else {
        eprintln!("{}: missing, skipped", path.display());
        return HashMap::new();
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let mut fields = line.split('\t');
        let item = fields.next().and_then(item_number);
        let (title, _) = literal(fields.next().unwrap_or_default());
        let (author, _) = literal(fields.next().unwrap_or_default());
        let year = dumps::year_of(fields.next().unwrap_or_default());
        let Some((item, author)) = item.zip(open_library_id(author, 'A')) else {
            continue;
        };
        let key = (author, catalog::title_key(&clean(title), &[]));
        if year == 0 || key.1.is_empty() {
            continue;
        }
        let known = found.entry(key).or_insert((item, year));
        known.1 = if known.0 == item { known.1.min(year) } else { 0 };
    }
    let years = found.into_iter().filter(|(_, (_, year))| *year > 0);
    years.map(|(key, (_, year))| (key, year)).collect()
}

fn open_library_id(text: &str, kind: char) -> Option<u32> {
    text.strip_prefix("OL")?.strip_suffix(kind)?.parse().ok()
}

impl Wikidata {
    pub fn load(directory: &Path) -> Wikidata {
        let mut wikidata = Wikidata::default();
        let mut works: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut authors: HashMap<u32, Vec<u32>> = HashMap::new();
        rows(&directory.join("openlibrary.tsv"), |item, text, _| {
            if let Some(work) = open_library_id(text, 'W') {
                works.entry(item).or_default().push(work);
            }
            if let Some(author) = open_library_id(text, 'A') {
                authors.entry(item).or_default().push(author);
            }
        });
        let mut items: HashMap<u32, WikidataWork> = works
            .keys()
            .map(|&item| (item, WikidataWork { item, ..WikidataWork::default() }))
            .collect();
        rows(&directory.join("language.tsv"), |item, text, _| {
            if let Some(linked) = items.get_mut(&item) {
                linked.language = text.to_string();
            }
        });
        rows(&directory.join("gutenberg.tsv"), |item, text, _| {
            let linked = items.get_mut(&item);
            if let Some((linked, number)) = linked.zip(text.parse().ok()) {
                linked.gutenberg.push(number);
            }
        });
        let mut author_labels: HashMap<u32, Vec<(String, String)>> = HashMap::new();
        rows(&directory.join("label.tsv"), |item, text, language| {
            let label = (language.to_string(), clean(text));
            if let Some(linked) = items.get_mut(&item) {
                linked.labels.push(label);
            } else if authors.contains_key(&item) {
                author_labels.entry(item).or_default().push(label);
            }
        });
        rows(&directory.join("subject.tsv"), |item, text, _| {
            if let Some(linked) = items.get_mut(&item) {
                linked.subjects.push(text.to_string());
            }
        });
        rows(&directory.join("published.tsv"), |item, text, _| {
            let year = dumps::year_of(text);
            let linked = items.get_mut(&item).filter(|_| year > 0);
            if let Some(linked) =
                linked.filter(|known| known.year == 0 || year < known.year)
            {
                linked.year = year;
            }
        });
        wikidata.written = written_years(&directory.join("written.tsv"));
        series_rows(&directory.join("series.tsv"), &mut items);
        let rank = |linked: &WikidataWork| (linked.labels.len(), Reverse(linked.item));
        for (item, ids) in works {
            let Some(linked) = items.remove(&item) else {
                continue;
            };
            for work in ids {
                let known = wikidata.works.get(&work);
                if known.is_none_or(|known| rank(&linked) > rank(known)) {
                    wikidata.works.insert(work, linked.clone());
                }
            }
        }
        let mut ids: HashMap<u32, Vec<String>> = HashMap::new();
        for scheme in AUTHORITIES {
            rows(&directory.join(format!("{scheme}.tsv")), |item, text, _| {
                if authors.contains_key(&item) {
                    ids.entry(item).or_default().push(format!("{scheme}:{text}"));
                }
            });
        }
        let labelled = |item: &u32| author_labels.get(item).map_or(0, Vec::len);
        let mut authors: Vec<(u32, Vec<u32>)> = authors.into_iter().collect();
        authors.sort_by_key(|(item, _)| (Reverse(labelled(item)), *item));
        for (item, people) in authors {
            let mut known = vec![format!("wikidata:Q{item}")];
            known.extend(ids.remove(&item).unwrap_or_default());
            let labels = author_labels.remove(&item).unwrap_or_default();
            for author in people {
                if wikidata.authors.contains_key(&author) {
                    continue;
                }
                wikidata.authors.insert(author, known.clone());
                wikidata.author_labels.insert(author, labels.clone());
            }
        }
        eprintln!(
            "wikidata: {} works, {} authors",
            wikidata.works.len(),
            wikidata.authors.len()
        );
        wikidata
    }

    pub fn author_names(&self, language: &str, known: &Authors) -> HashMap<u32, String> {
        let mut names = HashMap::new();
        for (&author, labels) in &self.author_labels {
            let label = labels.iter().find(|(code, _)| code == language);
            let Some(((_, label), current)) = label.zip(known.get(author)) else {
                continue;
            };
            let name = normalized_name(label);
            let latin = catalog::is_mostly_latin(&name);
            if !name.is_empty() && latin == catalog::is_mostly_latin(current.name) {
                names.insert(author, name);
            }
        }
        names
    }

    /// Adds the themes a work's Wikidata main subjects and genres name to its book.
    /// Takes the years of Wikidata, except where an edition is older: those items often
    /// describe a later edition or a translation.
    pub fn correct_years(&self, books: &mut [Book]) {
        for book in books {
            let year = self.works.get(&book.work).map_or(0, |linked| linked.year);
            let is_first = book.first_edition == 0 || year <= book.first_edition;
            if year > 0 && is_first {
                book.year = year;
            }
        }
    }

    /// Takes earlier years from works with the same author and a title of the book, which
    /// Open Library and libraries often only have as a reprint or translation.
    pub fn find_original_years(
        &self,
        books: &mut [Book],
        titles: &Titles,
        authors: &Authors,
    ) {
        let ids = self.written.keys().map(|(author, _)| *author);
        let aliases: HashMap<u32, Vec<u32>> = ids
            .collect::<HashSet<u32>>()
            .into_iter()
            .fold(HashMap::new(), |mut aliases, id| {
                aliases.entry(authors.canonical(id)).or_insert_with(Vec::new).push(id);
                aliases
            });
        for book in books.iter_mut().filter(|book| !self.works.contains_key(&book.work)) {
            let Some(ids) = book.authors.first().and_then(|id| aliases.get(id)) else {
                continue;
            };
            let local = titles.of(book.work).iter().map(|record| titles.title(record));
            let named = std::iter::once(book.title.as_str()).chain(local);
            let keys: HashSet<String> =
                named.map(|title| catalog::title_key(title, &[])).collect();
            let found = ids.iter().flat_map(|&id| {
                keys.iter().filter_map(move |key| self.written.get(&(id, key.clone())))
            });
            let birth = book.authors.first().and_then(|&id| authors.get(id));
            let birth = birth.map_or(0, |author| author.birth);
            let possible = found.filter(|&&year| dumps::could_write(year, birth));
            let Some(&year) = possible.min() else {
                continue;
            };
            if book.year == 0 || year < book.year {
                book.year = year;
            }
        }
    }

    pub fn add_subject_themes(&self, books: &mut [Book]) {
        for book in books.iter_mut() {
            let Some(linked) = self.works.get(&book.work) else {
                continue;
            };
            for theme in tags::themes_of(&linked.subjects) {
                match book.themes.iter_mut().find(|(known, _)| *known == theme) {
                    Some(entry) => entry.1 = entry.1.saturating_add(1),
                    None => book.themes.push((theme, 1)),
                }
            }
        }
    }
}

fn element<'a>(text: &'a str, open: &str) -> Option<&'a str> {
    let start = text.find(open)?;
    let after = &text[start..];
    let body = &after[after.find('>')? + 1..];
    Some(&body[..body.find('<')?])
}

fn decoded(text: &str) -> String {
    let entities = [("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\"")];
    let replaced = entities
        .iter()
        .fold(text.to_string(), |text, (entity, plain)| text.replace(entity, plain));
    clean(&replaced)
}

pub fn gutenberg_book(bytes: &[u8]) -> Option<GutenbergBook> {
    let text = std::str::from_utf8(bytes).ok()?;
    let about = text.split("<pgterms:ebook rdf:about=\"ebooks/").nth(1)?;
    let id = about.split('"').next()?.parse().ok()?;
    let is_text = text.contains("<rdf:value>Text</rdf:value>");
    let title = decoded(element(text, "<dcterms:title")?);
    let summary = element(text, "<pgterms:marc520").map(decoded).unwrap_or_default();
    let author = element(text, "<pgterms:name").map(decoded).unwrap_or_default();
    let title = title.lines().next().unwrap_or_default().to_string();
    is_text.then(|| GutenbergBook {
        id,
        title,
        author: normalized_name(&author),
        summary: summary.trim_end_matches(SUMMARY_NOTE).trim().to_string(),
    })
}

fn gutenberg_books(location: &str) -> Vec<GutenbergBook> {
    let reader = dumps::open_location(location, GUTENBERG_SEPARATOR);
    let mut books = Vec::new();
    dumps::scan_records(reader, GUTENBERG_SEPARATOR, gutenberg_book, |book| {
        books.push(book)
    });
    eprintln!("gutenberg: {} books", books.len());
    books
}

fn book_key(writer: &str, title: &str) -> (String, String) {
    (writer_key(writer), match_key(title))
}

pub fn match_gutenberg(
    books: &[GutenbergBook],
    works: &[Book],
    authors: &Authors,
    wikidata: &Wikidata,
) -> HashMap<u32, Vec<GutenbergBook>> {
    let mut by_number: HashMap<u32, u32> = HashMap::new();
    for (&work, linked) in &wikidata.works {
        for &number in &linked.gutenberg {
            let known = by_number.entry(number).or_insert(work);
            *known = (*known).min(work);
        }
    }
    let mut by_title: HashMap<(String, String), Option<u32>> = HashMap::new();
    for book in works.iter().filter(|book| is_open_library(book.work)) {
        let Some(author) = book.authors.first().and_then(|&id| authors.get(id)) else {
            continue;
        };
        let slot =
            by_title.entry(book_key(author.name, &book.title)).or_insert(Some(book.work));
        if *slot != Some(book.work) {
            *slot = None;
        }
    }
    let mut matched: HashMap<u32, Vec<GutenbergBook>> = HashMap::new();
    for book in books {
        let titled =
            by_title.get(&book_key(&book.author, &book.title)).copied().flatten();
        if let Some(work) = by_number.get(&book.id).copied().or(titled) {
            matched.entry(work).or_default().push(book.clone());
        }
    }
    eprintln!("gutenberg: {} works matched", matched.len());
    matched
}

impl Enrichment {
    pub fn load(
        wikidata: Option<&Path>,
        gutenberg: Option<&str>,
    ) -> (Wikidata, Vec<GutenbergBook>) {
        std::thread::scope(|scope| {
            let books =
                scope.spawn(|| gutenberg.map(gutenberg_books).unwrap_or_default());
            let linked = wikidata.map(Wikidata::load).unwrap_or_default();
            (linked, books.join().expect("gutenberg"))
        })
    }

    pub fn author_ids(&self, author: u32) -> &[String] {
        let found = self.wikidata.authors.get(&author);
        found.map_or(&[][..], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RDF: &str = r#"<rdf:RDF>
  <pgterms:ebook rdf:about="ebooks/1342">
    <dcterms:creator><pgterms:agent><pgterms:name>Austen, Jane</pgterms:name></pgterms:agent></dcterms:creator>
    <dcterms:title>Pride and Prejudice</dcterms:title>
    <pgterms:marc520>A novel of manners &amp; marriage. (This is an automatically generated summary.)</pgterms:marc520>
    <dcterms:type><rdf:Description><rdf:value>Text</rdf:value></rdf:Description></dcterms:type>
  </pgterms:ebook>
"#;

    #[test]
    fn gutenberg_number_of_several_works_goes_to_the_smallest() {
        let linked = |work: u32| {
            let gutenberg = vec![1342];
            (work, WikidataWork { gutenberg, ..WikidataWork::default() })
        };
        let wikidata =
            Wikidata { works: (5..60).map(linked).collect(), ..Wikidata::default() };
        let book = GutenbergBook { id: 1342, ..GutenbergBook::default() };
        let matched = match_gutenberg(&[book], &[], &Authors::default(), &wikidata);
        assert_eq!(matched.keys().collect::<Vec<_>>(), [&5]);
    }

    #[test]
    fn works_of_an_author_with_the_same_title_tell_the_original_year() {
        let path = std::env::temp_dir().join(format!("written-{}", std::process::id()));
        let row = |item: u32, title: &str, author: u32, year: u16| {
            format!(
                "<{ENTITY}{item}>\t\"{title}\"@en\t\"OL{author}A\"\t{year}-01-01T00:00:00Z\n"
            )
        };
        let rows = [
            row(1, "The Quiet Harbour", 7, 1925),
            row(1, "Le port tranquille", 7, 1925),
            row(2, "Poems", 7, 1910),
            row(3, "Poems", 7, 1930),
        ];
        std::fs::write(&path, rows.concat()).unwrap();
        let wikidata = Wikidata { written: written_years(&path), ..Wikidata::default() };
        std::fs::remove_file(path).unwrap();

        let mut titles = Titles::default();
        titles.add((2, 0), "Le port tranquille", ("", 0), 1974);
        titles.sort();
        let book = |work, author, title: &str, year| Book {
            work,
            title: title.to_string(),
            authors: vec![author],
            year,
            ..Book::default()
        };
        let mut books = [
            book(1, 7, "Quiet Harbour", 1974),
            book(2, 7, "Der Hafen", 1974),
            book(3, 8, "The Quiet Harbour", 1974),
            book(4, 7, "Poems", 1974),
            book(5, 7, "The Quiet Harbour", 1924),
        ];
        wikidata.find_original_years(&mut books, &titles, &Authors::default());
        let years = books.each_ref().map(|book| book.year);
        assert_eq!(years, [1925, 1925, 1974, 1974, 1924]);
        assert!(!dumps::could_write(1925, 1920));
    }

    #[test]
    fn wikidata_years_replace_those_of_editions() {
        let linked = |year| WikidataWork { year, ..WikidataWork::default() };
        let works = HashMap::from([(1, linked(1951)), (2, linked(0))]);
        let wikidata = Wikidata { works, ..Wikidata::default() };
        let book = |work, first_edition| Book {
            work,
            year: 1945,
            first_edition,
            ..Book::default()
        };
        let mut books =
            [book(1, 1951), book(1, 0), book(1, 1946), book(2, 1951), book(3, 1951)];
        wikidata.correct_years(&mut books);
        assert_eq!(books.map(|book| book.year), [1951, 1951, 1945, 1945, 1945]);
    }

    #[test]
    fn gutenberg_rdf_parsed() {
        let book = gutenberg_book(RDF.as_bytes()).expect("book");
        assert_eq!((book.id, book.title.as_str()), (1342, "Pride and Prejudice"));
        assert_eq!(book.author, "Jane Austen");
        assert_eq!(book.summary, "A novel of manners & marriage.");
        assert!(gutenberg_book(RDF.replace(">Text<", ">Sound<").as_bytes()).is_none());
    }

    #[test]
    fn wikidata_rows_link_open_library_ids() {
        let directory =
            std::env::temp_dir().join(format!("wikidata-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let entity = |item: u32, value: &str| format!("<{ENTITY}{item}>\t{value}\n");
        let files = [
            (
                "openlibrary",
                entity(99, "\"OL66554W\"")
                    + &entity(170583, "\"OL66554W\"")
                    + &entity(36322, "\"OL21594A\"")
                    + &entity(7, "\"OL21594A\""),
            ),
            ("language", "?item\t?value\n".to_string() + &entity(170583, "\"en\"")),
            ("gutenberg", entity(170583, "\"1342\"")),
            (
                "label",
                entity(170583, "\"高慢と偏見\"@ja")
                    + &entity(170583, "\"Stolz\"@de")
                    + &entity(170583, "\"Stolthet og fordom\"@nb")
                    + &entity(99, "\"Stolz (Ausgabe)\"@de")
                    + &entity(36322, "\"Jane Austen\"@en")
                    + &entity(36322, "\"ジェーン・オースティン\"@ja")
                    + &entity(7, "\"Jane Mary Austen\"@en"),
            ),
            ("viaf", entity(36322, "\"102333412\"")),
            (
                "subject",
                entity(170583, "\"vampire\"@en") + &entity(170583, "\"novel\"@en"),
            ),
            (
                "series",
                entity(170583, "\"Bennet novels\"@en\t")
                    + &entity(170583, "\"Bennet-Reihe\"@de\t\"2\""),
            ),
        ];
        for (name, content) in files {
            std::fs::write(directory.join(format!("{name}.tsv")), content).unwrap();
        }
        let wikidata = Wikidata::load(&directory);
        let work = &wikidata.works[&66554];
        assert_eq!((work.item, work.language.as_str()), (170583, "en"));
        assert_eq!(work.gutenberg, [1342]);
        assert_eq!(work.labels[0], ("ja".to_string(), "高慢と偏見".to_string()));
        let norwegian = ("no".to_string(), "Stolthet og fordom".to_string());
        assert!(work.labels.contains(&norwegian));
        let series = &work.series[0];
        assert_eq!(
            (series.language.as_str(), series.name.as_str()),
            ("de", "Bennet-Reihe")
        );
        assert_eq!((series.position, work.series[1].position), (2, 0));
        assert_eq!(wikidata.authors[&21594], ["wikidata:Q36322", "viaf:102333412"]);
        let mut authors = Authors::default();
        authors.add(21594, "Joana Austen");
        let english = wikidata.author_names("en", &authors);
        assert_eq!(english[&21594], "Jane Austen");
        assert!(wikidata.author_names("ja", &authors).is_empty());
        let authors = authors.localized(english);
        assert_eq!(authors.get(21594).map(|author| author.name), Some("Jane Austen"));
        let vampires = tags::themes_of(["Vampires"]);
        let mut books =
            vec![Book { work: 66554, themes: vec![(vampires[0], 2)], ..Book::default() }];
        wikidata.add_subject_themes(&mut books);
        assert_eq!(books[0].themes, [(vampires[0], 3)]);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
