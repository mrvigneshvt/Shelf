use crate::{
    books::{Books, Card, Details, Edition, Person},
    facts::Facts,
    translations::{Translations, listing},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

const SIMILARITY: f32 = 0.7;
const MIN_SIMILARITY: f32 = 0.2;
const RANK_DAMPING: f64 = 10.0;
const ISBN_BASE: u64 = 978_000_000_000;
const EXTENDED: u32 = 500_000_000;

/// Everything the pages and the API are made of, replaced as a whole when a part changes.
#[derive(Clone)]
pub struct Shelf {
    pub books: Arc<Books>,
    pub facts: Arc<Facts>,
    pub translations: Arc<Translations>,
    pub version: u64,
}

pub enum Found {
    Book(u32),
    Moved(u32),
    Missing,
}

pub struct Series<'a> {
    pub name: &'a str,
    pub id: u32,
    pub position: u32,
    /// The volumes as position and edition.
    pub volumes: Vec<(u32, u32)>,
}

pub fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.unwrap_or_default().as_secs()
}

/// Whether Open Library gave the number: library records are numbered above.
pub fn is_open_library(number: u32) -> bool {
    (1..EXTENDED).contains(&number)
}

impl Shelf {
    /// Reads a catalogue and what `data` has about it, once.
    pub fn open(catalogue: &Path, data: &Path) -> io::Result<Shelf> {
        let directory = data.join("translations");
        Ok(Shelf {
            books: Arc::new(Books::open(catalogue)?),
            facts: Arc::new(Facts::read(&data.join("facts.jsonl")).unwrap_or_default()),
            translations: Arc::new(Translations::read(&directory, &listing(&directory))),
            version: 0,
        })
    }

    pub fn find(&self, id: u32) -> Found {
        match self.books.group(id) {
            Some(group) if self.books.id(group) == id => Found::Book(group),
            Some(group) => Found::Moved(self.books.id(group)),
            None => Found::Missing,
        }
    }

    pub fn card(&self, number: u32) -> (&Edition, Card<'_>) {
        let edition = self.books.edition(number);
        (edition, self.books.card(edition))
    }

    pub fn id(&self, edition: &Edition) -> u32 {
        self.books.id(edition.group)
    }

    pub fn link(&self, edition: &Edition) -> String {
        format!("/b/{}/{}", self.id(edition), self.books.code(edition.language))
    }

    pub fn cover(&self, edition: &Edition, width: u32) -> Option<String> {
        let code = self.books.code(edition.language);
        let has_cover = edition.has_cover();
        has_cover.then(|| format!("/b/{}/{code}/{width}.avif", edition.work))
    }

