//! Changes of visitors without an account. Those sent with the key are on the pages at
//! once, all others wait until someone with the key accepts them. `README.md` has the
//! defence against bots.

mod guard;
mod log;
mod page;
mod rules;

use crate::{Site, covers, not_found, pages::SITE, shelf::Shelf};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as Part, Query},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use bookinfo::{Options, offline::isbn::isbn_key};
use guard::Guard;
pub use log::Changes;
use log::{Entry, Suggestion, random_hex};
use page::{Page, Reader, Source, normalized};
pub use rules::{AUTHOR, EDITION, Edit, NEW, NO_IMAGE, ROLES, SERIES, WORK};
use rules::{
    Check, MAX_EDITS, MERGED, NEEDED, OTHER, fields, is_image, is_single, is_written,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{Mutex, Notify, Semaphore},
    task::spawn_blocking,
    time::{MissedTickBehavior, interval},
};

pub const FILE: &str = "edits.jsonl";
const QUEUE: &str = "suggestions.jsonl";
/// Holds the SHA-256 of the key.
const KEY: &str = "edits.key";
/// While this file exists only those with the key can send anything.
const CLOSED: &str = "edits.closed";
const GRACE: Duration = Duration::from_secs(7 * 86_400);
const READERS: usize = 4;
const MAX_READ: usize = 3;
const MAX_BODY: usize = 60 << 10;
const MAX_NOTE: usize = 500;
const MAX_WAITING: usize = 5000;
const MAX_WAITING_PER_EDITOR: usize = 250;
const RECENT: usize = 50;
const MAX_IMAGE: usize = 8 << 20;
/// Uploads nobody accepted are deleted after this time.
const KEPT_UPLOADS: Duration = Duration::from_secs(60 * 86_400);
const MAX_UPLOADS: usize = 10_000;
const FOREVER: &str = "public, max-age=31536000, immutable";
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
    /// For the one who checks.
    #[serde(default)]
    note: String,
}

/// What someone with the key does with suggestions and edits.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
enum Decision {
    /// Puts suggested changes on the pages, as amended.
    Take(Vec<Taken>),
    /// Rejects suggested changes.
    Drop(Vec<Choice>),
    /// Takes a whole batch off the pages.
    Undo(String),
    /// Takes single edits off the pages.
    Revert(Vec<Choice>),
}

/// A change of a suggestion, by its place in it.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    batch: String,
    index: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Taken {
    batch: String,
    index: usize,
    edit: Edit,
}

#[derive(Deserialize)]
struct Solution {
    token: String,
    counter: u64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Wanted {
    kind: String,
    id: u32,
    language: String,
}

type Refusal = (StatusCode, String);
#[cfg(test)]
pub fn solve(token: &str, batch: &str, bits: u32) -> u64 {
    Guard::solve(token, batch, bits)
}

type Outcome = Result<Response, Response>;

pub fn router() -> Router {
    Router::new()
        .route("/edits", post(submit))
        .route("/edits/page", get(current))
        .route("/edits/history", get(history))
        .route("/edits/challenge", get(challenge))
        .route("/edits/queue", get(queue).post(decide))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .merge(
            Router::new()
                .route("/edits/image", post(upload))
                .layer(DefaultBodyLimit::max(MAX_IMAGE)),
        )
        .route("/edits/image/{name}", get(uploaded))
        .route("/i/{name}/{file}", get(image))
}

impl Edits {
    pub fn new() -> Edits {
        let guard = Guard::new();
        if cfg!(test) {
            guard.know_exits(&["203.0.113.9".to_string()]);
        }
        Edits {
            guard,
            reader: Reader::new(),
            places: Semaphore::new(READERS),
            writing: Mutex::default(),
            added: Notify::new(),
        }
    }
}

/// Keeps the list of Tor exits. Without one nobody can suggest anything.
pub async fn keep_exits(site: Arc<Site>) {
    let mut refresh = interval(TOR_REFRESH);
    refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        refresh.tick().await;
        delete_old_uploads(&uploads(&site.directories.data));
        if let Some(lines) = site.edits.reader.lines(TOR_EXITS).await {
            site.edits.guard.know_exits(&lines);
        }
    }
}

fn refuse(status: StatusCode, reason: &str) -> Refusal {
    (status, reason.to_string())
}

