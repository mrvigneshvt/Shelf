use crate::library::language_name;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const MAX_FACTS: usize = 500;
const MAX_PER_FIELD: usize = 10;
const MAX_SOURCES: usize = 5;
const MAX_TEXT: usize = 5000;
const MAX_SHORT: usize = 200;
const MAX_OCCUPATIONS: usize = 6;
const CHECK: Duration = Duration::from_secs(60);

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

const CHIP_FIELDS: [&str; 3] = ["tag", "theme", "tone"];
const SLUG_FIELDS: [&str; 5] = ["tag", "theme", "tone", "content_note", "audience"];
const LANGUAGE_FIELDS: [&str; 2] = ["original_language", "writing_language"];
const LANGUAGE_DETAILS: [&str; 2] = ["title_translation", "translator"];
const DATED_VALUES: [&str; 3] = ["first_published", "born", "died"];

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
    confirmed: bool,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    store: String,
    #[serde(default)]
    fetched: u64,
}

pub struct Fact {
    pub field: &'static str,
    pub value: String,
    pub detail: String,
    pub year: Option<i32>,
    pub language: String,
    pub confirmed: bool,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Price {
    pub store: String,
    pub amount: String,
    pub currency: String,
    pub url: String,
    pub fetched: u64,
}

#[derive(Default)]
pub struct Lab {
    pub version: String,
    works: HashMap<u32, Vec<Fact>>,
    authors: HashMap<u32, Vec<Fact>>,
    prices: HashMap<u32, Vec<Price>>,
}

pub struct Item {
    pub text: String,
    pub link: String,
}

pub struct Detail {
    pub label: &'static str,
    pub items: Vec<Item>,
}

#[derive(Default)]
pub struct View {
    pub details: Vec<Detail>,
    pub chips: Vec<String>,
}

pub fn host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#', ':']).next()?;
    let valid = !host.is_empty()
        && url.len() <= MAX_SHORT * 2
        && !url.contains(|character: char| character.is_whitespace() || character == '"')
        && host.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte));
    valid.then(|| host.trim_start_matches("www."))
}

fn short(text: Option<String>) -> Option<String> {
    let text = text.unwrap_or_default().trim().to_string();
    (text.chars().count() <= MAX_SHORT).then_some(text)
}

fn fact(line: Line) -> Option<(bool, u32, Fact)> {
    let named = |field: &&'static str| *field == line.field;
    let field = match line.kind.as_str() {
        "work" => WORK_FIELDS.into_iter().map(|(field, _)| field).find(named),
        "author" => AUTHOR_FIELDS.into_iter().find(named),
        _ => None,
    }?;
    let id: u32 = line.id.parse().ok().filter(|&id| id > 0)?;
    let value = line.value.trim().to_string();
    let uncounted = field == "page_count" && value == "0";
    if value.is_empty() || value.chars().count() > MAX_TEXT || uncounted {
        return None;
    }
    let language = short(line.language)?;
    let sources = line.sources.into_iter().filter(|url| host(url).is_some());
    let fact = Fact {
        field,
        value,
        detail: short(line.detail)?,
        year: line.year.filter(|year| (-3000..=3000).contains(year)),
        language,
        confirmed: line.confirmed,
        sources: sources.take(MAX_SOURCES).collect(),
    };
    Some((line.kind == "work", id, fact))
}

fn price(line: Line) -> Option<(u32, Price)> {
    let id: u32 = line.id.parse().ok().filter(|&id| id > 0)?;
    let amount = line.value.trim();
    let currency = line.detail.unwrap_or_default();
    let url = line.sources.into_iter().find(|url| host(url).is_some())?;
    let valid = line.kind == "work"
        && amount.parse::<f64>().is_ok_and(|number| number > 0.0)
        && amount.len() <= 12
        && currency.len() == 3
        && currency.bytes().all(|byte| byte.is_ascii_uppercase())
        && !line.store.is_empty()
        && line.store.chars().count() <= MAX_SHORT;
    let price = Price {
        store: line.store,
        amount: amount.to_string(),
        currency,
        url,
        fetched: line.fetched,
    };
    valid.then_some((id, price))
}