    /// The authors of a book as index and name, each once.
    pub fn authors<'a>(&'a self, card: &Card) -> Vec<(u32, &'a str)> {
        let mut authors: Vec<(u32, &str)> = Vec::with_capacity(card.credits.len());
        for &credit in &card.credits {
            let author = self.books.credit_author(credit);
            if !authors.iter().any(|(known, _)| *known == author) {
                authors.push((author, self.books.credit_name(credit)));
            }
        }
        authors
    }

    pub fn first_author<'a>(&'a self, card: &Card) -> &'a str {
        card.credits.first().map_or("", |&credit| self.books.credit_name(credit))
    }

    pub fn author_number(&self, index: u32) -> u32 {
        self.books.author(index).number
    }

    pub fn photo(&self, number: u32, width: u32) -> Option<String> {
        is_open_library(number).then(|| format!("/a/{number}/{width}.avif"))
    }

    /// The details of an edition, completed from the other editions of the book, and the
    /// descriptions of those.
    pub fn details(&self, number: u32) -> (Details, HashMap<u32, String>) {
        let mut details = self.books.details(number);
        let mut descriptions = HashMap::new();
        let group = self.books.edition(number).group;
        for &other in self.books.members(group).iter().filter(|&&other| other != number) {
            let mut more = self.books.outline(other);
            descriptions.insert(other, std::mem::take(&mut more.description));
            fill(&mut details, more);
        }
        (details, descriptions)
    }

    /// The books of an author, those with an edition in the wanted language first.
    pub fn author_works(&self, author: u32, wanted: Option<u8>) -> Vec<u32> {
        let works = self.books.author_works(author).iter();
        let shown = works.map(|&group| self.books.shown(group, wanted));
        let is_wanted = |number: &u32| {
            wanted.is_none_or(|language| self.books.edition(*number).language == language)
        };
        let (mut first, rest): (Vec<u32>, Vec<u32>) = shown.partition(is_wanted);
        first.extend(rest);
        first
    }

    pub fn series(&self, edition: &Edition) -> Option<Series<'_>> {
        let series = edition.series()?;
        let volumes = self.books.volumes(series);
        let shown = volumes.iter().map(|&[position, group]| {
            (position, self.books.shown(group, Some(edition.language)))
        });
        Some(Series {
            name: self.books.series_name(series),
            id: self.books.id(volumes[0][1]),
            position: edition.position,
            volumes: shown.collect(),
        })
    }

    pub fn series_label(&self, edition: &Edition) -> Option<String> {
        let name = self.books.series_name(edition.series()?);
        Some(match edition.position {
            0 => name.to_string(),
            position => format!("{name} #{position}"),
        })
    }

    /// The page of a series: its first volume that is in a series in this language.
    pub fn series_link(&self, series: u32, language: u8) -> String {
        let volumes = self.books.volumes(series).iter().map(|[_, group]| *group);
        let mut listed = volumes.filter(|&group| {
            let member = self.books.member(group, language);
            member.is_some_and(|member| self.books.edition(member).series().is_some())
        });
        let code = self.books.code(language);
        let link = |group| format!("/series/{}/{code}", self.books.id(group));
        listed.next().map(link).unwrap_or_default()
    }

    /// Well read books with the rarest tags in common, one per author.
    pub fn similar(&self, number: u32, excluded: &[u32], limit: usize) -> Vec<u32> {
        let (edition, card) = self.card(number);
        let language = &self.books.languages[usize::from(edition.language)];
        let weight = |tag: &u8| {
            language
                .tags
                .get(usize::from(*tag))
                .map_or(0.0, |tag| tag.weight * tag.weight)
        };
        let mut own = [0.0; 256];
        for tag in card.tags {
            own[usize::from(*tag)] = weight(tag);
        }
        let own_norm = own.iter().sum::<f32>().sqrt();
        let others = self.books.listed(edition.language).iter();
        let others =
            others.zip(&language.popular_tags).filter(|(other, _)| **other != number);
        let mut scored: Vec<(f32, u32)> = others
            .filter_map(|(&other, tags)| {
                let shared: f32 = tags.iter().map(|tag| own[usize::from(*tag)]).sum();
                let norm = tags.iter().map(weight).sum::<f32>().sqrt();
                let similarity = shared / (own_norm * norm).max(f32::EPSILON);
                let popularity = self.books.edition(other).popularity;
                let score = SIMILARITY * similarity + (1.0 - SIMILARITY) * popularity;
                (similarity >= MIN_SIMILARITY).then_some((score, other))
            })
            .collect();
        scored.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));

        let mut authors: HashSet<u32> =
            self.authors(&card).into_iter().map(|(author, _)| author).collect();
        let mut titles = HashSet::from([card.title.to_lowercase()]);
        let fresh = scored.into_iter().map(|(_, other)| other).filter(|&other| {
            let (edition, card) = self.card(other);
            let author = card.credits.first();
            let author =
                author.map_or(u32::MAX, |&credit| self.books.credit_author(credit));
            !edition.is_companion()
                && !excluded.contains(&edition.group)
                && authors.insert(author)
                && titles.insert(card.title.to_lowercase())
        });
        fresh.take(limit).collect()
    }

    /// Books similar to several editions, those similar to most of them first.
    pub fn recommended(
        &self,
        seeds: &[u32],
        wanted: Option<u8>,
        limit: usize,
    ) -> Vec<u32> {
        let groups: Vec<u32> =
            seeds.iter().map(|&seed| self.books.edition(seed).group).collect();
        let mut scores: HashMap<u32, (f64, u32)> = HashMap::new();
        for &seed in seeds {
            let similar = self.similar(seed, &groups, 3 * limit);
            for (rank, other) in similar.into_iter().enumerate() {
                let group = self.books.edition(other).group;
                let is_held = wanted
                    .is_some_and(|language| self.books.member(group, language).is_some());
                let shown = if is_held { self.books.shown(group, wanted) } else { other };
                let entry = scores.entry(group).or_insert((0.0, shown));
                entry.0 += 1.0 / (RANK_DAMPING + rank as f64);
            }
        }
        let mut ranked: Vec<(f64, u32)> = scores.into_values().collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut authors = HashSet::new();
        let fresh = ranked.into_iter().map(|(_, number)| number).filter(|&number| {
            let credit = self.card(number).1.credits.first().copied();
            authors.insert(credit.map(|credit| self.books.credit_author(credit)))
        });
        fresh.take(limit).collect()
    }

    /// The title, in `code`, of a book another language holds, and whether it is a
    /// machine translation.
    pub fn translated_title(&self, number: u32, code: &str) -> Option<(String, bool)> {
        let edition = self.books.edition(number);
        if self.books.code(edition.language) == code {
            return None;
        }
        let id = self.id(edition);
        let in_code = |titles: Vec<(String, String)>| {
            titles.into_iter().find(|(known, _)| known == code).map(|(_, title)| title)
        };
        let details = self.books.outline(number);
        let mut researched = self.facts.work(id).all("title_translation");
        let researched = researched.find(|fact| fact.detail == code);
        let real = in_code(details.titles).or(researched.map(|fact| fact.value.clone()));
        let machine = || {
            let finished = self.translations.get("titles", code, id).map(str::to_string);
            in_code(details.machine_titles).or(finished)
        };
        real.map(|title| (title, false)).or_else(|| Some((machine()?, true)))
    }
}

