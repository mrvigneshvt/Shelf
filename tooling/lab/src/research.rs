use crate::db::{Db, Fact, Run, Target};
use crate::parse::{self, Raw};
use crate::web::{Web, host};
use crate::wikidata;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

mod facts;
mod series;

pub use facts::*;
pub use series::series_summary;

pub const SHELF: &str = "https://shlf.bid";
pub const VERSION: i64 = 8;
pub const LANGUAGES: [&str; 8] = ["en", "de", "fr", "es", "it", "nl", "pt", "pl"];
const POPULAR_READERS: i64 = 300;

pub const TONES: [&str; 12] = [
    "dark",
    "hopeful",
    "funny",
    "emotional",
    "tense",
    "mysterious",
    "adventurous",
    "romantic",
    "reflective",
    "lighthearted",
    "challenging",
    "inspiring",
];

pub const CONTENT: [&str; 8] = [
    "violence",
    "sexual-content",
    "strong-language",
    "drug-use",
    "abuse",
    "self-harm",
    "death",
    "war",
];

pub const THEMES: [&str; 40] = [
    "coming-of-age",
    "family",
    "friendship",
    "love",
    "loss-and-grief",
    "identity",
    "power-and-politics",
    "war",
    "survival",
    "revenge",
    "justice",
    "crime-and-punishment",
    "faith-and-religion",
    "morality",
    "freedom",
    "oppression",
    "class-and-society",
    "race-and-racism",
    "gender",
    "colonialism",
    "migration",
    "nature-and-environment",
    "technology",
    "artificial-intelligence",
    "space-exploration",
    "time-travel",
    "magic",
    "mythology",
    "quest-and-adventure",
    "good-versus-evil",
    "mental-health",
    "illness-and-death",
    "memory",
    "isolation",
    "ambition",
    "betrayal",
    "redemption",
    "art-and-creativity",
    "education",
    "humor-and-satire",
];