fn answer(status: StatusCode, body: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn refused((status, reason): Refusal) -> Response {
    answer(status, json!({ "errors": [{ "message": reason }] }))
}

fn invalid() -> Response {
    refused(refuse(StatusCode::BAD_REQUEST, "This is not a batch in the known format."))
}

fn has_key(site: &Site, headers: &HeaderMap) -> bool {
    let wanted = fs::read_to_string(site.directories.data.join(KEY)).unwrap_or_default();
    let given = headers.get(header::AUTHORIZATION).and_then(|key| key.to_str().ok());
    let given = given.and_then(|key| key.strip_prefix("Bearer ")).unwrap_or_default();
    !given.is_empty() && guard::hex(&Sha256::digest(given)) == wanted.trim()
}

fn check_key(site: &Site, headers: &HeaderMap) -> Result<(), Response> {
    let reason = "This needs the key of the editor.";
    let refusal = || refused(refuse(StatusCode::FORBIDDEN, reason));
    has_key(site, headers).then_some(()).ok_or_else(refusal)
}

/// Other sites cannot send anything through the browsers of their visitors.
fn check_origin(headers: &HeaderMap) -> Result<(), Response> {
    let given = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let is_own = given(header::ORIGIN) == Some(SITE)
        && given(header::CONTENT_TYPE) == Some("application/json");
    let reason = "Edits are only taken from the editor on shlf.bid.";
    let refusal = || refused(refuse(StatusCode::FORBIDDEN, reason));
    is_own.then_some(()).ok_or_else(refusal)
}

fn network(site: &Site, headers: &HeaderMap) -> Result<String, Refusal> {
    let is_closed = site.directories.data.join(CLOSED).exists();
    if is_closed && !has_key(site, headers) {
        return Err(refuse(StatusCode::FORBIDDEN, "Editing is closed for now."));
    }
    let given = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let address = given("x-visitor-address").unwrap_or_default();
    let country = given("cf-ipcountry").unwrap_or_default();
    let network = site.edits.guard.network(address, country);
    let reason = "Editing is not available from this network or over Tor.";
    network.ok_or_else(|| refuse(StatusCode::FORBIDDEN, reason))
}

fn loaded(site: &Site) -> Result<Arc<Shelf>, Response> {
    let reason = "The catalogue is loading, try again in a minute.";
    let refusal = || refused(refuse(StatusCode::SERVICE_UNAVAILABLE, reason));
    site.shelf.load_full().ok_or_else(refusal)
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

fn uploads(data: &Path) -> PathBuf {
    data.join("images/waiting")
}

fn delete_old_uploads(directory: &Path) {
    for file in fs::read_dir(directory).into_iter().flatten().flatten() {
        let modified = file.metadata().and_then(|file| file.modified()).ok();
        let age = modified.and_then(|modified| modified.elapsed().ok());
        if age.is_some_and(|age| age > KEPT_UPLOADS) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Keeps an image until the edit that names it is accepted.
async fn upload(
    Extension(site): Extension<Arc<Site>>,
    Query(solution): Query<Solution>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match kept(&site, &solution, &headers, body).await {
        Ok(response) | Err(response) => response,
    }
}

async fn kept(
    site: &Arc<Site>,
    Solution { token, counter }: &Solution,
    headers: &HeaderMap,
    body: Bytes,
) -> Outcome {
    let is_own = headers.get(header::ORIGIN).is_some_and(|origin| origin == SITE);
    let network = network(site, headers).map_err(refused)?;
    let hash = guard::hex(&Sha256::digest(&body));
    let solution = guard::solution(token, &hash, *counter);
    let guard = &site.edits.guard;
    if !is_own || !guard.redeem(&network, token, &solution) {
        let reason = "The check of your browser has expired, please send again.";
        return Err(refused(refuse(StatusCode::FORBIDDEN, reason)));
    }
    let directory = uploads(&site.directories.data);
    let count = fs::read_dir(&directory).into_iter().flatten().count();
    let may_upload = count < MAX_UPLOADS && guard.may_upload(&network);
    if !has_key(site, headers) && !may_upload {
        let reason = "Enough images were sent today, please come back tomorrow.";
        return Err(refused(refuse(StatusCode::TOO_MANY_REQUESTS, reason)));
    }
    let Ok(_place) = site.edits.places.try_acquire() else {
        let reason = "Many people are editing right now, try again in a minute.";
        return Err(refused(refuse(StatusCode::SERVICE_UNAVAILABLE, reason)));
    };
    let jpeg = spawn_blocking(move || covers::cleaned(&body)).await.ok().flatten();
    let Some(jpeg) = jpeg else {
        let reason = "This is not a usable JPEG, PNG, WebP or GIF image.";
        return Err(refused(refuse(StatusCode::UNPROCESSABLE_ENTITY, reason)));
    };
    let name = guard::hex(&Sha256::digest(&jpeg)[..16]);
    let written = fs::create_dir_all(&directory)
        .and_then(|()| fs::write(directory.join(format!("{name}.jpg")), jpeg));
    saved(written)?;
    Ok(answer(StatusCode::OK, json!({ "image": name })))
}

/// An image that waits, for those with the key.
async fn uploaded(
    Extension(site): Extension<Arc<Site>>,
    Part(name): Part<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = check_key(&site, &headers) {
        return refusal;
    }
    let file = uploads(&site.directories.data).join(format!("{name}.jpg"));
    match is_image(&name).then(|| fs::read(file).ok()).flatten() {
        Some(jpeg) => {
            let headers = [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "no-store"),
            ];
            (headers, jpeg).into_response()
        }
        None => not_found(),
    }
}

/// `/i/{name}/{width}.avif`, an accepted image.
async fn image(
    Extension(site): Extension<Arc<Site>>,
    Part((name, file)): Part<(String, String)>,
) -> Response {
    let width = file.strip_suffix(".avif").and_then(|width| width.parse::<u32>().ok());
    let Some(width) = width.filter(|_| is_image(&name)) else { return not_found() };
    let file = site.directories.data.join(format!("images/{name}.{width}.avif"));
    match tokio::fs::read(file).await {
        Ok(image) => {
            let headers =
                [(header::CONTENT_TYPE, "image/avif"), (header::CACHE_CONTROL, FOREVER)];
            (headers, image).into_response()
        }
        Err(_) => not_found(),
    }
}

/// Encodes the images that edits name in their three sizes.
async fn accept_images(data: &Path, edits: &[Edit]) -> Result<(), Response> {
    let named = edits.iter().filter(|edit| !edit.value.is_empty());
    for edit in named.filter(|edit| ["cover", "photo"].contains(&edit.field.as_str())) {
        if edit.value == NO_IMAGE {
            continue;
        }
        let waiting = uploads(data).join(format!("{}.jpg", edit.value));
        let Ok(jpeg) = fs::read(waiting) else { continue };
        let file = data.join("images").join(&edit.value);
        let is_photo = edit.field == "photo";
        let written =
            spawn_blocking(move || covers::write_sizes(&jpeg, is_photo, &file)).await;
        saved(written.unwrap_or_else(|error| Err(io::Error::other(error))))?;
    }
    Ok(())
}

fn has_image(data: &Path, name: &str) -> bool {
    let accepted = ["160", "192"].map(|width| format!("images/{name}.{width}.avif"));
    uploads(data).join(format!("{name}.jpg")).exists()
        || accepted.iter().any(|file| data.join(file).exists())
}

/// What the editor starts with: the values a page shows now.
async fn current(
    Extension(site): Extension<Arc<Site>>,
    Query(wanted): Query<Wanted>,
) -> Response {
    let shelf = match loaded(&site) {
        Ok(shelf) => shelf,
        Err(refusal) => return refusal,
    };
    if wanted.kind == SERIES {
        let series = series(&shelf, &wanted);
        return series.unwrap_or_else(|| {
            refused(refuse(StatusCode::NOT_FOUND, "There is no such series."))
        });
    }
    let Some(target) = target(&shelf, &wanted.kind, wanted.id) else {
        return refused(refuse(StatusCode::NOT_FOUND, "There is no such page."));
    };
    let language = match target.languages.contains(&wanted.language) {
        true => wanted.language,
        false => target.languages.first().cloned().unwrap_or_default(),
    };
    let values = values(&shelf, &target, &language, "");
    let editions = editions(&shelf, &target, &language);
    let body = json!({
        "kind": target.kind,
        "id": target.id,
        "name": target.name(&shelf, &language),
        "language": language,
        "languages": target.languages,
        "link": target.link(&language),
        "image": target.image(&shelf, &language),
        "values": values,
        "editions": editions,
    });
    answer(StatusCode::OK, body)
}

/// What was changed on a page, the latest first, for those with the key.
async fn history(
    Extension(site): Extension<Arc<Site>>,
    Query(wanted): Query<Wanted>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = check_key(&site, &headers) {
        return refusal;
    }
    let kinds: &[&str] = match wanted.kind.as_str() {
        WORK => &[WORK, EDITION, SERIES],
        kind => &[kind],
    };
    let entries = log::entries(&site.directories.data.join(FILE)).into_iter().rev();
    let entries = entries.filter(|Entry { edit, .. }| {
        edit.id == wanted.id && kinds.contains(&edit.kind.as_str())
    });
    let changes: Vec<Value> = entries.map(|entry| indexed(&entry)).collect();
    answer(StatusCode::OK, json!({ "changes": changes }))
}

fn indexed(entry: &Entry) -> Value {
    let mut shown = json!(entry);
    shown["index"] = json!(entry.index);
    shown
}

/// What the editor needs to change a whole series.
fn series(shelf: &Shelf, wanted: &Wanted) -> Option<Response> {
    let books = &shelf.books;
    let group = books.group(wanted.id)?;
    let edition = books.edition(books.shown(group, books.language(&wanted.language)));
    let series = shelf.series_of(edition)?;
    let volumes = series.volumes.iter().map(|&(position, number)| {
        let (edition, card) = shelf.card(number);
        json!({ "id": shelf.id(edition), "title": card.title, "position": position })
    });
    let volumes: Vec<Value> = volumes.collect();
    let language = books.code(edition.language);
    let body = json!({
        "id": series.id,
        "name": series.name,
        "summary": shelf.series_text(edition),
        "language": language,
        "works": volumes,
    });
    Some(answer(StatusCode::OK, body))
}

/// The editions a page lists that have an ISBN, as edits that would set their values.
fn editions(shelf: &Shelf, target: &Target, language: &str) -> Vec<Value> {
    if target.kind != WORK {
        return Vec::new();
    }
    let group = shelf.books.group(target.id).expect("target is known");
    let language = shelf.books.language(language);
    let details = shelf.details(shelf.books.shown(group, language)).0;
    let printings = shelf.printings(target.id, &details).into_iter();
    let printings = printings.filter(|printing| !printing.isbn.is_empty());
    let shown = printings.map(|printing| {
        let values: BTreeMap<&str, &str> = printing.fields().collect();
        json!({ "isbn": printing.isbn, "values": values })
    });
    shown.collect()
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

async fn accept(site: &Arc<Site>, headers: &HeaderMap, body: &[u8]) -> Outcome {
    check_origin(headers)?;
    let network = network(site, headers).map_err(refused)?;
    let edits = &site.edits;
    let submission: Submission = serde_json::from_slice(body).map_err(|_| invalid())?;
    let solution =
        guard::solution(&submission.token, &submission.batch, submission.counter);
    if !edits.guard.redeem(&network, &submission.token, &solution) {
        let reason = "The check of your browser has expired, please send again.";
        return Err(refused(refuse(StatusCode::FORBIDDEN, reason)));
    }
    let mut batch: Batch =
        serde_json::from_str(&submission.batch).map_err(|_| invalid())?;
    let shelf = loaded(site)?;
    let is_trusted = has_key(site, headers);
    check_batch(site, &shelf, &mut batch, is_trusted)?;
    let editor = edits.guard.editor(&network);
    if is_trusted {
        return publish(site, &shelf, &random_hex(6), &editor, batch.edits).await;
    }

    if !edits.guard.may_suggest(&network) {
        let reason = "Thank you, that is enough for today. Please come back tomorrow.";
        return Err(refused(refuse(StatusCode::TOO_MANY_REQUESTS, reason)));
    }
    let checks = checks(site, &shelf, &network, &batch.edits).await;
    let _writing = edits.writing.lock().await;
    let file = site.directories.data.join(QUEUE);
    let waiting = log::waiting(&file);
    let own = waiting.iter().filter(|known| known.editor == editor).count();
    if waiting.len() >= MAX_WAITING || own >= MAX_WAITING_PER_EDITOR {
        let reason = "Many suggestions are waiting already, please come back later.";
        return Err(refused(refuse(StatusCode::TOO_MANY_REQUESTS, reason)));
    }
    if waiting.iter().any(|known| known.edits == batch.edits) {
        let reason = "Someone has suggested exactly this already, thank you.";
        return Err(refused(refuse(StatusCode::CONFLICT, reason)));
    }
    let suggestion = Suggestion::new(editor, batch.note, batch.edits, checks);
    saved(log::append(&file, &[suggestion]))?;
    Ok(answer(StatusCode::OK, json!({ "waiting": true })))
}

fn saved<T>(written: io::Result<T>) -> Result<T, Response> {
    written.map_err(|error| {
        eprintln!("cannot write edits: {error}");
        let reason = "This could not be saved, please try again later.";
        refused(refuse(StatusCode::INTERNAL_SERVER_ERROR, reason))
    })
}

async fn publish(
    site: &Arc<Site>,
    shelf: &Shelf,
    batch: &str,
    editor: &str,
    edits: Vec<Edit>,
) -> Outcome {
    let links = published(site, shelf, batch, editor, edits).await?;
    Ok(answer(StatusCode::OK, json!({ "batch": batch, "links": links })))
}

/// Puts edits on the pages and answers the addresses of those.
async fn published(
    site: &Arc<Site>,
    shelf: &Shelf,
    batch: &str,
    editor: &str,
    mut edits: Vec<Edit>,
) -> Result<BTreeSet<String>, Response> {
    let data = &site.directories.data;
    accept_images(data, &edits).await?;
    let first = log::next_number(&data.join(FILE));
    let mut links = BTreeSet::new();
    let mut images = Vec::new();
    for edit in &mut edits {
        match target(shelf, &edit.kind, edit.id) {
            Some(target) => {
                links.extend(target.links());
                images.extend(image_links(shelf, &target, edit));
            }
            None => {
                edit.id += first;
                links.insert(format!("/n/{}", edit.id));
            }
        }
    }
    let entries = edits.into_iter().map(|edit| Entry::new(batch, editor, edit));
    let entries: Vec<Entry> = entries.collect();
    saved(log::append(&site.directories.data.join(FILE), &entries))?;
    site.edits.added.notify_one();
    tokio::spawn(purge(site.clone(), links.iter().cloned().chain(images).collect()));
    Ok(links)
}

async fn queue(Extension(site): Extension<Arc<Site>>, headers: HeaderMap) -> Response {
    let listed = || {
        check_key(&site, &headers)?;
        let shelf = loaded(&site)?;
        let data = &site.directories.data;
        let described = |edit: &Edit| {
            let target = target(&shelf, &edit.kind, edit.id)?;
            let name = target.name(&shelf, &edit.language);
            let image = target.image(&shelf, &edit.language);
            let link = target.link(&edit.language);
            let by = target.authors.first();
            Some(json!({ "name": name, "link": link, "image": image, "by": by }))
        };
        let waiting = log::waiting(&data.join(QUEUE)).into_iter().map(|suggestion| {
            let about: Vec<_> = suggestion.edits.iter().map(described).collect();
            let mut shown = json!(suggestion);
            shown["about"] = json!(about);
            shown
        });
        let recent = log::entries(&data.join(FILE)).into_iter().rev().take(RECENT);
        let recent = recent.map(|entry| {
            let about = described(&entry.edit);
            let mut shown = indexed(&entry);
            shown["about"] = json!(about);
            shown
        });
        let (waiting, recent) = (waiting.collect::<Vec<_>>(), recent.collect::<Vec<_>>());
        Ok(answer(StatusCode::OK, json!({ "waiting": waiting, "recent": recent })))
    };
    match listed() {
        Ok(response) | Err(response) => response,
    }
}

async fn decide(
    Extension(site): Extension<Arc<Site>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match decided(&site, &headers, &body).await {
        Ok(response) | Err(response) => response,
    }
}

async fn decided(site: &Arc<Site>, headers: &HeaderMap, body: &[u8]) -> Outcome {
    check_origin(headers)?;
    check_key(site, headers)?;
    let decision: Decision = serde_json::from_slice(body).map_err(|_| invalid())?;
    let shelf = loaded(site)?;
    let _writing = site.edits.writing.lock().await;
    let data = &site.directories.data;
    let file = data.join(QUEUE);
    match decision {
        Decision::Take(taken) => take(site, &shelf, &file, taken).await,
        Decision::Drop(dropped) => {
            saved(log::decide(&file, dropped.iter().map(|it| (&*it.batch, it.index))))?;
            Ok(answer(StatusCode::OK, json!({ "dropped": dropped.len() })))
        }
        Decision::Undo(batch) => {
            let file = data.join(FILE);
            let links = links_of(&shelf, &file, |entry| entry.batch == batch);
            let count = saved(log::undo(&file, &batch))?;
            Ok(reverted(site, links, count))
        }
        Decision::Revert(chosen) => {
            let file = data.join(FILE);
            let is_chosen = |entry: &Entry| {
                let mut chosen = chosen.iter();
                chosen.any(|it| (&it.batch, it.index) == (&entry.batch, entry.index))
            };
            let links = links_of(&shelf, &file, is_chosen);
            let places = chosen.iter().map(|it| (&*it.batch, it.index));
            let count = saved(log::revert(&file, places))?;
            Ok(reverted(site, links, count))
        }
    }
}

/// The pages that the chosen entries changed.
fn links_of(
    shelf: &Shelf,
    file: &Path,
    is_chosen: impl Fn(&Entry) -> bool,
) -> BTreeSet<String> {
    let entries = log::entries(file).into_iter().filter(is_chosen);
    let links = entries.flat_map(|Entry { edit, .. }| {
        let target = target(shelf, &edit.kind, edit.id);
        let own = (edit.kind == NEW).then(|| format!("/n/{}", edit.id));
        let images = target.iter().flat_map(|target| image_links(shelf, target, &edit));
        let pages = target.iter().flat_map(|target| target.links());
        images.chain(pages).chain(own).collect::<Vec<_>>()
    });
    links.collect()
}

fn reverted(site: &Arc<Site>, links: BTreeSet<String>, count: usize) -> Response {
    site.edits.added.notify_one();
    tokio::spawn(purge(site.clone(), links.into_iter().collect()));
    answer(StatusCode::OK, json!({ "undone": count }))
}

/// Takes what can be taken and says why the rest cannot. New books are taken as a whole.
async fn take(
    site: &Arc<Site>,
    shelf: &Shelf,
    file: &Path,
    taken: Vec<Taken>,
) -> Outcome {
    let waiting = log::waiting(file);
    let edits = taken.iter().map(|one| one.edit.clone());
    let freed = freed_isbns(&site.directories.data, edits);
    let mut batches: BTreeMap<String, Vec<Taken>> = BTreeMap::new();
    let mut errors = Vec::new();
    let refusal = |place: &Choice, message: &str| json!({ "batch": place.batch, "index": place.index, "message": message });
    for one in taken {
        let suggestion = waiting.iter().find(|known| known.batch == one.batch);
        if suggestion.is_some_and(|known| known.places.contains(&one.index)) {
            batches.entry(one.batch.clone()).or_default().push(one);
        } else {
            let place = Choice { batch: one.batch, index: one.index };
            errors.push(refusal(&place, "this was decided already"));
        }
    }
    let mut count = 0;
    let mut links = BTreeSet::new();
    let decision = random_hex(6);
    for (name, taken) in batches {
        let places: Vec<Choice> = taken
            .iter()
            .map(|one| Choice { batch: one.batch.clone(), index: one.index })
            .collect();
        let edits = taken.into_iter().map(|one| one.edit).collect();
        let mut batch = Batch { edits, note: String::new() };
        let flaws = flaws(site, shelf, &mut batch, &freed, true);
        let has_flaw = |at: usize| flaws.iter().any(|(index, _)| *index == at);
        let is_broken = |edit: &Edit| {
            let mut edits = batch.edits.iter().enumerate();
            edits.any(|(at, other)| {
                (edit.kind == NEW && edit.id < UNNUMBERED)
                    && (&*other.kind, other.id) == (NEW, edit.id)
                    && has_flaw(at)
            })
        };
        errors.extend(flaws.iter().map(|(at, message)| refusal(&places[*at], message)));
        let good = batch.edits.iter().zip(&places).enumerate();
        let good = good.filter(|(at, (edit, _))| !has_flaw(*at) && !is_broken(edit));
        let (edits, places): (Vec<Edit>, Vec<&Choice>) =
            good.map(|(_, (edit, place))| (edit.clone(), place)).unzip();
        if edits.is_empty() {
            continue;
        }
        let sender = waiting.iter().find(|known| known.batch == name);
        let editor = sender.map_or("", |known| &known.editor);
        count += edits.len();
        links.extend(published(site, shelf, &decision, editor, edits).await?);
        saved(log::decide(file, places.iter().map(|it| (&*it.batch, it.index))))?;
    }
    let body =
        json!({ "taken": count, "batch": decision, "links": links, "errors": errors });
    Ok(answer(StatusCode::OK, body))
}

/// The addresses of the image that an edit replaces. Cloudflare keeps those for a year.
fn image_links(shelf: &Shelf, target: &Target, edit: &Edit) -> Vec<String> {
    let files = |address: String, widths: &[u32]| {
        let files = widths.iter().map(|width| format!("{address}/{width}.avif"));
        files.collect::<Vec<_>>()
    };
    match edit.field.as_str() {
        "photo" => files(format!("/a/{}", target.id), &covers::PHOTO_WIDTHS),
        "cover" if target.kind == WORK => {
            let books = &shelf.books;
            let language = books.language(&edit.language);
            let group = books.group(target.id).expect("target is known");
            let member = language.and_then(|language| books.member(group, language));
            let own = member.map(|member| books.edition(member).work);
            let ids = BTreeSet::from([Some(target.id), own]);
            let addresses = ids.into_iter().flatten();
            let addresses = addresses.map(|id| format!("/b/{id}/{}", edit.language));
            addresses.flat_map(|address| files(address, &covers::BOOK_WIDTHS)).collect()
        }
        _ => Vec::new(),
    }
}

/// Lets Cloudflare forget changed pages once the server shows the changes.
async fn purge(site: Arc<Site>, links: Vec<String>) {
    let token = env::var("CREDENTIALS_DIRECTORY").ok().and_then(|directory| {
        fs::read_to_string(Path::new(&directory).join("purge-token")).ok()
    });
    let (Ok(zone), Some(token)) = (env::var("PURGE_ZONE"), token) else { return };
    tokio::time::sleep(Duration::from_secs(5)).await;
    let addresses: Vec<String> =
        links.iter().map(|link| format!("{SITE}{link}")).collect();
    for addresses in addresses.chunks(30) {
        if !site.edits.reader.purge(&zone, token.trim(), addresses).await {
            eprintln!("cannot purge {} edited pages", addresses.len());
        }
    }
}

/// The book or author an edit is about.
struct Target {
    kind: &'static str,
    id: u32,
    /// What a page about it can be called.
    names: Vec<String>,
    /// The authors of a book.
    authors: Vec<String>,
    /// The languages that have a page.
    languages: Vec<String>,
}

/// New books have numbers below this one in a batch until they are accepted.
const UNNUMBERED: u32 = 1000;

impl Target {
    fn name<'a>(&self, shelf: &'a Shelf, language: &str) -> &'a str {
        let books = &shelf.books;
        let wanted = books.language(language);
        match self.kind {
            SERIES => {
                let group = books.group(self.id).expect("target is known");
                let edition = books.edition(books.shown(group, wanted));
                shelf.series_of(edition).map_or("", |series| series.name)
            }
            "author" => {
                let index = books.author_of_number(self.id).expect("target is known");
                shelf.author_name(index, wanted)
            }
            NEW => {
                let mut edits = shelf.changes.about(NEW, self.id);
                edits.find(|edit| edit.field == "title").map_or("", |edit| &edit.value)
            }
            _ => {
                let group = books.group(self.id).expect("target is known");
                shelf.card(books.shown(group, wanted)).1.title
            }
        }
    }

    /// The cover or photo its page has now.
    fn image(&self, shelf: &Shelf, language: &str) -> Option<String> {
        let books = &shelf.books;
        match self.kind {
            "author" => shelf.photo(self.id, 192),
            NEW => {
                let mut edits = shelf.changes.about(NEW, self.id);
                let cover = edits.find(|edit| edit.field == "cover")?;
                Some(format!("/i/{}/160.avif", cover.value))
            }
            _ => {
                let number = books.shown(books.group(self.id)?, books.language(language));
                shelf.cover(books.edition(number), 160)
            }
        }
    }

    fn link(&self, language: &str) -> String {
        if self.kind == NEW {
            return format!("/n/{}", self.id);
        }
        let letter = match self.kind {
            AUTHOR => "a",
            SERIES => "series",
            _ => "b",
        };
        let is_known = self.languages.iter().any(|known| known == language);
        let language = if is_known { language } else { &self.languages[0] };
        format!("/{letter}/{}/{language}", self.id)
    }

    fn links(&self) -> Vec<String> {
        self.languages.iter().map(|language| self.link(language)).collect()
    }
}

fn target(shelf: &Shelf, kind: &str, id: u32) -> Option<Target> {
    let books = &shelf.books;
    if kind == EDITION {
        return target(shelf, WORK, id);
    }
    if kind == SERIES {
        let group = books.group(id)?;
        let members = books.members(group).iter();
        let members = members.map(|&member| books.edition(member));
        let members = members.filter(|edition| edition.series().is_some());
        let languages: Vec<String> =
            members.map(|edition| books.code(edition.language).to_string()).collect();
        return (!languages.is_empty()).then(|| Target {
            kind: SERIES,
            id: books.id(group),
            names: Vec::new(),
            authors: Vec::new(),
            languages,
        });
    }
    let code = |language| books.code(language).to_string();
    if kind == NEW {
        let edits = || shelf.changes.about(NEW, id);
        let values = |field: &str| {
            let edits = edits().filter(|edit| edit.field == field);
            edits.map(|edit| edit.value.clone()).collect::<Vec<_>>()
        };
        return edits().next().map(|_| Target {
            kind: NEW,
            id,
            names: values("title"),
            authors: values("author"),
            languages: values("language"),
        });
    }
    if kind == "author" {
        let index = books.author_of_number(id)?;
        let languages: Vec<u8> = books.author_languages(index).collect();
        let names = languages
            .iter()
            .map(|&language| books.author_name(index, Some(language)).to_string());
        return Some(Target {
            kind: "author",
            id: shelf.author_number(index),
            names: names.chain(books.person(index).names).collect(),
            authors: Vec::new(),
            languages: languages.iter().copied().map(code).collect(),
        });
    }
    let group = books.group(id).filter(|_| kind == "work")?;
    let mut target = Target {
        kind: "work",
        id: books.id(group),
        names: Vec::new(),
        authors: Vec::new(),
        languages: Vec::new(),
    };
    for &member in books.members(group) {
        let (edition, card) = shelf.card(member);
        let authors = shelf.credits(edition, &card).into_iter();
        target.names.push(card.title.to_string());
        target.authors.extend(authors.map(|(_, name)| name.to_string()));
        target.languages.push(code(edition.language));
    }
    Some(target)
}

/// The values of a page that can be edited, as edits that would set them.
fn values(shelf: &Shelf, target: &Target, language: &str, isbn: &str) -> Vec<Edit> {
    if target.kind == NEW {
        return shelf.changes.about(NEW, target.id).cloned().collect();
    }
    let value = |field: &str, value: &str| Edit {
        kind: target.kind.into(),
        id: target.id,
        field: field.into(),
        value: value.into(),
        language: if is_written(target.kind, field) {
            language.into()
        } else {
            String::new()
        },
        ..Edit::default()
    };
    let name = target.name(shelf, language);
    let books = &shelf.books;
    if target.kind == SERIES {
        let group = books.group(target.id).expect("target is known");
        let edition = books.edition(books.shown(group, books.language(language)));
        let text = shelf.series_text(edition);
        let known = [value("name", name), value("summary", text)];
        return known.into_iter().filter(|edit| !edit.value.is_empty()).collect();
    }
    if !isbn.is_empty() {
        let printings = shelf.all_printings(target.id);
        let printing = printings.iter().find(|printing| printing.isbn == isbn);
        let known = printing.into_iter().flat_map(|printing| printing.fields());
        let own = printing.map(|printing| ("isbn", printing.isbn.as_str()));
        return known.chain(own).map(|(field, text)| value(field, text)).collect();
    }
    let (about, mut found) = match target.kind {
        "author" => {
            let index = books.author_of_number(target.id).expect("target is known");
            let person = books.person(index);
            let bio = shelf.shown_bio(target.id, &person, language).0;
            let author = books.author(index);
            let known = [("born", author.born), ("died", author.died)];
            let known = known.into_iter().filter(|(_, year)| *year > 0);
            let known = known.map(|(field, year)| value(field, &format!("{year:04}")));
            let photo = shelf.changes.text("author", target.id, "photo", "");
            let photo = value("photo", photo.unwrap_or_default());
            let texts = vec![value("name", name), value("bio", &bio), photo];
            (shelf.facts.author(target.id), texts.into_iter().chain(known).collect())
        }
        _ => {
            let group = books.group(target.id).expect("target is known");
            let number = books.shown(group, books.language(language));
            let edition = books.edition(number);
            let details = shelf.details(number).0;
            let summary = shelf.description(edition, &details).0;
            let cover = shelf.changes.text("work", target.id, "cover", language);
            let cover = value("cover", cover.unwrap_or_default());
            let mut found = vec![value("title", name), value("summary", summary), cover];
            if let Some(year) = Some(shelf.year(edition)).filter(|&year| year > 0) {
                found.push(value("first_published", &format!("{year:04}")));
            }
            if let Some((series, position)) = shelf.series_place(edition) {
                let position = Some(position).filter(|&position| position > 0);
                let detail = position.map(|position| position.to_string());
                let detail = detail.unwrap_or_default();
                let language = language.to_string();
                found.push(Edit { detail, language, ..value(SERIES, series) });
            }
            let card = shelf.card(number).1;
            found.extend(shelf.credits(edition, &card).into_iter().map(
                |(index, name)| {
                    let number =
                        index.map(|index| shelf.author_number(index).to_string());
                    let detail = number.unwrap_or_default();
                    Edit { detail, ..value(AUTHOR, name) }
                },
            ));
            let is_left = |field: &str, name: &str| {
                !shelf.changes.removes(WORK, target.id, field, "", name)
            };
            for name in
                details.translators.iter().filter(|name| is_left("translator", name))
            {
                found.push(value("translator", name));
            }
            for (role, name) in &details.contributors {
                let field = match role.as_str() {
                    "translator" | "illustrator" => role.as_str(),
                    _ if ROLES.iter().any(|(known, _)| known == role) => "contributor",
                    _ => continue,
                };
                if is_left(field, name) {
                    let detail = if field == "contributor" { role } else { "" };
                    found.push(Edit { detail: detail.into(), ..value(field, name) });
                }
            }
            (shelf.facts.work(target.id), found)
        }
    };
    found.retain(|edit: &Edit| !edit.value.is_empty());
    let own = [SERIES, AUTHOR];
    let has_facts =
        |field: &&str| !is_written(target.kind, field) && !own.contains(field);
    for field in fields(target.kind).filter(has_facts) {
        let facts: Vec<Edit> = about
            .all(field)
            .map(|fact| Edit {
                detail: fact.detail.clone(),
                year: fact.year.filter(|_| ["award", "adaptation"].contains(&field)),
                source: fact.source.clone().unwrap_or_default(),
                ..value(field, &fact.value)
            })
            .collect();
        if is_single(target.kind, field) && !facts.is_empty() {
            found.retain(|edit| edit.field != field);
        }
        let limit = if is_single(target.kind, field) { 1 } else { usize::MAX };
        for fact in facts.into_iter().take(limit) {
            let is_same = |known: &Edit| {
                known.field == fact.field
                    && normalized(&known.value) == normalized(&fact.value)
                    && known.year == fact.year
            };
            if !found.iter().any(is_same) {
                found.push(fact);
            }
        }
    }
    found
}

/// Checks the form of a batch, and that it changes something. Old ids become new ones.
fn check_batch(
    site: &Site,
    shelf: &Shelf,
    batch: &mut Batch,
    is_trusted: bool,
) -> Result<(), Response> {
    let is_small = (1..=MAX_EDITS).contains(&batch.edits.len());
    if !is_small || batch.note.chars().count() > MAX_NOTE {
        let reason = format!(
            "A batch has 1 to {MAX_EDITS} changes and a note of up to {MAX_NOTE} letters."
        );
        return Err(refused((StatusCode::BAD_REQUEST, reason)));
    }
    let data = &site.directories.data;
    let waiting = log::waiting(&data.join(QUEUE)).into_iter();
    let waiting = waiting.flat_map(|suggestion| suggestion.edits);
    let freed = freed_isbns(data, waiting.chain(batch.edits.iter().cloned()));
    let flaws = flaws(site, shelf, batch, &freed, is_trusted).into_iter();
    let errors =
        flaws.map(|(index, message)| json!({ "index": index, "message": message }));
    let errors: Vec<Value> = errors.collect();
    match errors.is_empty() {
        true => Ok(()),
        false => {
            Err(answer(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors })))
        }
    }
}

