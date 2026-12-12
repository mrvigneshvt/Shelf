use crate::db::{Db, Target};
use crate::parse::Raw;
use crate::research::normalize;
use crate::wikidata;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

const SINGLE: [&str; 9] = [
    "born",
    "died",
    "birthplace",
    "deathplace",
    "first_published",
    "original_title",
    "original_language",
    "page_count",
    "series",
];

const SITES: [(&str, &str); 37] = [
    ("babelio.com", "Babelio"),
    ("thestorygraph.com", "StoryGraph"),
    ("livelib.ru", "LiveLib"),
    ("senscritique.com", "SensCritique"),
    ("bedetheque.com", "Bédéthèque"),
    ("fancyclopedia.org", "Fancyclopedia"),
    ("reactormag.com", "Reactor"),
    ("fantasticfiction.com", "Fantastic Fiction"),
    ("runeberg.org", "Project Runeberg"),
    ("goodreads.com", "Goodreads"),
    ("isfdb.org", "ISFDB"),
    ("fantlab.ru", "FantLab"),
    ("hardcover.app", "Hardcover"),
    ("doesthedogdie.com", "Does the Dog Die"),
    ("commonsensemedia.org", "Common Sense Media"),
    ("gradesaver.com", "GradeSaver"),
    ("litcharts.com", "LitCharts"),
    ("librarything.com", "LibraryThing"),
    ("databazeknih.cz", "Databáze knih"),
    ("lubimyczytac.pl", "Lubimyczytać"),
    ("lovelybooks.de", "LovelyBooks"),
    ("hebban.nl", "Hebban"),
    ("perlentaucher.de", "Perlentaucher"),
    ("fantascienza.com", "Catalogo Vegetti"),
    ("sf-encyclopedia.com", "SF Encyclopedia"),
    ("sfadb.com", "SFADB"),
    ("litencyc.com", "Literary Encyclopedia"),
    ("tvtropes.org", "TV Tropes"),
    ("noosfere.org", "noosfere"),
    ("thehugoawards.org", "Hugo Awards"),
    ("thebookerprizes.com", "Booker Prizes"),
    ("nobelprize.org", "Nobel Prize"),
    ("en.wikipedia.org", "Wikipedia"),
    ("nationalbook.org", "National Book Foundation"),
    ("bookcritics.org", "National Book Critics Circle"),
    ("thecwa.co.uk", "Crime Writers' Association"),
    ("deutscher-buchpreis.de", "Deutscher Buchpreis"),
];

const WIKIDATA_LINKS: [(&str, &str); 25] = [
    ("P3631", "https://www.babelio.com/livres/wd/{id}"),
    ("P3630", "https://www.babelio.com/auteur/wd/{id}"),
    ("P14959", "https://app.thestorygraph.com/books/{id}"),
    ("P12430", "https://app.thestorygraph.com/authors/{id}"),
    ("P7836", "https://www.livelib.ru/author/{id}"),
    ("P14412", "https://www.senscritique.com/contact/wd/{id}"),
    ("P8619", "https://www.bedetheque.com/serie-{id}-BD-.html"),
    ("P5491", "https://www.bedetheque.com/auteur-{id}-BD-.html"),
    ("P9307", "https://fancyclopedia.org/{id}"),
    ("P5714", "https://reactormag.com/author/{id}/"),
    ("P5408", "https://www.fantasticfiction.com/{id}/"),
    ("P3154", "https://runeberg.org/authors/{id}.html"),
    ("goodreads", "https://www.goodreads.com/work/best_book/{id}"),
    ("isfdb", "https://www.isfdb.org/cgi-bin/title.cgi?{id}"),
    ("fantlab", "https://fantlab.ru/work{id}"),
    ("doesthedogdie", "https://www.doesthedogdie.com/media/{id}"),
    ("librarything", "https://www.librarything.com/work/{id}"),
    ("enwiki", "https://en.wikipedia.org/wiki/{id}"),
    ("tvtropes", "https://tvtropes.org/pmwiki/pmwiki.php/{id}"),
    ("goodreads_author", "https://www.goodreads.com/author/show/{id}"),
    ("isfdb_author", "https://www.isfdb.org/cgi-bin/ea.cgi?{id}"),
    ("sfe", "https://sf-encyclopedia.com/entry/{id}"),
    ("sfadb", "https://www.sfadb.com/{id}"),
    ("databazeknih", "https://www.databazeknih.cz/knihy/{id}"),
    ("databazeknih_author", "https://www.databazeknih.cz/autori/{id}"),
];