pub fn normalize(text: &str) -> String {
    let mapped: String = text
        .chars()
        .map(|character| if character.is_alphanumeric() { character } else { ' ' })
        .collect::<String>()
        .to_lowercase();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn title_key(title: &str) -> String {
    let main = title.split([':', '(', '[']).next().unwrap_or(title);
    normalize(main)
}

pub fn slug(text: &str) -> String {
    normalize(text).replace(' ', "-")
}

pub fn plain(text: &str) -> bool {
    let lower = text.to_lowercase();
    let debris =
        matches!(lower.trim_matches(['.', '…', ' ']), "more" | "less" | "show more");
    !debris
        && lower.chars().any(char::is_alphanumeric)
        && !["http", "www.", "://", "@", "<", ">", "{", "}", "`"]
            .iter()
            .any(|bad| lower.contains(bad))
}

pub struct Context {
    pub kind: String,
    pub label: String,
    pub catalogue: Value,
    pub author: Option<(String, String)>,
    pub author_item: Option<String>,
    pub item: Option<String>,
}

fn wikidata_id(record: &Value) -> Option<String> {
    record["identifiers"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|identifier| identifier.strip_prefix("wikidata:").map(String::from))
}

fn catalogue_titles(work: &Value) -> Vec<String> {
    let mut titles = vec![];
    for key in ["title", "original_title"] {
        if let Some(title) = work[key].as_str() {
            titles.push(title.to_string());
        }
    }
    for entry in work["languages"].as_array().into_iter().flatten() {
        if let Some(title) = entry["title"].as_str() {
            titles.push(title.to_string());
        }
    }
    titles
}

pub async fn context(db: &Db, web: &Web, target: &Target) -> Option<Context> {
    let id = &target.id;
    if target.kind == "author" {
        let author = web.json(&format!("{SHELF}/api/v1/authors/{id}")).await?;
        let name = author["name"].as_str()?.to_string();
        let item = wikidata_id(&author);
        return Some(Context {
            kind: "author".into(),
            label: name.clone(),
            catalogue: author,
            author: Some((id.clone(), name)),
            author_item: item.clone(),
            item,
        });
    }
    let work = web.json(&format!("{SHELF}/api/v1/works/{id}")).await?;
    let title = work["title"].as_str()?.to_string();
    let author = work["authors"].get(0).and_then(|author| {
        Some((author["id"].as_i64()?.to_string(), author["name"].as_str()?.to_string()))
    });
    let author_item = match &author {
        Some((author_id, _)) => {
            let record = web.json(&format!("{SHELF}/api/v1/authors/{author_id}")).await;
            record.as_ref().and_then(wikidata_id)
        }
        None => None,
    };
    let item = wikidata::work_by_ol(db, &format!("OL{id}W")).or_else(|| {
        let author_item = author_item.as_deref()?;
        wikidata::work_by_title(db, author_item, &catalogue_titles(&work))
    });
    Some(Context {
        kind: "work".into(),
        label: title,
        catalogue: work,
        author,
        author_item,
        item,
    })
}

fn run_parser(name: &str, body: &str) -> Vec<Raw> {
    match name {
        "goodreads-book" => parse::goodreads_book(body),
        "goodreads-author" => parse::goodreads_author(body),
        "isfdb-title" => parse::isfdb_title(body),
        "isfdb-author" => parse::isfdb_author(body),
        "fantlab" => parse::fantlab_work(body),
        "doesthedogdie" => parse::doesthedogdie(body),
        "commonsense" => parse::commonsense(body),
        "gradesaver" => parse::gradesaver_characters(body),
        "litcharts" => parse::litcharts_themes(body),
        other => [
            crate::extra::parse,
            crate::more::parse,
            crate::further::parse,
            crate::leads::parse,
        ]
        .iter()
        .map(|parse| parse(other, body))
        .find(|found| !found.is_empty())
        .unwrap_or_default(),
    }
}

fn sources() -> Vec<(&'static str, Option<&'static str>, &'static str, &'static str)> {
    let extra = crate::extra::SOURCES
        .iter()
        .map(|source| (source.name, source.property, source.url, source.kind));
    let more = crate::more::SOURCES
        .iter()
        .map(|source| (source.name, source.property, source.url, source.kind));
    let further = crate::further::SOURCES
        .iter()
        .map(|source| (source.name, source.property, source.url, source.kind));
    let leads = crate::leads::SOURCES
        .iter()
        .map(|source| (source.name, source.property, source.url, source.kind));
    extra.chain(more).chain(further).chain(leads).collect()
}

pub struct Visit {
    pub url: String,
    pub parser: &'static str,
    pub search: Option<&'static str>,
}

fn visit(url: String, parser: &'static str) -> Visit {
    Visit { url, parser, search: None }
}

fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

fn has_tag(work: &Value, wanted: &[&str]) -> bool {
    work["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|tag| tag["slug"].as_str().is_some_and(|slug| wanted.contains(&slug)))
}

fn id_sources(db: &Db, context: &Context) -> Vec<Visit> {
    let Some(item) = context.item.as_deref() else { return Vec::new() };
    sources()
        .into_iter()
        .filter(|(_, _, _, kind)| *kind == context.kind)
        .filter_map(|(name, property, url, _)| {
            let (id, _) = wikidata::values(db, item, property?).into_iter().next()?;
            Some(visit(url.replace("{id}", &id), name))
        })
        .collect()
}

pub fn plan(db: &Db, context: &Context) -> Vec<Visit> {
    let links: HashMap<String, String> = context
        .item
        .as_deref()
        .map(|item| wikidata::links(db, item))
        .unwrap_or_default()
        .into_iter()
        .collect();
    let mut visits = id_sources(db, context);
    if context.kind == "author" {
        if let Some(id) = links.get("goodreads_author") {
            let url = format!("https://www.goodreads.com/author/show/{id}");
            visits.push(visit(url, "goodreads-author"));
        }
        if let Some(id) = links.get("isfdb_author") {
            let url = format!("https://www.isfdb.org/cgi-bin/ea.cgi?{id}");
            visits.push(visit(url, "isfdb-author"));
        }
        return visits;
    }
    let work = &context.catalogue;
    let title = context.label.as_str();
    let author = context.author.as_ref().map_or("", |(_, name)| name.as_str());
    match links.get("goodreads") {
        Some(id) => visits.push(visit(
            format!("https://www.goodreads.com/work/best_book/{id}"),
            "goodreads-book",
        )),
        None => visits.push(Visit {
            url: format!(
                "https://www.goodreads.com/search?q={}",
                encode(&format!("{title} {author}"))
            ),
            parser: "goodreads-book",
            search: Some("/book/show/"),
        }),
    }
    if let Some(id) = links.get("isfdb") {
        visits.push(visit(
            format!("https://www.isfdb.org/cgi-bin/title.cgi?{id}"),
            "isfdb-title",
        ));
    }
    if let Some(id) = links.get("fantlab") {
        visits
            .push(visit(format!("https://api.fantlab.ru/work/{id}/extended"), "fantlab"));
    }
    if let Some(id) = links.get("doesthedogdie") {
        visits.push(visit(
            format!("https://www.doesthedogdie.com/media/{id}"),
            "doesthedogdie",
        ));
    }
    let young =
        has_tag(work, &["childrens", "young-adult", "middle-grade", "picture-book"]);
    if young {
        visits.push(Visit {
            url: format!("https://www.commonsensemedia.org/search/{}", encode(title)),
            parser: "commonsense",
            search: Some("/book-reviews/"),
        });
    }
    let readers = work["stats"]["readers"].as_i64().unwrap_or(0);
    if readers >= POPULAR_READERS || has_tag(work, &["classics", "acclaimed"]) {
        let key = slug(&title_key(title));
        visits.push(visit(
            format!("https://www.gradesaver.com/{key}/study-guide/character-list"),
            "gradesaver",
        ));
        visits.push(visit(
            format!("https://www.litcharts.com/lit/{key}/themes"),
            "litcharts",
        ));
    }
    visits.push(visit(
        format!("https://hardcover.app/books/{}", slug(&title_key(title))),
        "hardcover",
    ));
    visits
}

pub fn missing_languages(context: &Context) -> Vec<&'static str> {
    let key = if context.kind == "author" { "bio" } else { "descriptions" };
    let present: HashSet<String> = match context.catalogue[key].as_array() {
        Some(all) => all
            .iter()
            .filter_map(|description| description["language"].as_str().map(String::from))
            .collect(),
        None if context.catalogue[key].as_str().is_some_and(|bio| !bio.is_empty()) => {
            HashSet::from(["en".to_string()])
        }
        None => HashSet::new(),
    };
    LANGUAGES.into_iter().filter(|language| !present.contains(*language)).collect()
}

async fn gather(db: &Db, web: &Web, visits: &[Visit], want: &str) -> Vec<(Raw, String)> {
    let fetches = visits.iter().map(|visit| async move {
        let mut url = visit.url.clone();
        if let Some(pattern) = visit.search {
            url = web.links(&url, pattern, want).await.into_iter().next()?;
        }
        let key = format!("{}:{VERSION}:{url}", visit.parser);
        if let Some(cached) = db.page(&key, 30 * 86400) {
            let raws: Vec<Raw> = serde_json::from_str(&cached).unwrap_or_default();
            return Some((raws, url));
        }
        let body = web.html(&url).await?;
        let raws = run_parser(visit.parser, &body);
        db.store_page(&key, &serde_json::to_string(&raws).unwrap_or_default());
        Some((raws, url))
    });
    futures::future::join_all(fetches)
        .await
        .into_iter()
        .flatten()
        .flat_map(|(raws, url)| raws.into_iter().map(move |raw| (raw, url.clone())))
        .collect()
}

fn vocabulary(field: &str, tags: &[String]) -> Vec<String> {
    match field {
        "tag" => tags.to_vec(),
        "theme" => THEMES.map(String::from).to_vec(),
        "tone" => TONES.map(String::from).to_vec(),
        "content_note" => CONTENT.map(String::from).to_vec(),
        _ => Vec::new(),
    }
}

fn audience(age: i64) -> &'static str {
    match age {
        ..9 => "children",
        9..13 => "middle-grade",
        13..17 => "young-adult",
        _ => "adult",
    }
}