/// The ISBNs that edits took or take off a book, so that another can have them.
fn freed_isbns(data: &Path, edits: impl Iterator<Item = Edit>) -> HashSet<String> {
    let done = log::entries(&data.join(FILE)).into_iter().map(|entry| entry.edit);
    let removals = done.chain(edits).filter(|edit| {
        (&*edit.kind, &*edit.field, &*edit.value) == (EDITION, "isbn", "")
    });
    removals.map(|edit| edit.edition).collect()
}

/// What is wrong with which edits. Old ids become new ones.
fn flaws(
    site: &Site,
    shelf: &Shelf,
    batch: &mut Batch,
    freed: &HashSet<String>,
    is_trusted: bool,
) -> Vec<(usize, &'static str)> {
    let mut found = Vec::new();
    let new_flaws: Vec<_> =
        batch.edits.iter().map(|edit| new_book_flaw(shelf, &batch.edits, edit)).collect();
    for (index, (edit, new_flaw)) in batch.edits.iter_mut().zip(new_flaws).enumerate() {
        let target = target(shelf, &edit.kind, edit.id);
        let is_image = ["cover", "photo"].contains(&edit.field.as_str());
        let has_image = || {
            ["", NO_IMAGE].contains(&edit.value.as_str())
                || has_image(&site.directories.data, &edit.value)
        };
        let flaw = match &target {
            _ if edit.flaw().is_some() => edit.flaw(),
            _ if is_image && !has_image() => Some("please choose the image again"),
            None if edit.kind == NEW && edit.id < UNNUMBERED => new_flaw,
            None => Some("there is no such book or author"),
            _ if !is_trusted && edit.needs_source() && edit.source.is_empty() => {
                Some("please say where this can be read")
            }
            Some(target) => pointless(shelf, edit, target, freed),
        };
        found.extend(flaw.map(|flaw| (index, flaw)));
        edit.id = target.map_or(edit.id, |target| target.id);
    }
    found
}

