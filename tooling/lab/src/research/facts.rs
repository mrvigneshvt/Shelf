use super::*;

pub fn resolve(
    raws: Vec<(Raw, String)>,
    labels: &HashMap<(String, String), (String, String)>,
) -> Vec<(Raw, String)> {
    raws.into_iter()
        .filter_map(|(raw, url)| match raw.field.as_str() {
            "label" => {
                let (field, value) =
                    labels.get(&(raw.detail.clone(), normalize(&raw.value)))?;
                (field != "none").then(|| (plain_raw(field, value), url))
            }
            "age" => {
                let age: i64 = raw.value.parse().ok()?;
                Some((plain_raw("audience", audience(age)), url))
            }
            _ => Some((raw, url)),
        })
        .collect()
}

pub fn unknown_labels(
    raws: &[(Raw, String)],
    labels: &HashMap<(String, String), (String, String)>,
) -> Vec<(String, String)> {
    let mut unknown: Vec<(String, String)> = raws
        .iter()
        .filter(|(raw, _)| raw.field == "label")
        .map(|(raw, _)| (raw.detail.clone(), raw.value.clone()))
        .filter(|(kind, value)| !labels.contains_key(&(kind.clone(), normalize(value))))
        .collect();
    unknown.sort();
    unknown.dedup_by(|first, second| {
        first.0 == second.0 && normalize(&first.1) == normalize(&second.1)
    });
    unknown
}

const PEOPLE: [&str; 6] =
    ["translator", "illustrator", "main_character", "author", "influence", "pseudonym"];

