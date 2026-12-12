use crate::db::{Db, Listing, Target};
use crate::research::{self, LANGUAGES, SHELF, match_key, normalize};
use crate::web::Web;
use crate::{export, lists, more, wikidata};
use serde_json::Value;
use std::env;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

const WEEK: Duration = Duration::from_secs(7 * 86400);
const LOW_WATER: i64 = 20;
const SEED_BATCH: usize = 100;
const FIRST_HUGO: i64 = 1953;
const FIRST_BOOKER: i64 = 1969;

pub struct Lab {
    pub db: Arc<Db>,
    pub web: Web,
    pub tags: Vec<String>,
    seeding: Mutex<()>,
}

pub fn setting(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.into())
}

async fn catalogue_tags(web: &Web) -> Vec<String> {
    loop {
        let list = web.json(&format!("{SHELF}/api/v1/tags")).await;
        let tags: Vec<String> = list
            .iter()
            .flat_map(|list| list["tags"].as_array().cloned().unwrap_or_default())
            .filter_map(|tag| tag["slug"].as_str().map(String::from))
            .collect();
        if !tags.is_empty() {
            return tags;
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

pub async fn lab() -> Lab {
    let db = Arc::new(Db::open(&setting("LAB_DB", "lab.db")));
    let web = Web::new();
    let tags = catalogue_tags(&web).await;
    Lab { db, web, tags, seeding: Mutex::new(()) }
}

fn enqueue_page(lab: &Lab, works: &[Value], start: i64) -> usize {
    let mut added = 0;
    for (rank, work) in works.iter().enumerate() {
        let (Some(id), Some(title)) = (work["id"].as_i64(), work["title"].as_str())
        else {
            continue;
        };
        let id = id.to_string();
        if lab.db.label("work", &id).is_some() {
            continue;
        }
        lab.db.enqueue("work", &id, title, start - rank as i64 * 4);
        added += 1;
    }
    added
}

pub async fn seed(lab: &Lab, count: usize) -> usize {
    let mut added = 0;
    while added < count {
        let language = lab.db.state("seed_language") as usize % LANGUAGES.len();
        let page = lab.db.state("seed_page").max(1);
        let code = LANGUAGES[language];
        let url = format!("{SHELF}/api/v1/catalogue/{code}?page={page}&limit=50");
        let Some(list) = lab.web.json(&url).await else { break };
        let works = list["results"].as_array().cloned().unwrap_or_default();
        added += enqueue_page(lab, &works, lab.db.priority_floor());
        if list["more"].as_bool() == Some(true) {
            lab.db.set_state("seed_page", page + 1);
            continue;
        }
        lab.db.set_state("seed_page", 1);
        lab.db.set_state("seed_language", language as i64 + 1);
        if language + 1 == LANGUAGES.len() {
            break;
        }
    }
    added
}

async fn top_up(lab: &Lab) {
    let Ok(_guard) = lab.seeding.try_lock() else { return };
    if lab.db.waiting() < LOW_WATER {
        seed(lab, SEED_BATCH).await;
    }
}

async fn work(lab: Arc<Lab>) {
    let pause = Duration::from_secs(setting("LAB_PAUSE", "2").parse().unwrap_or(2));
    loop {
        top_up(&lab).await;
        let Some(target) = lab.db.claim() else {
            tokio::time::sleep(Duration::from_secs(600)).await;
            continue;
        };
        let result = research::research(&lab.db, &lab.web, &lab.tags, &target).await;
        let Err(error) = result else {
            tokio::time::sleep(pause).await;
            continue;
        };
        eprintln!("lab {} {}: {error}", target.kind, target.id);
        let limited = error.to_lowercase().contains("limit");
        tokio::time::sleep(Duration::from_secs(if limited { 3600 } else { 30 })).await;
    }
}

fn list_urls() -> Vec<(&'static str, String)> {
    let year = 1970 + crate::db::now() / 31_556_952;
    let mut urls = lists::pages();
    for source in more::SOURCES.iter().filter(|source| source.kind == "list") {
        let first = match source.name {
            "Hugo Awards" => FIRST_HUGO,
            "Booker Prize" => FIRST_BOOKER,
            _ => year,
        };
        for wanted in first..=year {
            urls.push((source.name, source.url.replace("{id}", &wanted.to_string())));
        }
    }
    urls.dedup();
    urls
}

fn more_entries(name: &str, body: &str, url: &str) -> Vec<Listing> {
    more::parse(name, body)
        .into_iter()
        .filter_map(|raw| {
            let (award, result) = raw.detail.rsplit_once(" (")?;
            let (title, author) = match name {
                "Nobel Prize in Literature" => (String::new(), raw.value),
                _ => (raw.value, String::new()),
            };
            Some(Listing {
                award: award.to_string(),
                title,
                author,
                result: result.trim_end_matches(')').to_string(),
                year: raw.year,
                url: url.to_string(),
            })
        })
        .collect()
}

fn entries(name: &str, body: &str, url: &str) -> Vec<Listing> {
    if more::SOURCES.iter().any(|source| source.name == name) {
        return more_entries(name, body, url);
    }
    lists::parse(name, body)
        .into_iter()
        .map(|entry| Listing {
            award: entry.award,
            title: entry.title,
            author: entry.author,
            result: entry.result,
            year: entry.year,
            url: url.to_string(),
        })
        .collect()
}

fn same_name(left: &str, right: &str) -> bool {
    !left.is_empty() && normalize(left) == normalize(right)
}

pub fn author_match(results: &[Value], author: &str) -> Option<(String, String)> {
    results
        .iter()
        .flat_map(|work| work["authors"].as_array().cloned().unwrap_or_default())
        .find(|found| found["name"].as_str().is_some_and(|name| same_name(name, author)))
        .and_then(|found| Some(("author".into(), found["id"].as_i64()?.to_string())))
}

pub fn work_match(
    results: &[Value],
    title: &str,
    author: &str,
) -> Option<(String, String)> {
    let titled: Vec<&Value> = results
        .iter()
        .filter(|work| {
            work["title"]
                .as_str()
                .is_some_and(|known| match_key(known) == match_key(title))
        })
        .collect();
    let by_author = |work: &&Value| {
        work["authors"].as_array().into_iter().flatten().any(|found| {
            found["name"].as_str().is_some_and(|name| same_name(name, author))
        })
    };
    let chosen = match author.is_empty() {
        true if titled.len() == 1 => titled.first().copied(),
        true => None,
        false => titled.into_iter().find(by_author),
    };
    Some(("work".into(), chosen?["id"].as_i64()?.to_string()))
}

async fn find(web: &Web, title: &str, author: &str) -> Option<(String, String)> {
    let query = format!("{title} {author}");
    let query: String =
        url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    let found = web.json(&format!("{SHELF}/api/v1/search?q={query}&limit=10")).await?;
    let results = found["results"].as_array().cloned().unwrap_or_default();
    match title.is_empty() {
        true => author_match(&results, author),
        false => work_match(&results, title, author),
    }
}

pub async fn refresh_lists(db: &Db, web: &Web) {
    let mut listed = 0;
    for (name, url) in list_urls() {
        let Some(body) = web.html(&url).await else { continue };
        for listing in entries(name, &body, &url) {
            db.list(&listing);
            listed += 1;
        }
    }
    let mut matched = 0;
    for (title, author) in db.unmatched() {
        let found = find(web, &title, &author).await;
        matched += usize::from(found.is_some());
        let (kind, id) = found.unwrap_or(("none".into(), String::new()));
        db.matched(&title, &author, &kind, &id);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    eprintln!("lab lists: {listed} entries read, {matched} newly matched");
}

async fn refresh_wikidata(db: &Db) {
    match wikidata::load(db).await {
        Ok(rows) => eprintln!("lab wikidata: {rows} rows"),
        Err(error) => eprintln!("lab wikidata: {error}"),
    }
}

async fn weekly(lab: Arc<Lab>) {
    loop {
        let due =
            |key: &str| crate::db::now() - lab.db.state(key) > WEEK.as_secs() as i64;
        if due("wikidata_loaded") || !wikidata::loaded(&lab.db) {
            refresh_wikidata(&lab.db).await;
            lab.db.set_state("wikidata_loaded", crate::db::now());
        }
        if due("lists_loaded") {
            refresh_lists(&lab.db, &lab.web).await;
            lab.db.set_state("lists_loaded", crate::db::now());
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

pub async fn campaign() {
    let lab = Arc::new(lab().await);
    let cleaning = lab.db.clone();
    let counted = tokio::task::spawn_blocking(move || export::dedupe(&cleaning)).await;
    if let Ok((before, after)) = counted {
        eprintln!("lab facts: {before} before Wikidata dedupe, {after} after");
    }
    if let Ok(path) = env::var("LAB_EXPORT") {
        tokio::spawn(export::keep_writing(lab.db.clone(), path));
    }
    tokio::spawn(weekly(lab.clone()));
    tokio::spawn(crate::prices::keep_collecting(lab.clone()));
    let workers: usize = setting("LAB_PARALLEL", "2").parse().unwrap_or(2);
    for _ in 0..workers {
        tokio::spawn(work(lab.clone()));
    }
}

pub async fn run(lab: &Lab, target: Target) {
    let priority = lab.db.priority(&target.kind, &target.id);
    lab.db.enqueue(&target.kind, &target.id, &target.label, priority);
    match research::research(&lab.db, &lab.web, &lab.tags, &target).await {
        Ok(facts) => println!("{}", serde_json::to_string_pretty(&facts).expect("json")),
        Err(error) => eprintln!("{error}"),
    }
}
