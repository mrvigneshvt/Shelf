use crate::languages::english_name;
use serde::Deserialize;
use std::{collections::HashMap, fs::File, io, io::BufRead, path::Path};

const MAX_FACTS: usize = 500;
const MAX_PER_FIELD: usize = 10;
const MAX_SOURCES: usize = 5;
const MAX_TEXT: usize = 5000;
const MAX_SHORT: usize = 200;
const MAX_OCCUPATIONS: usize = 6;

/// Facts about books in the order their pages show them, with the label of each.
pub const WORK_FIELDS: [(&str, &str); 26] = [
    ("summary", ""),
    ("series", "Series"),
    ("first_published", "First published"),
    ("original_title", "Original title"),
    ("original_language", "Original language"),
    ("form", "Form"),
    ("audience", "Audience"),
    ("page_count", "Pages"),
    ("word_count", "Words"),
    ("narration", "Narration"),
    ("pace", "Pace"),
    ("main_character", "Characters"),
    ("setting_place", "Setting"),
    ("setting_period", "Period"),
    ("content_note", "Content notes"),
    ("award", "Awards"),
    ("adaptation", "Adaptations"),
    ("title_translation", "Translated titles"),
    ("translator", "Translators"),
    ("illustrator", "Illustrated by"),
    ("related_work", "Related books"),
    ("comparable_work", "Comparable books"),
    ("tag", ""),
    ("theme", ""),
    ("tone", ""),
    ("link", ""),
];
const AUTHOR_FIELDS: [&str; 16] = [
    "bio",
    "born",
    "birthplace",
    "died",
    "deathplace",
    "nationality",
    "occupation",
    "education",
    "writing_language",
    "movement",
    "influence",
    "pseudonym",
    "legal_name",
    "award",
    "missing_work",
    "link",
];
pub const TAG_FIELDS: [&str; 3] = ["tag", "theme", "tone"];

#[derive(Deserialize)]
struct Line {
    kind: String,
    id: String,
    field: String,
    value: String,
    #[serde(default)]
    detail: Option<String>,
    year: Option<i32>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    store: String,
    #[serde(default)]
    fetched: u64,
}

#[derive(PartialEq)]
pub struct Fact {
    pub field: &'static str,
    pub value: String,
    pub detail: String,
    pub year: Option<i32>,
    pub language: String,
    pub source: Option<String>,
}

pub struct Price {
    pub store: String,
    pub amount: String,
    pub currency: String,
    pub url: String,
    pub fetched: u64,
}

#[derive(Default)]
pub struct About {
    facts: Vec<Fact>,
    pub prices: Vec<Price>,
}

/// What the research crawler found out about books and authors.
#[derive(Default)]
pub struct Facts {
    works: HashMap<u32, About>,
    authors: HashMap<u32, About>,
}

static NOTHING: About = About { facts: Vec::new(), prices: Vec::new() };

impl Facts {
    pub fn read(path: &Path) -> io::Result<Facts> {
        let mut facts = Facts::default();
        for line in io::BufReader::new(File::open(path)?).split(b'\n') {
            if let Ok(line) = serde_json::from_slice(&line?) {
                facts.add(line);
            }
        }
        Ok(facts)
    }

    fn add(&mut self, line: Line) -> Option<()> {
        let is_work = line.kind == "work";
        let id = line.id.parse().ok().filter(|&id: &u32| id > 0)?;
        if line.field == "price" {
            let price = price(line).filter(|_| is_work)?;
            let prices = &mut self.works.entry(id).or_default().prices;
            prices.retain(|known| known.store != price.store);
            prices.push(price);
            return None;
        }
        let items = if is_work { &mut self.works } else { &mut self.authors };
        let fact = fact(line)?;
        let facts = &mut items.entry(id).or_default().facts;
        let same_field = facts.iter().filter(|known| known.field == fact.field).count();
        if facts.len() < MAX_FACTS && same_field < MAX_PER_FIELD && !facts.contains(&fact)
        {
            facts.push(fact);
        }
        None
    }

    pub fn work(&self, id: u32) -> &About {
        self.works.get(&id).unwrap_or(&NOTHING)
    }