/// What a new book lacks, told once at its title, or at the field that shows it is known.
fn new_book_flaw(shelf: &Shelf, batch: &[Edit], edit: &Edit) -> Option<&'static str> {
    if edit.kind != NEW {
        return None;
    }
    if edit.field == "isbn" {
        let known = isbn_key(&edit.value).and_then(|key| shelf.books.isbn(key));
        return known.map(|_| "a book with this ISBN is in the catalogue already");
    }
    let own = || batch.iter().filter(|other| other.kind == NEW && other.id == edit.id);
    let is_first = own().next().is_some_and(|first| std::ptr::eq(first, edit));
    if is_first && NEEDED.iter().any(|field| own().all(|other| other.field != *field)) {
        return Some("a new book needs a title, an author and a language");
    }
    if edit.field != "title" {
        return None;
    }
    let same = |one: &str, other: &str| normalized(one) == normalized(other);
    let options = Options { limit: Some(20), ..Options::default() };
    let found = shelf.library.search(&edit.value, options).ok()?.results;
    let is_known = found.iter().any(|book| {
        let mut authors = own().filter(|other| other.field == "author");
        same(&book.title, &edit.value)
            && authors.any(|author| {
                book.authors.iter().any(|known| same(&known.name, &author.value))
            })
    });
    is_known.then_some("this book is in the catalogue already, please edit it there")
}