fn without_brackets(text: &str) -> String {
    let mut plain = String::new();
    let mut depth = 0;
    for character in text.chars() {
        match character {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => plain.push(character),
            _ => {}
        }
    }
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn award_stem(name: &str) -> String {
    let main = name.split(" for ").next().unwrap_or(name);
    normalize(main)
        .split(' ')
        .filter(|word| {
            !matches!(*word, "award" | "awards" | "prize" | "premio" | "prix" | "the")
        })
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

fn language_code(code: &str) -> String {
    match code {
        "ee" => "et".into(),
        "by" => "be".into(),
        other => other.to_lowercase(),
    }
}

pub fn clean(mut raw: Raw) -> Raw {
    if PEOPLE.contains(&raw.field.as_str()) {
        raw.value = without_brackets(&raw.value);
    }
    if matches!(raw.field.as_str(), "translator" | "title_translation") {
        raw.detail = language_code(&raw.detail);
    }
    raw
}

fn merge_key(raw: &Raw) -> (String, String, String) {
    let year = raw.year.map(|year| year.to_string()).unwrap_or_default();
    match raw.field.as_str() {
        "award" => {
            (raw.field.clone(), award_stem(&raw.value), format!("{}{year}", raw.detail))
        }
        "title_translation" | "translator" | "adaptation" | "related_work" => {
            (raw.field.clone(), normalize(&raw.value), raw.detail.to_lowercase())
        }
        _ => (raw.field.clone(), normalize(&raw.value), String::new()),
    }
}

const SINGLE: [&str; 11] = [
    "born",
    "died",
    "birthplace",
    "deathplace",
    "nationality",
    "first_published",
    "original_title",
    "original_language",
    "page_count",
    "audience",
    "legal_name",
];

fn source_count(fact: &Fact) -> usize {
    fact.evidence.matches("\"url\"").count()
}

pub fn in_wikidata(fact: &Fact) -> bool {
    if fact.field != "missing_work" && fact.evidence.contains("wikidata.org") {
        return true;
    }
    let urls: Vec<Value> = serde_json::from_str(&fact.evidence).unwrap_or_default();
    !urls.is_empty()
        && urls.iter().all(|url| {
            url["url"].as_str().is_some_and(|url| url.contains("wikidata.org"))
        })
}

fn from_wikidata(fact: &Fact) -> bool {
    fact.evidence.contains("wikidata.org")
}

pub fn single_values(facts: Vec<Fact>) -> Vec<Fact> {
    let mut best: HashMap<String, usize> = HashMap::new();
    for (index, fact) in facts.iter().enumerate() {
        if !SINGLE.contains(&fact.field.as_str()) {
            continue;
        }
        let better = |current: &Fact| {
            (from_wikidata(fact), source_count(fact))
                > (from_wikidata(current), source_count(current))
        };
        match best.get(&fact.field) {
            Some(&current) if !better(&facts[current]) => {}
            _ => {
                best.insert(fact.field.clone(), index);
            }
        }
    }
    facts
        .into_iter()
        .enumerate()
        .filter(|(index, fact)| {
            !SINGLE.contains(&fact.field.as_str()) || best.get(&fact.field) == Some(index)
        })
        .map(|(_, fact)| fact)
        .collect()
}

const LOCAL_HOSTS: [&str; 7] = [
    "databazeknih.cz",
    "fantascienza.com",
    "lubimyczytac.pl",
    "lovelybooks.de",
    "hebban.nl",
    "perlentaucher.de",
    "fantlab.ru",
];

const ENGLISH_ONLY: [&str; 7] = [
    "occupation",
    "nationality",
    "birthplace",
    "deathplace",
    "education",
    "setting_place",
    "setting_period",
];

const NOT_CHARACTERS: [&str; 10] = [
    "e-text",
    "study guide",
    "quiz",
    "questions",
    "summary",
    "analysis",
    "essay",
    "themes",
    "quotes",
    "character list",
];

pub fn credible(raw: &Raw, url: &str) -> bool {
    let local = LOCAL_HOSTS.iter().any(|local| host(url).ends_with(local));
    if local && (ENGLISH_ONLY.contains(&raw.field.as_str()) || raw.field == "award") {
        return false;
    }
    if raw.field == "page_count" && raw.value == "0" {
        return false;
    }
    let lower = raw.value.to_lowercase();
    raw.field != "main_character"
        || !NOT_CHARACTERS.iter().any(|word| lower.contains(word))
}

pub fn merge(raws: Vec<(Raw, String)>) -> Vec<Fact> {
    let mut order: Vec<(String, String, String)> = Vec::new();
    let mut groups: HashMap<(String, String, String), (Raw, Vec<String>)> =
        HashMap::new();
    for (raw, url) in raws {
        if !credible(&raw, &url) {
            continue;
        }
        let raw = clean(raw);
        if raw.value.trim().is_empty() || !plain(&raw.value) {
            continue;
        }
        let key = merge_key(&raw);
        let entry = groups.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            (raw.clone(), Vec::new())
        });
        if entry.0.year.is_none() {
            entry.0.year = raw.year;
        }
        if entry.0.detail.is_empty() {
            entry.0.detail = raw.detail.clone();
        }
        if !entry.1.contains(&url) {
            entry.1.push(url);
        }
    }
    order
        .into_iter()
        .filter_map(|key| groups.remove(&key))
        .map(|(raw, urls)| {
            let hosts: HashSet<String> = urls.iter().map(|url| host(url)).collect();
            let evidence: Vec<Value> =
                urls.iter().map(|url| json!({"url": url, "quote": ""})).collect();
            Fact {
                field: raw.field,
                value: raw.value.trim().into(),
                detail: raw.detail.trim().into(),
                year: raw.year,
                language: raw.language,
                confirmed: hosts.len() >= 2,
                evidence: Value::Array(evidence).to_string(),
            }
        })
        .collect()
}