pub fn site(url: &str) -> Option<&'static str> {
    let host = crate::web::host(url);
    if host.ends_with("wikidata.org") {
        return None;
    }
    let found = SITES.iter().find(|(domain, _)| host.ends_with(domain));
    found.map(|(_, name)| *name)
}

pub fn readable(url: &str) -> String {
    match url.strip_prefix("https://api.fantlab.ru/work/") {
        Some(rest) => {
            format!("https://fantlab.ru/work{}", rest.trim_end_matches("/extended"))
        }
        None => url.to_string(),
    }
}

fn line(target: &Target, field: &str, value: &str, detail: &str, url: &str) -> Value {
    json!({"kind": target.kind, "id": target.id, "field": field, "value": value,
        "detail": detail, "language": "", "confirmed": true, "sources": [url]})
}

fn link_lines(target: &Target, urls: &[String]) -> Vec<Value> {
    let mut seen = HashSet::new();
    urls.iter()
        .filter_map(|url| Some((site(url)?, url)))
        .filter(|(name, _)| seen.insert(*name))
        .map(|(name, url)| line(target, "link", url, name, url))
        .collect()
}

fn wikidata_urls(db: &Db, item: &str) -> Vec<String> {
    let mut links = wikidata::links(db, item);
    let properties = WIKIDATA_LINKS.iter().filter(|(key, _)| key.starts_with('P'));
    for (property, _) in properties {
        let values = wikidata::values(db, item, property).into_iter();
        links.extend(values.map(|(value, _)| (property.to_string(), value)));
    }
    let encode = |id: &str| id.replace(' ', "_").replace(['"', '<', '>'], "");
    links
        .iter()
        .filter_map(|(kind, id)| {
            let (_, template) = WIKIDATA_LINKS.iter().find(|(known, _)| known == kind)?;
            Some(template.replace("{id}", &encode(id)))
        })
        .collect()
}

fn wikidata_lines(db: &Db, target: &Target, item: &str, lab: &[Value]) -> Vec<Value> {
    let url = format!("https://www.wikidata.org/wiki/{item}");
    let field_of = |fact: &Value| fact["field"].as_str().unwrap_or_default().to_string();
    let fields: HashSet<String> = lab.iter().map(field_of).collect();
    let known: HashSet<(String, String)> = lab
        .iter()
        .map(|fact| {
            (field_of(fact), normalize(fact["value"].as_str().unwrap_or_default()))
        })
        .collect();
    single_values(wikidata::facts(db, item, &target.kind))
        .into_iter()
        .filter(|raw| {
            !(SINGLE.contains(&raw.field.as_str()) && fields.contains(&raw.field))
        })
        .filter(|raw| !known.contains(&(raw.field.clone(), normalize(&raw.value))))
        .filter(|raw| raw.field != "label")
        .map(|raw| {
            let mut fact = line(target, &raw.field, &raw.value, &raw.detail, &url);
            fact["year"] = json!(raw.year);
            fact
        })
        .collect()
}

pub fn single_values(raws: Vec<Raw>) -> Vec<Raw> {
    let mut chosen: Vec<Raw> = Vec::new();
    for raw in raws {
        let single = SINGLE.contains(&raw.field.as_str());
        let taken = chosen.iter().position(|known| known.field == raw.field);
        let reused = |raw: &Raw| {
            chosen
                .iter()
                .any(|known| known.field != raw.field && known.value == raw.value)
        };
        match taken.filter(|_| single) {
            Some(index) if reused(&chosen[index]) && !reused(&raw) => chosen[index] = raw,
            Some(_) => {}
            None => chosen.push(raw),
        }
    }
    chosen
}

