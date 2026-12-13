//! Facts visitors add without an account. A fact is only taken when the page it cites
//! states it, and nothing that is known can be changed. `README.md` has the whole defence.

mod guard;
mod log;
mod page;
mod rules;

use crate::{Site, pages::SITE, shelf::Shelf};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::DefaultBodyLimit,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use guard::Guard;
use log::{Entry, random_hex};
pub use log::{facts, undo};
use page::{Page, Reader, Source};
use rules::{Edit, MAX_EDITS, MAX_SOURCES};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    env, fs,
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{Mutex, Notify, Semaphore},
    time::{MissedTickBehavior, interval},
};

pub const FILE: &str = "edits.jsonl";
/// Holds the SHA-256 of the key that editors need. Without this file nobody can edit.
const KEY: &str = "edits.key";
const GRACE: Duration = Duration::from_secs(7 * 86_400);
const READERS: usize = 4;
const MAX_BODY: usize = 16 << 10;
const RECENT: usize = 100;
const TOR_EXITS: &str = "https://check.torproject.org/torbulkexitlist";
const TOR_REFRESH: Duration = Duration::from_secs(1800);

pub struct Edits {
    guard: Guard,
    reader: Reader,
    places: Semaphore,
    writing: Mutex<()>,
    pub added: Notify,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    token: String,
    counter: u64,
    /// The batch as text, as the puzzle was solved for exactly these bytes.
    batch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    edits: Vec<Edit>,
}

type Refusal = (StatusCode, String);

pub fn router() -> Router {
    Router::new()
        .route("/edits", get(recent).post(submit))
        .route("/edits/challenge", get(challenge))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

impl Edits {
    pub fn new() -> Edits {
        Edits {
            guard: Guard::new(),
            reader: Reader::new(),
            places: Semaphore::new(READERS),
            writing: Mutex::default(),
            added: Notify::new(),
        }
    }
}

/// Keeps the list of Tor exits. Without one nobody can edit.
pub async fn keep_exits(site: Arc<Site>) {
    let mut refresh = interval(TOR_REFRESH);
    refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        refresh.tick().await;
        if let Some(lines) = site.edits.reader.lines(TOR_EXITS).await {
            site.edits.guard.know_exits(&lines);
        }
    }
}

fn refuse(status: StatusCode, reason: &str) -> Refusal {
    (status, reason.to_string())
}

