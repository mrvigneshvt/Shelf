use crate::lab::{self, Fact, Lab};
use crate::library::{Library, Member};
use builder::LANGUAGES;
use builder::catalog::{SOURCE_LANGUAGES, detect_language};
use builder::translations::{Request, Translations};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const CHECK: Duration = Duration::from_secs(60);
const QUEUE_MODE: u32 = 0o750;
const REQUESTS_MODE: u32 = 0o640;

/// What the translation service finished so far: `translations-`, `bios-` and
/// `titles-<language>.bin` by file stem.
#[derive(Default)]
pub struct Translated {
    pub version: String,
    files: HashMap<String, Translations>,
}

pub type Listing = Vec<(String, Option<SystemTime>, u64)>;
type Queued = BTreeMap<String, Vec<Request>>;

impl Translated {
    pub fn text(&self, kind: &str, code: &str, number: u32) -> Option<&str> {
        self.files.get(&format!("{kind}-{code}"))?.get(number)
    }
}

pub fn native(text: &str, code: &str) -> bool {
    !text.is_empty()
        && detect_language(text).is_none_or(|found| SOURCE_LANGUAGES[found] == code)
}

fn known(code: &str) -> Option<&'static str> {
    LANGUAGES.iter().copied().find(|known| *known == code)
}

pub fn path(data: &Path) -> Option<PathBuf> {
    match std::env::var("SHELF_TRANSLATIONS") {
        Ok(value) if value.is_empty() => None,
        Ok(value) => Some(PathBuf::from(value)),
        Err(_) => Some(data.join("translations")),
    }
}

pub fn queue_path() -> Option<PathBuf> {
    let value = std::env::var("SHELF_TRANSLATE_QUEUE").ok();
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

pub fn listing(directory: &Path) -> Listing {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let mut found: Listing = entries
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let meta = entry.metadata().ok()?;
            name.ends_with(".bin").then(|| (name, meta.modified().ok(), meta.len()))
        })
        .collect();
    found.sort();
    found
}

pub fn load(directory: &Path, listing: &Listing) -> Translated {
    let mut hash = Sha256::new();
    let mut files = HashMap::new();
    for (name, modified, size) in listing {
        hash.update(format!("{name}{modified:?}{size}"));
        let bytes = std::fs::read(directory.join(name)).unwrap_or_default();
        let Some(translations) = Translations::parse(&bytes) else { continue };
        files.insert(name.trim_end_matches(".bin").to_string(), translations);
    }
    Translated { version: crate::hex(&hash.finalize()[..4]), files }
}

fn titled(library: &Library, id: u32, code: &str, fallback: &str) -> String {
    let members = library.members(id).into_iter();
    let found = members.filter(|&member| library.code(member) == code);
    let book = found.filter_map(|member| library.book(member)).next();
    book.map_or_else(|| fallback.to_string(), |book| book.title)
}

type Found<'a> = (&'a Fact, &'static str);

fn sourced<'a>(facts: &'a [Fact], field: &str) -> impl Iterator<Item = Found<'a>> {
    lab::all(facts, field).filter_map(|fact| Some((fact, known(&fact.language)?)))
}

fn queue(queued: &mut Queued, (name, request): (String, Request)) {
    let requests = queued.entry(name).or_default();
    if requests.last().is_none_or(|last| last.work != request.work) {
        requests.push(request);
    }
}

fn summary_request(
    library: &Library,
    done: &Translated,
    (id, facts): (u32, &[Fact]),
    (fact, source): Found,
    member: Member,
) -> Option<(String, Request)> {
    let code = library.code(member);
    let extras = library.extras(member).unwrap_or_default();
    let described = code == source
        || library.description(member).is_some()
        || extras.descriptions.iter().any(|(known, _)| known == code)
        || lab::text_in(facts, "summary", code).is_some()
        || done.text("translations", code, member.work).is_some();
    let book = library.book(member).filter(|_| !described)?;
    let request = Request {
        work: member.work,
        source_title: titled(library, id, source, &book.title),
        title: book.title,
        authors: book.authors.into_iter().map(|author| author.name).collect(),
        source_language: Some(source),
        text: fact.value.clone(),
    };
    Some((format!("requests-{code}"), request))
}