fn plain_raw(field: &str, value: &str) -> Raw {
    Raw::new(field, value, "", None)
}

const SUMMARY_CHARS: usize = 600;

pub fn lead(extract: &str) -> Option<String> {
    let mut text = String::new();
    for sentence in extract.split_inclusive(". ") {
        if text.len() + sentence.len() > SUMMARY_CHARS {
            break;
        }
        text.push_str(sentence);
    }
    let text = text.trim().to_string();
    (text.len() >= 40 && plain(&text)).then_some(text)
}

pub fn summary_lead(summary: &Value) -> Option<String> {
    if summary["type"] == "disambiguation" {
        return None;
    }
    lead(summary["extract"].as_str()?)
}

async fn wikipedia_text(
    web: &Web,
    language: &str,
    title: &str,
) -> Option<(String, String)> {
    let page = encode(&title.replace(' ', "_"));
    let url = format!("https://{language}.wikipedia.org/api/rest_v1/page/summary/{page}");
    let summary = web.json(&url).await?;
    let text = summary_lead(&summary)?;
    let link = summary["content_urls"]["desktop"]["page"].as_str().unwrap_or(&url);
    Some((text, link.to_string()))
}

async fn wikipedia_texts(web: &Web, context: &Context) -> Vec<Fact> {
    let missing = missing_languages(context);
    let Some(item) = context.item.as_deref().filter(|_| !missing.is_empty()) else {
        return Vec::new();
    };
    let url = format!("https://www.wikidata.org/wiki/Special:EntityData/{item}.json");
    let Some(entity) = web.json(&url).await else { return Vec::new() };
    let Some(sitelinks) = entity["entities"]
        .as_object()
        .and_then(|entities| entities.values().next())
        .map(|entity| entity["sitelinks"].clone())
    else {
        return Vec::new();
    };
    let field = if context.kind == "author" { "bio" } else { "summary" };
    let mut facts = Vec::new();
    for language in missing {
        let Some(title) = sitelinks[format!("{language}wiki")]["title"].as_str() else {
            continue;
        };
        let Some((text, link)) = wikipedia_text(web, language, title).await else {
            continue;
        };
        facts.push(Fact {
            field: field.into(),
            value: text,
            detail: String::new(),
            year: None,
            language: language.into(),
            confirmed: true,
            evidence: json!([{"url": link, "quote": ""}]).to_string(),
        });
    }
    facts
}