fn add(facts: &mut Vec<Fact>, fact: Fact) {
    let same_field = facts.iter().filter(|known| known.field == fact.field);
    let repeated = facts.iter().any(|known| {
        known.field == fact.field
            && known.value == fact.value
            && known.detail == fact.detail
            && known.language == fact.language
            && known.year == fact.year
    });
    if facts.len() < MAX_FACTS && same_field.count() < MAX_PER_FIELD && !repeated {
        facts.push(fact);
    }
}

impl Lab {
    pub fn read(reader: impl BufRead) -> Lab {
        let mut lab = Lab::default();
        let mut hash = Sha256::new();
        for line in reader.split(b'\n') {
            let Ok(line) = line else { break };
            let Ok(parsed) = serde_json::from_slice::<Line>(&line) else { continue };
            if parsed.field == "price" {
                let Some((id, price)) = price(parsed) else { continue };
                hash.update(&line);
                let prices = lab.prices.entry(id).or_default();
                prices.retain(|known| known.store != price.store);
                prices.push(price);
                continue;
            }
            let Some((is_work, id, fact)) = fact(parsed) else { continue };
            hash.update(&line);
            let items = if is_work { &mut lab.works } else { &mut lab.authors };
            add(items.entry(id).or_default(), fact);
        }
        lab.version = crate::hex(&hash.finalize()[..4]);
        lab
    }

    pub fn work(&self, id: u32) -> &[Fact] {
        self.works.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn prices(&self, id: u32) -> &[Price] {
        self.prices.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn author(&self, id: u32) -> &[Fact] {
        self.authors.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn works(&self) -> Vec<(u32, &[Fact])> {
        by_id(&self.works)
    }

    pub fn authors(&self) -> Vec<(u32, &[Fact])> {
        by_id(&self.authors)
    }
}

fn by_id(items: &HashMap<u32, Vec<Fact>>) -> Vec<(u32, &[Fact])> {
    let mut found: Vec<(u32, &[Fact])> =
        items.iter().map(|(&id, facts)| (id, facts.as_slice())).collect();
    found.sort_unstable_by_key(|(id, _)| *id);
    found
}

pub fn first<'a>(facts: &'a [Fact], field: &str) -> Option<&'a Fact> {
    facts.iter().find(|fact| fact.field == field)
}

pub fn all<'a>(facts: &'a [Fact], field: &str) -> impl Iterator<Item = &'a Fact> {
    facts.iter().filter(move |fact| fact.field == field)
}

pub fn values(facts: &[Fact], field: &str) -> Vec<String> {
    all(facts, field).map(|fact| fact.value.clone()).collect()
}

pub fn text_in(facts: &[Fact], field: &str, code: &str) -> Option<String> {
    all(facts, field).find(|fact| fact.language == code).map(|fact| fact.value.clone())
}

pub fn language(code: &str) -> String {
    match language_name(code) {
        "Other" => code.to_string(),
        name => name.to_string(),
    }
}

pub fn slugged(text: &str) -> String {
    let lower = text.to_lowercase();
    let words =
        lower.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join("-")
}

pub fn humanize(slug: &str) -> String {
    let words = slug.split(['-', '_']).filter(|word| !word.is_empty()).map(|word| {
        let mut characters = word.chars();
        let head = characters.next().map(|c| c.to_uppercase().to_string());
        format!("{}{}", head.unwrap_or_default(), characters.as_str())
    });
    words.collect::<Vec<_>>().join(" ")
}