fn bio_request(
    library: &Library,
    done: &Translated,
    (number, facts): (u32, &[Fact]),
    (fact, source): Found,
    language: usize,
) -> Option<(String, Request)> {
    let code = library.catalogues[language].language.as_str();
    let author = library.author(number, Some(language))?;
    let stored = library.bio(number, &author.person.bio, code, done);
    let covered = code == source
        || lab::text_in(facts, "bio", code).is_some()
        || stored.translated
        || native(&stored.text, code);
    let names = std::iter::once(author.name.clone()).chain(author.person.names);
    let request = Request {
        work: number,
        source_title: author.name.clone(),
        title: author.name,
        authors: names.collect(),
        source_language: Some(source),
        text: fact.value.clone(),
    };
    (!covered).then(|| (format!("bios-{code}"), request))
}

/// Per requests file the lab summaries and bios the service should translate: into
/// every language a book or author page has that has neither a text of its own nor a
/// translation yet.
pub fn lab_requests(library: &Library, lab: &Lab, done: &Translated) -> Queued {
    let mut queued = Queued::new();
    for work in lab.works() {
        for found in sourced(work.1, "summary") {
            let members = library.members(work.0).into_iter();
            let requests = members
                .filter_map(|member| summary_request(library, done, work, found, member));
            requests.for_each(|request| queue(&mut queued, request));
        }
    }
    for author in lab.authors() {
        for found in sourced(author.1, "bio") {
            let languages = library.author_languages(author.0).into_iter();
            let requests = languages.filter_map(|language| {
                bio_request(library, done, author, found, language)
            });
            requests.for_each(|request| queue(&mut queued, request));
        }
    }
    queued
}

fn shared(path: &Path, mode: u32) -> std::io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Replaces the requests files in `queue` with `queued`, readable by the service's group.
pub fn write_queue(queue: &Path, queued: &Queued) -> std::io::Result<()> {
    std::fs::create_dir_all(queue)?;
    shared(queue, QUEUE_MODE)?;
    for entry in std::fs::read_dir(queue)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stem = name.trim_end_matches(".jsonl");
        if name.ends_with(".jsonl") && !queued.contains_key(stem) {
            std::fs::remove_file(entry.path())?;
        }
    }
    for (stem, requests) in queued {
        let lines =
            requests.iter().filter_map(|request| serde_json::to_string(request).ok());
        let lines: String = lines.map(|line| line + "\n").collect();
        let partial = queue.join(format!("{stem}.partial"));
        std::fs::write(&partial, lines)?;
        shared(&partial, REQUESTS_MODE)?;
        std::fs::rename(&partial, queue.join(format!("{stem}.jsonl")))?;
    }
    Ok(())
}

fn queue_state(app: &crate::App) -> Option<String> {
    let library = app.library()?;
    let (lab, translated) = (app.lab(), app.translated());
    Some(format!(
        "{}{}{}{}",
        library.release, library.version, lab.version, translated.version
    ))
}

async fn requeue(app: &Arc<crate::App>, queue: &Path) {
    let (app, queue) = (app.clone(), queue.to_path_buf());
    let written = tokio::task::spawn_blocking(move || {
        let library = app.library()?;
        let queued = lab_requests(&library, &app.lab(), &app.translated());
        Some(write_queue(&queue, &queued))
    });
    if let Ok(Some(Err(error))) = written.await {
        eprintln!("translation queue not written: {error}");
    }
}

/// Reloads the service's results whenever a file changes and, with a queue, rewrites
/// the lab's requests whenever the catalogue, the lab or the results change.
pub async fn keep_current(
    app: Arc<crate::App>,
    directory: PathBuf,
    queue: Option<PathBuf>,
) {
    let (mut seen, mut queued) = (None, None);
    loop {
        let current = listing(&directory);
        if seen.as_ref() != Some(&current) {
            let (reading, files) = (directory.clone(), current.clone());
            let loaded =
                tokio::task::spawn_blocking(move || load(&reading, &files)).await;
            app.replace_translated(loaded.unwrap_or_default());
            seen = Some(current);
        }
        let state = queue_state(&app);
        if let Some(queue) = queue.as_ref().filter(|_| state.is_some() && state != queued)
        {
            requeue(&app, queue).await;
            queued = state;
        }
        tokio::time::sleep(CHECK).await;
    }
}