fn wikidata_url(item: &str) -> String {
    format!("https://www.wikidata.org/wiki/{item}")
}

fn wikidata_raws(db: &Db, context: &Context) -> Vec<(Raw, String)> {
    let Some(item) = &context.item else { return Vec::new() };
    let url = format!("https://www.wikidata.org/wiki/{item}");
    wikidata::facts(db, item, &context.kind)
        .into_iter()
        .map(|raw| (raw, url.clone()))
        .collect()
}

pub fn match_key(title: &str) -> String {
    let key = title_key(title);
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = key.strip_prefix(article) {
            return rest.into();
        }
    }
    key
}

async fn catalogue_of_author(
    web: &Web,
    author: &str,
) -> (HashSet<String>, HashSet<String>) {
    let (mut titles, mut ids) = (HashSet::new(), HashSet::new());
    for page in 1..=20 {
        let url = format!("{SHELF}/api/v1/authors/{author}/works?page={page}&limit=50");
        let Some(list) = web.json(&url).await else { break };
        for work in list["results"].as_array().into_iter().flatten() {
            if let Some(title) = work["title"].as_str() {
                titles.insert(match_key(title));
            }
            if let Some(id) = work["id"].as_i64() {
                ids.insert(format!("OL{id}W"));
            }
        }
        if list["more"].as_bool() != Some(true) {
            break;
        }
    }
    (titles, ids)
}

const EDITIONS: [&str; 3] = ["Q3331189", "Q122731938", "Q1279564"];

fn standalone_english_work(db: &Db, item: &str) -> bool {
    let edition = wikidata::values(db, item, "P31")
        .iter()
        .any(|(class, _)| EDITIONS.contains(&class.as_str()));
    let english = db
        .connection()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM wd_label WHERE item = ?1
             AND language IN ('en', 'mul'))",
            [item],
            |row| row.get(0),
        )
        .unwrap_or(false);
    !edition && english
}

async fn searchable_in_catalogue(web: &Web, title: &str, author: &str) -> bool {
    let query = format!("{} {author}", title_key(title));
    let url = format!("{SHELF}/api/v1/search?q={}&limit=10", encode(&query));
    let Some(found) = web.json(&url).await else { return true };
    let wanted = HashSet::from([match_key(title)]);
    found["results"].as_array().into_iter().flatten().any(|work| {
        work["title"].as_str().is_some_and(|known| {
            match_key(known) == match_key(title) || covered(&wanted, known)
        })
    })
}

const SHORT_FORMS: [&str; 5] = ["Q49084", "Q5185279", "Q35760", "Q1371849", "Q482"];

const BOOK_FORMS: [&str; 5] = ["Q7725634", "Q8261", "Q571", "Q47461344", "Q149537"];

pub fn short_form(db: &Db, item: &str) -> bool {
    let classes = ["P31", "P7937", "P136"].into_iter().flat_map(|property| {
        wikidata::values(db, item, property).into_iter().map(|(class, _)| class)
    });
    let classes: Vec<String> = classes.collect();
    let book = classes.iter().any(|class| BOOK_FORMS.contains(&class.as_str()));
    !book || classes.iter().any(|class| SHORT_FORMS.contains(&class.as_str()))
}

fn notable(db: &Db, item: &str) -> bool {
    ["enwiki", "P8383"]
        .iter()
        .all(|property| !wikidata::values(db, item, property).is_empty())
}

const COMPANIONS: [&str; 9] = [
    "guide",
    "companion",
    "handbook",
    "box set",
    "boxed set",
    "collection",
    "omnibus",
    "coloring",
    "journal",
];