fn answer(status: StatusCode, body: serde_json::Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn refused((status, reason): Refusal) -> Response {
    answer(status, json!({ "errors": [{ "message": reason }] }))
}

fn has_key(site: &Site, headers: &HeaderMap) -> bool {
    let wanted = fs::read_to_string(site.directories.data.join(KEY)).unwrap_or_default();
    let given = headers.get(header::AUTHORIZATION).and_then(|key| key.to_str().ok());
    let given = given.and_then(|key| key.strip_prefix("Bearer ")).unwrap_or_default();
    !given.is_empty() && guard::hex(&Sha256::digest(given)) == wanted.trim()
}

fn network(site: &Site, headers: &HeaderMap) -> Result<String, Refusal> {
    if !has_key(site, headers) {
        return Err(refuse(StatusCode::FORBIDDEN, "Editing is closed for now."));
    }
    let given = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let address = given("x-visitor-address").unwrap_or_default();
    let country = given("cf-ipcountry").unwrap_or_default();
    let network = site.edits.guard.network(address, country);
    let reason = "Editing is not available from this network or over Tor.";
    network.ok_or_else(|| refuse(StatusCode::FORBIDDEN, reason))
}

async fn challenge(
    Extension(site): Extension<Arc<Site>>,
    headers: HeaderMap,
) -> Response {
    match network(&site, &headers) {
        Ok(network) => {
            let (token, bits) = site.edits.guard.challenge(&network);
            answer(StatusCode::OK, json!({ "token": token, "bits": bits }))
        }
        Err(refusal) => refused(refusal),
    }
}

async fn recent(Extension(site): Extension<Arc<Site>>, headers: HeaderMap) -> Response {
    if !has_key(&site, &headers) {
        return refused(refuse(StatusCode::FORBIDDEN, "Editing is closed for now."));
    }
    let mut entries = log::entries(&site.directories.data.join(FILE));
    entries.reverse();
    entries.truncate(RECENT);
    answer(StatusCode::OK, json!({ "edits": entries }))
}

async fn submit(
    Extension(site): Extension<Arc<Site>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match accept(&site, &headers, &body).await {
        Ok(response) | Err(response) => response,
    }
}

async fn accept(
    site: &Arc<Site>,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Response, Response> {
    let given = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let is_own = given(header::ORIGIN) == Some(SITE)
        && given(header::CONTENT_TYPE) == Some("application/json");
    if !is_own {
        let reason = "Edits are only taken from the editor on shlf.bid.";
        return Err(refused(refuse(StatusCode::FORBIDDEN, reason)));
    }
    let network = network(site, headers).map_err(refused)?;
    let edits = &site.edits;
    let invalid = || refused(refuse(StatusCode::BAD_REQUEST, "This is not a batch."));
    let submission: Submission = serde_json::from_slice(body).map_err(|_| invalid())?;
    let solved = edits.guard.redeem(&network, &submission.token, &{
        guard::solution(&submission.token, &submission.batch, submission.counter)
    });
    if !solved {
        let reason = "The check of your browser has expired, please send again.";
        return Err(refused(refuse(StatusCode::FORBIDDEN, reason)));
    }
    let batch: Batch = serde_json::from_str(&submission.batch).map_err(|_| invalid())?;
    let sources: BTreeSet<&str> =
        batch.edits.iter().map(|edit| edit.source.as_str()).collect();
    let is_small = (1..=MAX_EDITS).contains(&batch.edits.len());
    if !is_small || sources.len() > MAX_SOURCES {
        let reason =
            format!("A batch has up to {MAX_EDITS} facts, {MAX_SOURCES} sources.");
        return Err(refused((StatusCode::BAD_REQUEST, reason)));
    }
    let Some(shelf) = site.shelf.load_full() else {
        let reason = "The catalogue is loading, try again in a minute.";
        return Err(refused(refuse(StatusCode::SERVICE_UNAVAILABLE, reason)));
    };
    let targets = checked(&shelf, &batch.edits).map_err(flawed)?;

    if !edits.guard.may_read(&network, sources.len() as u32) {
        let reason = "That is enough for now, please come back tomorrow.";
        return Err(refused(refuse(StatusCode::TOO_MANY_REQUESTS, reason)));
    }
    let Ok(_place) = edits.places.try_acquire() else {
        let reason = "Many people are editing right now, try again in a minute.";
        return Err(refused(refuse(StatusCode::SERVICE_UNAVAILABLE, reason)));
    };
    let mut pages = HashMap::new();
    for address in sources {
        let source = Source::parse(address).expect("sources are checked");
        pages.insert(address, edits.reader.read(&source).await);
    }
    unproven(&batch.edits, &targets, &pages).map_err(flawed)?;

    let _writing = edits.writing.lock().await;
    let data = &site.directories.data;
    let known = log::entries(&data.join(FILE));
    repeated(&batch.edits, &targets, &known).map_err(flawed)?;
    let places = targets.iter().map(|target| target.place.clone()).collect();
    if !edits.guard.may_add(&network, places) {
        let reason = "Enough facts were added here today, please come back tomorrow.";
        return Err(refused(refuse(StatusCode::TOO_MANY_REQUESTS, reason)));
    }
    let id = random_hex(6);
    let editor = edits.guard.editor(&network);
    let entries = batch.edits.iter().zip(&targets).map(|(edit, target)| {
        let edit = Edit { id: target.id, ..edit.clone() };
        Entry::new(&id, &editor, edit)
    });
    let entries: Vec<Entry> = entries.collect();
    if let Err(error) = log::append(&data.join(FILE), &entries) {
        eprintln!("cannot write edits: {error}");
        let reason = "Your facts could not be saved, please try again later.";
        return Err(refused(refuse(StatusCode::INTERNAL_SERVER_ERROR, reason)));
    }
    edits.added.notify_one();
    let links: BTreeSet<String> =
        targets.iter().flat_map(|target| target.links.clone()).collect();
    tokio::spawn(purge(site.clone(), links.iter().cloned().collect()));
    Ok(answer(StatusCode::OK, json!({ "batch": id, "links": links })))
}

/// Lets Cloudflare forget the pages of a batch once the server shows its facts.
async fn purge(site: Arc<Site>, links: Vec<String>) {
    let secret = |name| env::var(name).ok().filter(|value| !value.is_empty());
    let (Some(zone), Some(token)) = (secret("PURGE_ZONE"), secret("PURGE_TOKEN")) else {
        return;
    };
    tokio::time::sleep(Duration::from_secs(5)).await;
    let addresses: Vec<String> =
        links.iter().map(|link| format!("{SITE}{link}")).collect();
    for addresses in addresses.chunks(30) {
        if !site.edits.reader.purge(&zone, &token, addresses).await {
            eprintln!("cannot purge {} edited pages", addresses.len());
        }
    }
}

type Flaws = Vec<(usize, &'static str)>;

fn flawed(flaws: Flaws) -> Response {
    let errors = flaws.into_iter();
    let errors =
        errors.map(|(index, message)| json!({ "index": index, "message": message }));
    let errors: Vec<_> = errors.collect();
    answer(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors }))
}

/// The book or author an edit is about.
struct Target {
    id: u32,
    place: String,
    /// What a page about it can be called.
    names: Vec<String>,
    /// The authors of a book.
    authors: Vec<String>,
    /// Addresses of its pages.
    links: Vec<String>,
}

fn target(shelf: &Shelf, edit: &Edit) -> Option<Target> {
    let books = &shelf.books;
    if edit.kind == "author" {
        let index = books.author_of_number(edit.id)?;
        let number = shelf.author_number(index);
        let languages: Vec<u8> = books.author_languages(index).collect();
        let names = languages
            .iter()
            .map(|&language| books.author_name(index, Some(language)).to_string());
        let names = names.chain(books.person(index).names).collect();
        let links = languages.iter().map(|&language| books.code(language));
        let links = links.map(|code| format!("/a/{number}/{code}")).collect();
        let place = format!("author {number}");
        return Some(Target { id: number, place, names, authors: Vec::new(), links });
    }
    let group = books.group(edit.id)?;
    let id = books.id(group);
    let (mut names, mut authors, mut links) = (Vec::new(), Vec::new(), Vec::new());
    for &member in books.members(group) {
        let (edition, card) = shelf.card(member);
        names.push(card.title.to_string());
        authors
            .extend(shelf.authors(&card).into_iter().map(|(_, name)| name.to_string()));
        links.push(format!("/b/{id}/{}", books.code(edition.language)));
    }
    Some(Target { id, place: format!("work {id}"), names, authors, links })
}

/// The targets of a batch, or what is wrong with it before any page is read.
fn checked(shelf: &Shelf, batch: &[Edit]) -> Result<Vec<Target>, Flaws> {
    let (mut targets, mut flaws) = (Vec::new(), Vec::new());
    for (index, edit) in batch.iter().enumerate() {
        let target = target(shelf, edit);
        let flaw = match &target {
            _ if edit.flaw().is_some() => edit.flaw(),
            None => Some("no such book or author"),
            _ if Source::parse(&edit.source).is_none() => {
                Some("the source is not an article of Wikipedia, ISFDB or the BnF")
            }
            Some(target) => contradiction(shelf, edit, target.id),
        };
        flaws.extend(flaw.map(|flaw| (index, flaw)));
        targets.extend(target);
    }
    if flaws.is_empty() { Ok(targets) } else { Err(flaws) }
}

/// Edits only fill gaps.
fn contradiction(shelf: &Shelf, edit: &Edit, id: u32) -> Option<&'static str> {
    let about = match edit.kind.as_str() {
        "author" => shelf.facts.author(id),
        _ => shelf.facts.work(id),
    };
    let value = page::normalized(&edit.value);
    let mut known = about.all(&edit.field);
    if known.any(|fact| page::normalized(&fact.value) == value && fact.year == edit.year)
    {
        return Some("this is already known");
    }
    if edit.is_single() && about.first(&edit.field).is_some() {
        return Some("this field is already filled");
    }
    let index = shelf.books.author_of_number(id).filter(|_| edit.kind == "author")?;
    let author = shelf.books.author(index);
    let year = match edit.field.as_str() {
        "born" => author.born,
        "died" => author.died,
        _ => 0,
    };
    let given = edit.value.get(..4)?.parse::<u32>().ok()?;
    (year != 0 && year != given).then_some("the catalogue has another year")
}