    pub fn author(&self, number: u32) -> &About {
        self.authors.get(&number).unwrap_or(&NOTHING)
    }

    pub fn works(&self) -> Vec<(u32, &About)> {
        by_number(&self.works)
    }

    pub fn authors(&self) -> Vec<(u32, &About)> {
        by_number(&self.authors)
    }
}

fn by_number(items: &HashMap<u32, About>) -> Vec<(u32, &About)> {
    let mut found: Vec<_> =
        items.iter().map(|(&number, about)| (number, about)).collect();
    found.sort_unstable_by_key(|(number, _)| *number);
    found
}

impl About {
    pub fn all(&self, field: &str) -> impl Iterator<Item = &Fact> {
        self.facts.iter().filter(move |fact| fact.field == field)
    }

    pub fn first(&self, field: &str) -> Option<&Fact> {
        self.all(field).next()
    }

    pub fn value(&self, field: &str) -> Option<&str> {
        self.first(field).map(|fact| fact.value.as_str())
    }

    pub fn values(&self, field: &str) -> Vec<&str> {
        self.all(field).map(|fact| fact.value.as_str()).collect()
    }

    pub fn described(&self, field: &str) -> Vec<String> {
        self.all(field).map(Fact::described).collect()
    }

    pub fn text_in(&self, field: &str, code: &str) -> Option<&str> {
        self.all(field).find(|fact| fact.language == code).map(|fact| fact.value.as_str())
    }

    /// Links as label and address.
    pub fn links(&self) -> impl Iterator<Item = (&str, &str)> {
        let links = self.all("link").filter(|fact| is_address(&fact.value));
        links.map(|fact| (fact.detail.as_str(), fact.value.as_str()))
    }

    pub fn occupations(&self) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        for text in
            self.values("occupation").iter().flat_map(|v| v.split(['/', ',', ';']))
        {
            let words = text.to_lowercase().replace(['-', '_'], " ");
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            let name = match words.as_str() {
                "story writer" | "short storywriter" => "short story writer".into(),
                _ => words,
            };
            if !name.is_empty() && !found.contains(&name) {
                found.push(name);
            }
        }
        found.truncate(MAX_OCCUPATIONS);
        found
    }
}

impl Fact {
    /// The fact as readers see it, with its detail and year in brackets.
    pub fn described(&self) -> String {
        let detail = self.detail.as_str();
        let detail = match self.field {
            "tag" | "theme" | "tone" | "content_note" | "audience" => {
                return humanized(&self.value);
            }
            "original_language" | "writing_language" => return language(&self.value),
            "series" if !detail.is_empty() => return format!("{} #{detail}", self.value),
            "title_translation" | "translator" if !detail.is_empty() => language(detail),
            _ => detail.to_string(),
        };
        let has_year = !["first_published", "born", "died"].contains(&self.field);
        let year = self.year.filter(|_| has_year).map(|year| year.to_string());
        let notes = [Some(detail).filter(|text| !text.is_empty()), year];
        let notes: Vec<String> = notes.into_iter().flatten().collect();
        match notes.is_empty() {
            true => self.value.clone(),
            false => format!("{} ({})", self.value, notes.join(", ")),
        }
    }
}

fn language(code: &str) -> String {
    match english_name(code) {
        "Other" => code.to_string(),
        name => name.to_string(),
    }
}

pub fn slug(text: &str) -> String {
    let lower = text.to_lowercase();
    let words = lower.split(|character: char| !character.is_alphanumeric());
    words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join("-")
}

pub fn humanized(slug: &str) -> String {
    let words = slug.split(['-', '_']).filter_map(|word| {
        let first = word.chars().next()?;
        Some(format!("{}{}", first.to_uppercase(), &word[first.len_utf8()..]))
    });
    words.collect::<Vec<_>>().join(" ")
}