fn distance(left: &str, right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut row: Vec<usize> = (0..=right.len()).collect();
    for (index, letter) in left.chars().enumerate() {
        let mut previous = row[0];
        row[0] = index + 1;
        for (column, other) in right.iter().enumerate() {
            let replaced = previous + usize::from(letter != *other);
            previous = row[column + 1];
            row[column + 1] = replaced.min(previous + 1).min(row[column] + 1);
        }
    }
    row[right.len()]
}

pub fn covered(titles: &HashSet<String>, title: &str) -> bool {
    let wanted = match_key(title);
    let key = format!(" {wanted} ");
    let lower = title.to_lowercase();
    COMPANIONS.iter().any(|word| lower.contains(word))
        || titles.iter().any(|known| {
            known.len() >= 4 && key.contains(&format!(" {known} "))
                || known.len() >= 6 && distance(known, &wanted) <= 2
        })
}

async fn missing_works(db: &Db, web: &Web, context: &Context) -> Vec<Fact> {
    let (Some(item), Some((author, _))) = (&context.author_item, &context.author) else {
        return Vec::new();
    };
    if context.kind != "author" {
        return Vec::new();
    }
    let (titles, ids) = catalogue_of_author(web, author).await;
    let name = context.author.as_ref().map_or("", |(_, name)| name.as_str());
    let mut seen = HashSet::new();
    let candidates: Vec<(String, String, Option<i64>)> = wikidata::works_of(db, item)
        .into_iter()
        .filter(|(work, _, _)| {
            let linked = wikidata::values(db, work, "P648");
            !linked.iter().any(|(ol, _)| ids.contains(ol))
        })
        .filter(|(work, _, _)| standalone_english_work(db, work))
        .filter(|(work, _, _)| notable(db, work))
        .filter(|(work, _, _)| !short_form(db, work))
        .filter(|(_, title, _)| !covered(&titles, title))
        .filter(|(_, title, _)| seen.insert(match_key(title)))
        .collect();
    let mut missing = Vec::new();
    for (work, title, year) in candidates {
        if !searchable_in_catalogue(web, &title, name).await {
            missing.push((work, title, year));
        }
    }
    missing
        .into_iter()
        .map(|(work, title, year)| Fact {
            field: "missing_work".into(),
            value: title,
            detail: String::new(),
            year,
            language: String::new(),
            confirmed: true,
            evidence: json!([{"url": wikidata_url(&work), "quote": ""}]).to_string(),
        })
        .collect()
}

pub async fn research(
    db: &Db,
    web: &Web,
    tags: &[String],
    target: &Target,
) -> Result<Vec<Fact>, String> {
    let clock = std::time::Instant::now();
    let context = context(db, web, target).await.ok_or("catalogue record not found")?;
    db.rename(&target.kind, &target.id, &context.label);
    db.link(&target.kind, &target.id, context.item.as_deref());
    let visits = plan(db, &context);
    let want = format!(
        "{} {}",
        context.label,
        context.author.as_ref().map_or("", |(_, name)| name.as_str())
    );
    let mut raws = wikidata_raws(db, &context);
    raws.extend(gather(db, web, &visits, &want).await);
    let fetched = clock.elapsed().as_secs_f32();
    let unknown = unknown_labels(&raws, &db.labels());
    map_labels(db, tags, &unknown);
    let raws = resolve(raws, &db.labels());
    let mut facts: Vec<Fact> = single_values(merge(raws))
        .into_iter()
        .filter(|fact| !known(&context, fact) && !in_wikidata(fact))
        .collect();
    let summaries = wikipedia_texts(web, &context).await;
    let mut volume = match target.kind.as_str() {
        "work" => series::series_summaries(db, web, &context, target).await,
        _ => Vec::new(),
    };
    let has = |language: &str| summaries.iter().any(|fact| fact.language == language);
    volume.retain(|fact| !has(&fact.language));
    facts.extend(summaries);
    facts.extend(volume);
    facts.extend(missing_works(db, web, &context).await);
    let run = Run {
        sources: visits.len(),
        proposed: unknown.len(),
        kept: facts.len(),
        cost: 0.0,
        note: String::new(),
    };
    eprintln!(
        "{} {} {}: {} visits in {fetched:.1}s, {} new labels, {} facts, \
         {:.1}s",
        target.kind,
        target.id,
        if context.item.is_some() { "linked" } else { "unlinked" },
        visits.len(),
        unknown.len(),
        facts.len(),
        clock.elapsed().as_secs_f32()
    );
    db.save(&target.kind, &target.id, &facts, &run);
    if let ("work", Some((id, name))) = (context.kind.as_str(), &context.author) {
        db.enqueue("author", id, name, db.priority(&target.kind, &target.id) - 1);
    }
    Ok(facts)
}