fn pointless(
    shelf: &Shelf,
    edit: &Edit,
    target: &Target,
    freed: &HashSet<String>,
) -> Option<&'static str> {
    if edit.field == OTHER {
        return None;
    }
    if edit.field == MERGED && !edit.value.is_empty() {
        let into = edit.value.parse().ok();
        let into = into.and_then(|id| self::target(shelf, target.kind, id));
        let is_other = into.as_ref().is_some_and(|into| into.id != target.id);
        let is_circle = into.is_some_and(|into| {
            shelf.changes.merged_into(target.kind, into.id) == Some(target.id)
        });
        let is_wrong = !is_other || is_circle;
        return is_wrong.then_some("choose another book or author that stays");
    }
    if edit.kind == EDITION {
        return pointless_edition(shelf, edit, target, freed);
    }
    let same = |one: &str, other: &str| normalized(one) == normalized(other);
    let known = match edit.language.is_empty() {
        true => {
            let languages = target.languages.iter();
            languages.flat_map(|code| values(shelf, target, code, "")).collect()
        }
        false => values(shelf, target, &edit.language, ""),
    };
    let mut known = known.iter().filter(|known| known.field == edit.field);
    let has_old = known.clone().any(|known| same(&known.value, &edit.old));
    if !edit.old.is_empty() && !has_old {
        return Some("the old value is not on the page any more");
    }
    let is_filled = is_single(&edit.kind, &edit.field) && known.clone().next().is_some();
    if edit.old.is_empty() && is_filled {
        return Some("there is a value already, change that one");
    }
    let is_known = known.any(|known| {
        known.value == edit.value
            && (&known.detail, known.year) == (&edit.detail, edit.year)
    });
    is_known.then_some("this is on the page already")
}