fn description_lines(db: &Db, target: &Target, item: &str, lab: &[Value]) -> Vec<Value> {
    let field = if target.kind == "author" { "bio" } else { "summary" };
    let covered: HashSet<&str> = lab
        .iter()
        .filter(|fact| fact["field"] == field)
        .filter_map(|fact| fact["language"].as_str())
        .collect();
    let url = format!("https://www.wikidata.org/wiki/{item}");
    let wanted =
        |language: &String| language != "mul" && !covered.contains(language.as_str());
    wikidata::descriptions(db, item)
        .into_iter()
        .filter(|(language, _)| wanted(language))
        .map(|(language, text)| {
            let mut fact = line(target, field, &text, "", &url);
            fact["language"] = json!(language);
            fact
        })
        .collect()
}

fn item_of(db: &Db, target: &Target, item: Option<String>) -> Option<String> {
    item.or_else(|| match target.kind.as_str() {
        "work" => wikidata::work_by_ol(db, &format!("OL{}W", target.id)),
        _ => None,
    })
}

pub fn dedupe(db: &Db) -> (i64, i64) {
    let before = db.count_facts();
    for (target, item) in db.exported() {
        let Some(item) = item_of(db, &target, item) else { continue };
        let known: HashSet<(String, String)> = wikidata::facts(db, &item, &target.kind)
            .into_iter()
            .map(|raw| (raw.field, normalize(&raw.value)))
            .collect();
        for (rowid, field, value) in db.fact_rows(&target.kind, &target.id) {
            if known.contains(&(field, normalize(&value))) {
                db.delete_fact(rowid);
            }
        }
    }
    (before, db.count_facts())
}

pub fn lines(db: &Db) -> Vec<Value> {
    let mut grouped: HashMap<(String, String), Vec<Value>> = HashMap::new();
    for fact in db.dump() {
        let key = (
            fact["kind"].as_str().unwrap_or_default().to_string(),
            fact["id"].as_str().unwrap_or_default().to_string(),
        );
        grouped.entry(key).or_default().push(fact);
    }
    let mut all = Vec::new();
    for (target, item) in db.exported() {
        let lab =
            grouped.remove(&(target.kind.clone(), target.id.clone())).unwrap_or_default();
        let item = item_of(db, &target, item);
        let mut urls =
            item.as_deref().map(|item| wikidata_urls(db, item)).unwrap_or_default();
        urls.extend(
            lab.iter()
                .flat_map(|fact| fact["sources"].as_array().cloned().unwrap_or_default())
                .filter_map(|url| url.as_str().map(readable)),
        );
        all.extend(link_lines(&target, &urls));
        let texts =
            item.as_deref().map(|item| description_lines(db, &target, item, &lab));
        let wikidata = item.map(|item| wikidata_lines(db, &target, &item, &lab));
        all.extend(lab);
        all.extend(wikidata.unwrap_or_default());
        all.extend(texts.unwrap_or_default());
    }
    for (kind, id, listing) in db.awards() {
        let target = Target { kind, id, label: String::new() };
        let mut fact =
            line(&target, "award", &listing.award, &listing.result, &listing.url);
        fact["year"] = json!(listing.year);
        all.push(fact);
        all.extend(link_lines(&target, &[listing.url]));
    }
    all.extend(db.prices().iter().map(price_line));
    all
}

pub fn price_line(price: &crate::prices::Price) -> Value {
    json!({"kind": "work", "id": price.work, "field": "price", "value": price.amount,
        "detail": price.currency, "store": price.store, "isbn": price.isbn,
        "fetched": price.fetched, "sources": [price.url]})
}

pub fn write(db: &Db, path: &str) -> std::io::Result<()> {
    let text: String = lines(db).iter().map(|line| format!("{line}\n")).collect();
    let temporary = format!("{path}.new");
    std::fs::write(&temporary, text)?;
    std::fs::rename(temporary, path)
}

pub async fn keep_writing(db: Arc<Db>, path: String) {
    loop {
        let writing = db.clone();
        let target = path.clone();
        let result = tokio::task::spawn_blocking(move || write(&writing, &target)).await;
        if let Ok(Err(error)) = result {
            eprintln!("lab export: {error}");
        }
        tokio::time::sleep(Duration::from_secs(900)).await;
    }
}