impl Shelf {
    /// The description of an edition in its language, and whether a machine translated it.
    pub fn description<'a>(
        &'a self,
        edition: &Edition,
        details: &'a Details,
    ) -> (&'a str, bool) {
        if !details.description.is_empty() {
            return (&details.description, details.translated);
        }
        let code = self.books.code(edition.language);
        let mut written = details.descriptions.iter().filter(|(known, _)| known == code);
        let researched = || self.facts.work(self.id(edition)).text_in("summary", code);
        if let Some(text) =
            written.next().map(|found| found.1.as_str()).or_else(researched)
        {
            return (text, false);
        }
        let translated = self.translations.get("translations", code, edition.work);
        (translated.unwrap_or_default(), translated.is_some())
    }

    /// The bio of an author for a language, and whether a machine translated it.
    pub fn bio<'a>(
        &'a self,
        number: u32,
        person: &'a Person,
        code: &str,
    ) -> (&'a str, bool) {
        let mut stored = person.translated_bios.iter().filter(|(known, _)| known == code);
        let is_foreign = !person.bio_language.is_empty() && person.bio_language != code;
        let finished = || self.translations.get("bios", code, number);
        let translated = stored.next().map(|(_, bio)| bio.as_str());
        match translated
            .or_else(|| finished().filter(|_| is_foreign || person.bio.is_empty()))
        {
            Some(bio) => (bio, true),
            None => (&person.bio, false),
        }
    }
}

/// Adds what another edition of the same book knows.
fn fill(details: &mut Details, other: Details) {
    let add = |known: &mut Vec<(String, String)>, more: Vec<(String, String)>| {
        for (language, text) in more {
            if !known.iter().any(|(known, _)| *known == language) {
                known.push((language, text));
            }
        }
    };
    add(&mut details.descriptions, other.descriptions);
    add(&mut details.titles, other.titles);
    for identifier in other.identifiers {
        if !details.identifiers.contains(&identifier) {
            details.identifiers.push(identifier);
        }
    }
    for (role, name) in other.contributors {
        let known =
            details.contributors.iter().any(|(_, known)| known.starts_with(&name));
        if role != "translator" && !known {
            details.contributors.push((role, name));
        }
    }
    if details.original_title.is_empty() {
        details.original_title = other.original_title;
    }
}

/// The number of a valid ISBN, with ten or thirteen digits.
pub fn isbn_key(text: &str) -> Option<u32> {
    let digits = text.chars().filter(|character| !matches!(character, '-' | ' '));
    let digits = digits.map(|character| match character {
        'X' | 'x' => Some(10),
        _ => character.to_digit(10),
    });
    let digits: Vec<u32> = digits.collect::<Option<_>>()?;
    let (body, check) = digits.split_at_checked(digits.len().checked_sub(1)?)?;
    if body.contains(&10) {
        return None;
    }
    let weights = |weights: [u32; 2]| body.iter().zip(weights.into_iter().cycle());
    let number = |digits: &[u32]| {
        digits.iter().fold(0, |number, &digit| 10 * number + u64::from(digit))
    };
    match digits.len() {
        10 => {
            let sum: u32 = digits.iter().zip((1..=10).rev()).map(|(a, b)| a * b).sum();
            let key = u32::try_from(number(body)).ok();
            key.filter(|_| sum.is_multiple_of(11))
        }
        13 => {
            let sum: u32 = weights([1, 3]).map(|(a, b)| a * b).sum();
            let key = u32::try_from(number(body).checked_sub(ISBN_BASE)?).ok();
            key.filter(|_| (sum + check[0]).is_multiple_of(10) && check[0] < 10)
        }
        _ => None,
    }
}

pub fn isbn13(key: u32) -> String {
    let body = (ISBN_BASE + u64::from(key)).to_string();
    let digits = body.bytes().map(|byte| u32::from(byte - b'0'));
    let sum: u32 = digits.zip([1, 3].into_iter().cycle()).map(|(a, b)| a * b).sum();
    format!("{body}{}", (10 - sum % 10) % 10)
}

pub fn isbn10(key: u32) -> Option<String> {
    let body = format!("{key:09}");
    let digits = body.bytes().map(|byte| u32::from(byte - b'0'));
    let sum: u32 = digits.zip((2..=10).rev()).map(|(a, b)| a * b).sum();
    let check = char::from_digit((11 - sum % 11) % 11, 11)?.to_ascii_uppercase();
    let check = if check == 'A' { 'X' } else { check };
    (body.len() == 9).then(|| format!("{body}{check}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isbns_are_checked_and_converted() {
        let key = isbn_key("978-0-7475-3269-9").unwrap();
        assert_eq!(isbn_key("0747532699"), Some(key));
        assert_eq!(isbn13(key), "9780747532699");
        assert_eq!(isbn10(key).as_deref(), Some("0747532699"));
        let checked_by_x = isbn_key("080442957X").unwrap();
        assert_eq!(isbn10(checked_by_x).as_deref(), Some("080442957X"));
        assert_eq!(isbn10(isbn_key("9791234567896").unwrap_or(u32::MAX)), None);
        for invalid in ["", "X", "9780747532698", "0747532698", "abc", "97807475326X9"] {
            assert_eq!(isbn_key(invalid), None, "{invalid}");
        }
    }
}