fn is_address(text: &str) -> bool {
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"));
    let host = rest.and_then(|rest| rest.split(['/', '?', '#', ':']).next());
    let is_host = |host: &str| {
        let is_valid = |byte: u8| byte.is_ascii_alphanumeric() || b".-".contains(&byte);
        !host.is_empty() && host.bytes().all(is_valid)
    };
    let is_odd = |character: char| character.is_whitespace() || character == '"';
    host.is_some_and(is_host) && text.len() <= 2 * MAX_SHORT && !text.contains(is_odd)
}

fn short(text: Option<String>) -> Option<String> {
    let text = text.unwrap_or_default().trim().to_string();
    (text.chars().count() <= MAX_SHORT).then_some(text)
}

fn fact(line: Line) -> Option<Fact> {
    let mut work_fields = WORK_FIELDS.iter().map(|(field, _)| *field);
    let field = match line.kind.as_str() {
        "work" => work_fields.find(|field| *field == line.field),
        "author" => AUTHOR_FIELDS.into_iter().find(|field| *field == line.field),
        _ => None,
    }?;
    let value = line.value.trim().to_string();
    let is_uncounted = field == "page_count" && value == "0";
    if value.is_empty() || value.chars().count() > MAX_TEXT || is_uncounted {
        return None;
    }
    let sources = line.sources.into_iter().take(MAX_SOURCES);
    Some(Fact {
        field,
        value,
        detail: short(line.detail)?,
        year: line.year.filter(|year| (-3000..=3000).contains(year)),
        language: short(line.language)?,
        source: sources.into_iter().find(|source| is_address(source)),
    })
}

fn price(line: Line) -> Option<Price> {
    let amount = line.value.trim().to_string();
    let currency = line.detail.unwrap_or_default();
    let is_valid = amount.parse::<f64>().is_ok_and(|amount| amount > 0.0)
        && currency.len() == 3
        && currency.bytes().all(|byte| byte.is_ascii_uppercase());
    let url = line.sources.into_iter().find(|source| is_address(source))?;
    let price = Price { store: line.store, amount, currency, url, fetched: line.fetched };
    is_valid.then_some(price)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(lines: &[&str]) -> Facts {
        let mut facts = Facts::default();
        for line in lines {
            facts.add(serde_json::from_str(line).unwrap());
        }
        facts
    }

    #[test]
    fn facts_are_kept_once_and_junk_never() {
        let award = r#"{"kind":"work","id":"5","field":"award","value":"Hugo",
            "detail":"won","year":1966,"sources":["ftp://x","https://sfadb.com/a"]}"#;
        let facts = facts(&[
            award,
            award,
            r#"{"kind":"work","id":"5","field":"unknown","value":"x","year":null}"#,
            r#"{"kind":"work","id":"5","field":"page_count","value":"0","year":null}"#,
            r#"{"kind":"work","id":"5","field":"link","value":"javascript:x","year":null}"#,
        ]);
        let about = facts.work(5);
        assert_eq!(about.described("award"), ["Hugo (won, 1966)"]);
        assert_eq!(
            about.first("award").unwrap().source.as_deref(),
            Some("https://sfadb.com/a")
        );
        assert_eq!(about.facts.len(), 2);
        assert_eq!(about.links().count(), 0);
        assert!(facts.author(5).facts.is_empty());
    }

    #[test]
    fn the_newest_price_of_a_store_counts() {
        let price = |amount: &str| {
            format!(
                r#"{{"kind":"work","id":"5","field":"price","value":"{amount}","year":null,
                "detail":"EUR","store":"Thalia","fetched":1,"sources":["https://x.de/"]}}"#
            )
        };
        let facts = facts(&[&price("12.00"), &price("9.99"), &price("free")]);
        let prices = &facts.work(5).prices;
        assert_eq!((prices.len(), prices[0].amount.as_str()), (1, "9.99"));
    }

    #[test]
    fn slugs_and_occupations_become_readable() {
        assert_eq!(humanized(&slug("Coming of_age!")), "Coming Of Age");
        let line = r#"{"kind":"author","id":"1","field":"occupation","year":null,
            "value":"Novelist/story-writer, novelist"}"#;
        let found = facts(&[line]).author(1).occupations();
        assert_eq!(found, ["novelist", "short story writer"]);
    }
}