fn unproven(
    batch: &[Edit],
    targets: &[Target],
    pages: &HashMap<&str, Option<Page>>,
) -> Result<(), Flaws> {
    let flaws =
        batch.iter().zip(targets).enumerate().filter_map(|(index, (edit, target))| {
            let flaw = match &pages[edit.source.as_str()] {
                None => Some("the source has no article that is a week old"),
                Some(page) if !is_about(page, target) => {
                    Some("the source is not about this book or author")
                }
                Some(page) if !edit.is_proven(page) => {
                    Some("the source does not say this, word for word")
                }
                Some(_) => None,
            };
            Some((index, flaw?))
        });
    let flaws: Flaws = flaws.collect();
    if flaws.is_empty() { Ok(()) } else { Err(flaws) }
}

/// Whether a page is called like the book and names its author, or the other way round.
fn is_about(page: &Page, target: &Target) -> bool {
    let is_titled = |names: &[String]| names.iter().any(|name| page.is_titled(name));
    let states = |names: &[String]| names.iter().any(|name| page.states(name));
    if target.authors.is_empty() {
        return is_titled(&target.names);
    }
    is_titled(&target.names) && states(&target.authors)
        || is_titled(&target.authors) && states(&target.names)
}

/// What was added since the facts in memory were read, or twice in one batch.
fn repeated(batch: &[Edit], targets: &[Target], known: &[Entry]) -> Result<(), Flaws> {
    let mut seen: Vec<(&str, u32, &str, String, Option<i32>)> = known
        .iter()
        .map(|entry| &entry.edit)
        .map(|edit| {
            (&*edit.kind, edit.id, &*edit.field, page::normalized(&edit.value), edit.year)
        })
        .collect();
    let mut flaws = Vec::new();
    for (index, (edit, target)) in batch.iter().zip(targets).enumerate() {
        let value = page::normalized(&edit.value);
        let fact = (&*edit.kind, target.id, &*edit.field, value, edit.year);
        let is_filled = edit.is_single()
            && seen
                .iter()
                .any(|known| (known.0, known.1, known.2) == (fact.0, fact.1, fact.2));
        if is_filled || seen.contains(&fact) {
            flaws.push((index, "this is already known"));
        }
        seen.push(fact);
    }
    if flaws.is_empty() { Ok(()) } else { Err(flaws) }
}

/// Removes a batch, or all of an editor on one day, from the pages. The log keeps both.
pub fn undo_command(data: &Path, name: &str) -> std::io::Result<usize> {
    undo(&data.join(FILE), name)
}