pub fn describe(fact: &Fact) -> String {
    let field = fact.field;
    if SLUG_FIELDS.contains(&field) {
        return humanize(&fact.value);
    }
    if LANGUAGE_FIELDS.contains(&field) {
        return language(&fact.value);
    }
    if field == "series" && !fact.detail.is_empty() {
        return format!("{} #{}", fact.value, fact.detail);
    }
    let detail = match fact.detail.as_str() {
        "" => None,
        code if LANGUAGE_DETAILS.contains(&field) => Some(language(code)),
        detail => Some(detail.to_string()),
    };
    let year = fact.year.filter(|_| !DATED_VALUES.contains(&field));
    let notes: Vec<String> =
        [detail, year.map(|year| year.to_string())].into_iter().flatten().collect();
    match notes.is_empty() {
        true => fact.value.clone(),
        false => format!("{} ({})", fact.value, notes.join(", ")),
    }
}

pub fn view(
    facts: &[&Fact],
    fields: &[(&'static str, &'static str)],
    link: impl Fn(&Fact) -> String,
) -> View {
    let mut view = View::default();
    for &(field, label) in fields {
        let matching = facts.iter().filter(|fact| fact.field == field);
        let items: Vec<Item> = matching
            .map(|fact| Item { text: describe(fact), link: link(fact) })
            .collect();
        match field {
            _ if CHIP_FIELDS.contains(&field) => {
                view.chips.extend(items.into_iter().map(|item| item.text))
            }
            _ if !label.is_empty() && !items.is_empty() => {
                view.details.push(Detail { label, items })
            }
            _ => {}
        }
    }
    view
}

pub fn links(facts: &[Fact]) -> Vec<(String, String)> {
    let found = all(facts, "link").filter(|fact| host(&fact.value).is_some());
    found.map(|fact| (fact.detail.clone(), fact.value.clone())).collect()
}

fn occupation(text: &str) -> String {
    let words = text.to_lowercase().replace(['-', '_'], " ");
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    match words.as_str() {
        "story writer" | "short story writer" | "short storywriter" => {
            "short story writer".into()
        }
        _ => words,
    }
}

pub fn occupations(values: &[String]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for value in values.iter().flat_map(|value| value.split(['/', ',', ';'])) {
        let name = occupation(value);
        if !name.is_empty() && !found.contains(&name) {
            found.push(name);
        }
    }
    found.truncate(MAX_OCCUPATIONS);
    found
}

fn name_key(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    words.sort_unstable();
    words.join(" ")
}

pub fn aliases(name: &str, names: &[String], pseudonyms: &[String]) -> Vec<String> {
    let mut seen = vec![name_key(name)];
    let mut found = Vec::new();
    let marked = pseudonyms.iter().map(|alias| (alias, " (pseudonym)"));
    for (alias, mark) in names.iter().map(|alias| (alias, "")).chain(marked) {
        let squeezed = alias.contains(',') && !alias.contains(", ");
        let junk = squeezed
            || alias.contains(['/', '\\', '@'])
            || alias.chars().any(|c| c.is_ascii_digit());
        let key = name_key(alias);
        if junk || key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        found.push(format!("{alias}{mark}"));
    }
    found
}

pub fn path(data: &Path) -> Option<PathBuf> {
    match std::env::var("SHELF_LAB") {
        Ok(value) if value.is_empty() => None,
        Ok(value) => Some(PathBuf::from(value)),
        Err(_) => Some(data.join("lab").join("extended.jsonl")),
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

pub fn load(path: &Path) -> Option<Lab> {
    let file = std::fs::File::open(path).ok()?;
    Some(Lab::read(std::io::BufReader::new(file)))
}

pub async fn keep_current(app: std::sync::Arc<crate::App>, path: PathBuf) {
    let mut seen = None;
    loop {
        let current = modified(&path);
        if current != seen {
            seen = current;
            let reading = path.clone();
            let loaded = tokio::task::spawn_blocking(move || load(&reading)).await;
            app.replace_lab(loaded.ok().flatten().unwrap_or_default());
        }
        tokio::time::sleep(CHECK).await;
    }
}