pub fn known(context: &Context, fact: &Fact) -> bool {
    let catalogue = &context.catalogue;
    let same = |value: &Value| {
        value.as_str().is_some_and(|text| normalize(text) == normalize(&fact.value))
    };
    let year = catalogue["year"].as_i64().or(catalogue["born"].as_i64());
    match fact.field.as_str() {
        "tag" | "genre" => catalogue["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|tag| same(&tag["slug"])),
        "original_title" => {
            same(&catalogue["original_title"]) || same(&catalogue["title"])
        }
        "first_published" => fact.year.is_some() && fact.year == year,
        "born" => {
            fact.year.is_some()
                && fact.year == catalogue["born"].as_i64()
                && fact.value.len() <= 4
        }
        "died" => {
            fact.year.is_some()
                && fact.year == catalogue["died"].as_i64()
                && fact.value.len() <= 4
        }
        "pseudonym" => catalogue["names"].as_array().into_iter().flatten().any(same),
        "title_translation" => catalogue["languages"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry["language"].as_str() == Some(fact.detail.as_str())),
        "illustrator" | "translator" => catalogue["contributors"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(catalogue["translators"].as_array().into_iter().flatten())
            .any(|person| same(&person["name"]) || same(person)),
        "description" | "notable_work" | "legal_name" => true,
        _ => false,
    }
}

const SYNONYMS: [(&str, &str); 31] = [
    ("humorous", "funny"),
    ("humor", "funny"),
    ("comedy", "funny"),
    ("hilarious", "funny"),
    ("sad", "emotional"),
    ("heartbreaking", "emotional"),
    ("moving", "emotional"),
    ("suspenseful", "tense"),
    ("thrilling", "tense"),
    ("adventure", "adventurous"),
    ("romance", "romantic"),
    ("light-hearted", "lighthearted"),
    ("uplifting", "inspiring"),
    ("thought-provoking", "reflective"),
    ("difficult", "challenging"),
    ("sex", "sexual-content"),
    ("profanity", "strong-language"),
    ("swearing", "strong-language"),
    ("drugs", "drug-use"),
    ("suicide", "self-harm"),
    ("rape", "abuse"),
    ("grief", "loss-and-grief"),
    ("ai", "artificial-intelligence"),
    ("politics", "power-and-politics"),
    ("religion", "faith-and-religion"),
    ("racism", "race-and-racism"),
    ("environment", "nature-and-environment"),
    ("satire", "humor-and-satire"),
    ("growing-up", "coming-of-age"),
    ("mental-illness", "mental-health"),
    ("space", "space-exploration"),
];

fn fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "mood" => &["tone", "theme"],
        "content" => &["content_note"],
        "theme" => &["theme", "tag"],
        _ => &["tag", "theme"],
    }
}

fn singular(word: &str) -> String {
    match word.strip_suffix("ies") {
        Some(stem) => format!("{stem}y"),
        None => word.strip_suffix('s').unwrap_or(word).to_string(),
    }
}

fn same_word(entry: &str, wanted: &str) -> bool {
    let wanted = singular(wanted);
    singular(entry) == wanted || entry.split("-and-").any(|part| singular(part) == wanted)
}

pub fn map_label(kind: &str, label: &str, tags: &[String]) -> (String, String) {
    let wanted = slug(label);
    let synonym = SYNONYMS.iter().find(|(word, _)| *word == wanted);
    let candidates: Vec<&str> = [Some(wanted.as_str()), synonym.map(|(_, value)| *value)]
        .into_iter()
        .flatten()
        .collect();
    fields(kind)
        .iter()
        .find_map(|field| {
            let words = vocabulary(field, tags);
            let entry = candidates.iter().find_map(|candidate| {
                words.iter().find(|entry| same_word(entry, candidate))
            })?;
            Some((field.to_string(), entry.clone()))
        })
        .unwrap_or(("none".into(), String::new()))
}

pub(super) fn map_labels(db: &Db, tags: &[String], unknown: &[(String, String)]) {
    for (kind, label) in unknown {
        let (field, value) = map_label(kind, label, tags);
        db.store_label(kind, &normalize(label), &field, &value);
    }
}