fn pointless_edition(
    shelf: &Shelf,
    edit: &Edit,
    target: &Target,
    freed: &HashSet<String>,
) -> Option<&'static str> {
    let known = values(shelf, target, "", &edit.edition);
    let elsewhere = isbn_key(&edit.edition).and_then(|key| shelf.books.isbn(key));
    let elsewhere = elsewhere.map(|number| shelf.id(shelf.books.edition(number)));
    let is_elsewhere = elsewhere.is_some_and(|book| book != target.id);
    if known.is_empty() && is_elsewhere && !freed.contains(&edit.edition) {
        return Some("another book has this ISBN, remove it there first");
    }
    if edit.field == "isbn" {
        let is_removal = edit.value.is_empty() && edit.old == edit.edition;
        let is_flaw = !is_removal || known.is_empty();
        return is_flaw
            .then_some("an ISBN can only be removed, add a new edition instead");
    }
    let now = known.iter().find(|known| known.field == edit.field);
    let now = now.map_or("", |known| &known.value);
    if normalized(now) != normalized(&edit.old) {
        return Some(match edit.old.is_empty() {
            true => "there is a value already, change that one",
            false => "the old value is not on the page any more",
        });
    }
    (now == edit.value).then_some("this is on the page already")
}

/// Looks edits up at their sources, as far as a program can.
async fn checks(site: &Site, shelf: &Shelf, network: &str, batch: &[Edit]) -> Vec<Check> {
    let edits = &site.edits;
    let judged = batch.iter().filter(|edit| edit.can_be_proven());
    let addresses: BTreeSet<&str> = judged.map(|edit| edit.source.as_str()).collect();
    let sources = addresses
        .into_iter()
        .filter_map(|address| Some((address, Source::parse(address)?)));
    let mut pages: HashMap<&str, Option<Page>> = HashMap::new();
    for (address, source) in sources.take(MAX_READ) {
        let Ok(_place) = edits.places.try_acquire() else { break };
        if !edits.guard.may_read(network, 1) {
            break;
        }
        pages.insert(address, edits.reader.read(&source).await);
    }
    let check = |edit: &Edit| {
        let page = pages.get(edit.source.as_str()).filter(|_| edit.can_be_proven());
        let target = target(shelf, &edit.kind, edit.id);
        let (Some(Some(page)), Some(target)) = (page, target) else { return Check::Open };
        match is_about(page, &target) && edit.is_proven(page) {
            true => Check::Proven,
            false => Check::Doubtful,
        }
    };
    batch.iter().map(check).collect()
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

/// Takes a batch, or all of an editor on one day, off the pages. The log keeps both.
pub fn undo(data: &Path, name: &str) -> io::Result<usize> {
    log::undo(&data.join(FILE), name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_images_are_forgotten_in_all_sizes() {
        let catalogue = Path::new(env!("CARGO_MANIFEST_DIR"));
        let catalogue = catalogue.join("tests/catalogue-2026-11-05");
        let shelf = Shelf::open(&catalogue, &catalogue).unwrap();
        let links = |kind: &str, id: u32, field: &str, language: &str| {
            let edit = Edit {
                field: field.into(),
                language: language.into(),
                ..Edit::default()
            };
            image_links(&shelf, &target(&shelf, kind, id).unwrap(), &edit)
        };
        let english = ["/b/10/en/160.avif", "/b/10/en/320.avif", "/b/10/en/640.avif"];
        assert_eq!(links(WORK, 10, "cover", "en"), english);
        let german = links(WORK, 10, "cover", "de");
        assert!(german.contains(&"/b/10/de/320.avif".to_string()));
        assert!(german.contains(&"/b/2000010/de/320.avif".to_string()), "its own number");
        assert!(links(AUTHOR, 100, "photo", "").contains(&"/a/100/192.avif".to_string()));
        assert!(links(WORK, 10, "title", "en").is_empty());
    }
}
