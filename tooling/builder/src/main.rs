mod qa;
mod run;
mod supplement;

use builder::language_index;
use builder::reader::{WEB, WEB_RANKS};
use builder::union;
use builder::{Built, LANGUAGE_COUNT, LANGUAGES, catalog, dumps, enrichment};
use builder::{
    libraries, parallel, people, release, segment, sidecar, tags, translations,
};
use catalog::{DESCRIPTION_MIN_SCORE, Entry};
use dumps::{Authors, Book, Context, Isbns, Shapes, Signal, Titles, WorkFacts};
use enrichment::{Enrichment, GutenbergBook};
use libraries::{Details, Library, Source, is_open_library};
use release::{CORE, Merged, PACKS, Published, Selection, State, Tracked};
use run::timed;
use segment::{Meta, Popularity, Work};
use sidecar::{EDITION_CAP, Edition, Extras, Links, Person};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::thread;
use translations::{Request, Translations};

/// Languages built from one pass over the works dump: a group's library records and
/// books have to fit in memory next to the editions of every language.
const GROUPS: [&[&str]; 4] = [
    &["en"],
    &["fr", "es", "pt", "nl"],
    &["de", "pl", "sv", "fi", "cs", "et", "lv", "lt", "ru"],
    &[
        "ja", "zh", "ko", "hi", "te", "it", "da", "no", "hu", "ro", "tr", "hr", "ca",
        "el", "uk", "bg", "sr", "ar", "he",
    ],
];
const REPLAY: &str = "works.jsonl";
const BUDGET_BYTES: usize = 75_000_000;
const CORE_BYTES: usize = 3_000_000;
const CORE_WORKS: usize = 20_000;
const ESTIMATED_BYTES_PER_WORK: usize = 70;
const FITTING_ROUNDS: usize = 7;
const DISPLACING_ROUNDS: usize = 3;
/// Part of the published works that makes way at once: a full catalogue is over its budget
/// and has to get below `FILL_TARGET` before anything new fits.
const DISPLACED_SHARE: usize = 30;
const PAGES_FILE_BYTES: usize = 25 * 1024 * 1024;
const FILL_TARGET: f64 = 0.985;
const FILLED_ENOUGH: f64 = 0.97;

/// One catalogue build: every language in `built` from the dumps in `source`.
pub struct Build {
    pub source: String,
    pub output: PathBuf,
    pub rebase: bool,
    pub previous: PathBuf,
    pub month: String,
    pub libraries: Vec<(Source, String)>,
    pub cache: PathBuf,
    pub built: Built,
    pub wikidata: Option<PathBuf>,
    pub gutenberg: Option<String>,
    pub parallel: usize,
}

fn usage() -> ! {
    eprintln!(
        "usage: builder run <data dir> [--languages en,de,...] \
         [--release YYYY-MM-DD[-N]] \
         [--rebase] [--threads <count>] [--parallel <languages>] [--work <dir>] \
         [--translate-minutes <minutes>] [--translate-until <HH:MM>]\n       \
         builder union <extract dir> <union>=<dump>...\n       \
         builder survey <library>=<file>[,<file>]...\n       \
         builder fetch <data dir> [--only <name>,...] [--dry-run] \
         | --layout <data dir>\n       \
         builder web <release dir> <output file> [--bios <dir>]\n       \
         builder qa <release dir> [qa dir]"
    );
    std::process::exit(2)
}

#[derive(Clone, Copy)]
struct Job<'a> {
    language: usize,
    month: &'a str,
    base: &'a str,
    previous: Option<&'a State>,
    books: &'a [Book],
    authors: &'a Authors,
    isbns: &'a Isbns,
    output: &'a Path,
    translations: &'a Translations,
    aliases: &'a [(u32, u32)],
    titles: &'a Titles,
    enrichment: &'a Enrichment,
    details: &'a HashMap<u32, Details>,
    people: &'a HashMap<u32, Person>,
}

#[derive(Clone, Copy)]
struct Placed<'a> {
    pack: u8,
    work: Work<'a>,
    book: &'a Book,
}

fn native_description<'a>(job: &Job<'a>, book: &'a Book) -> Option<&'a str> {
    if !book.description.is_empty() && book.description_language == Some(job.language) {
        return Some(&book.description);
    }
    let mut editions = job.titles.descriptions(book.work).iter();
    let edition = editions.find(|(language, _)| *language == job.language);
    if let Some((_, text)) = edition {
        return Some(text);
    }
    let library = job.details.get(&book.work).and_then(|details| {
        let mut found = details.descriptions.iter();
        found.find(|(language, _)| *language == job.language)
    });
    if let Some((_, text)) = library {
        return Some(text);
    }
    let gutenberg = job.enrichment.gutenberg.get(&book.work)?.first()?;
    let english = job.language == language_index("en") && !gutenberg.summary.is_empty();
    english.then_some(gutenberg.summary.as_str())
}

fn description<'a>(job: &Job<'a>, book: &'a Book) -> (&'a str, bool) {
    if book.scores[job.language] < DESCRIPTION_MIN_SCORE {
        return ("", false);
    }
    if let Some(text) = native_description(job, book) {
        return (text, false);
    }
    let translated = job.translations.get(book.work);
    let native = |text: &&str| {
        catalog::detect_language(text).is_none_or(|language| language == job.language)
    };
    match translated.filter(native) {
        Some(text) => (text, true),
        None => ("", false),
    }
}

fn placed_works<'a>(job: &Job<'a>, selection: &'a Selection) -> Vec<Placed<'a>> {
    let mut placed: Vec<Placed> = selection
        .chosen
        .iter()
        .map(|chosen| {
            let (entry, book) = (chosen.entry, chosen.book);
            let retitled = entry.title != book.title;
            let (description, translated) = description(job, book);
            let work = Work {
                id: book.work,
                title: &entry.title,
                subtitle: if retitled { "" } else { &book.subtitle },
                alternate: &entry.alternate,
                authors: &book.authors,
                year: book.year,
                cover: entry.cover,
                tags: &book.tags,
                themes: &book.themes,
                series: chosen
                    .series
                    .map(|(slot, order)| (&selection.series[slot], order)),
                description,
                translated,
                isbns: job.isbns.of(book.work, job.language),
                library_cover: book
                    .library_cover
                    .filter(|cover| entry.cover == 0 && cover.language == job.language)
                    .map(|cover| (cover.source, cover.key)),
            };
            Placed { pack: chosen.pack, work, book }
        })
        .collect();
    placed.sort_by_key(|placed| placed.work.id);
    placed
}

fn export_requests(job: &Job, placed: &[Placed]) {
    let mut untranslated: Vec<&Placed> = placed
        .iter()
        .filter(|placed| {
            placed.work.description.is_empty()
                && placed
                    .book
                    .description_language
                    .is_some_and(|source| source != job.language)
                && placed.book.scores[job.language] >= DESCRIPTION_MIN_SCORE
        })
        .collect();
    untranslated.sort_by(|left, right| {
        let score = |placed: &Placed| placed.book.scores[job.language];
        score(right).total_cmp(&score(left))
    });
    let requests: Vec<Request> = untranslated
        .into_iter()
        .map(|placed| translations::request(placed.book, placed.work.title, job.authors))
        .collect();
    let file = format!("requests-{}.jsonl", LANGUAGES[job.language]);
    translations::write_requests(&job.output.join(file), &requests);
}

fn build_packs(job: &Job, placed: &[Placed], tombstones: &[Vec<u32>]) -> Vec<Vec<u8>> {
    thread::scope(|scope| {
        let handles: Vec<_> = (0..PACKS.len())
            .map(|pack| {
                scope.spawn(move || {
                    let works: Vec<Work> = placed
                        .iter()
                        .filter(|placed| placed.pack as usize == pack)
                        .map(|placed| placed.work)
                        .collect();
                    if works.is_empty() && tombstones[pack].is_empty() {
                        return Vec::new();
                    }
                    let meta = Meta {
                        language: job.language,
                        pack: PACKS[pack],
                        month: job.month,
                        base: job.base,
                    };
                    segment::segment(&meta, &works, &tombstones[pack], job.authors)
                })
            })
            .collect();
        handles.into_iter().map(|handle| handle.join().expect("pack build")).collect()
    })
}

fn adjusted(limit: usize, size: usize, cap: usize, works: usize, target: f64) -> usize {
    let bytes_per_work = size as f64 / works.max(1) as f64;
    let change = (target * cap as f64 - size as f64) / bytes_per_work;
    (limit as f64 + change).max(0.0) as usize
}

fn pack_budget(total: usize, largest: usize) -> usize {
    let scaled = total as f64 * PAGES_FILE_BYTES as f64 / largest.max(1) as f64;
    BUDGET_BYTES.min(scaled as usize)
}

fn largest_pack<'a>(job: &Job<'a>, selection: &'a Selection) -> usize {
    let placed = placed_works(job, selection);
    let (changed, tombstones) = changes(job, &placed, &tracked(job, &placed));
    build_packs(job, &changed, &tombstones).iter().map(Vec::len).max().unwrap_or_default()
}

/// New works never go into the core of an update, so leaving them out cannot shrink it.
fn fits_core(size: usize, is_update: bool) -> bool {
    is_update || size <= CORE_BYTES
}

fn fit(job: &Job, entries: &[Entry]) -> (usize, usize, Merged) {
    let published = job;
    let unbudgeted = Isbns::default();
    let job = &Job { isbns: &unbudgeted, ..*job };
    let fresh = entries.iter().filter(|entry| entry.sticky.is_none()).count();
    let sticky = entries.len() - fresh;
    let no_tombstones = vec![Vec::new(); PACKS.len()];
    let mut limit =
        (BUDGET_BYTES / ESTIMATED_BYTES_PER_WORK).saturating_sub(sticky).min(fresh);
    let mut core_limit = if job.previous.is_none() { CORE_WORKS } else { 0 };
    let mut merged = job.previous.map_or([false; PACKS.len()], release::previous_merged);
    let mut best: Option<(usize, usize, Merged)> = None;
    let mut smallest_core: Option<(usize, usize, Merged, usize)> = None;
    for round in 1..=FITTING_ROUNDS {
        let selection = release::select(entries, job.books, limit, core_limit, &merged);
        let placed = placed_works(job, &selection);
        let sizes: Vec<usize> =
            build_packs(job, &placed, &no_tombstones).iter().map(Vec::len).collect();
        let total: usize = sizes.iter().sum();
        let largest = largest_pack(published, &selection);
        let budget = pack_budget(total, largest);
        let core_works = placed.iter().filter(|placed| placed.pack == CORE).count();
        let is_core_small = fits_core(sizes[CORE as usize], job.previous.is_some());
        let fits = total <= budget && is_core_small;
        eprintln!(
            "{} round {round}: {} works, core {core_works} works {} bytes, \
             total {total} bytes",
            LANGUAGES[job.language],
            placed.len(),
            sizes[CORE as usize]
        );
        let unmerged = merged;
        release::merge_small(&mut merged, &sizes);
        let settled = merged == unmerged;
        if settled && fits && best.is_none_or(|(known, ..)| limit > known) {
            best = Some((limit, core_limit, merged));
        }
        let core_size = sizes[CORE as usize];
        let smaller = smallest_core.is_none_or(|(.., known)| core_size < known);
        if settled && total <= budget && smaller {
            smallest_core = Some((limit, core_limit, merged, core_size));
        }
        let filled = limit == fresh || total as f64 >= FILLED_ENOUGH * budget as f64;
        if settled && fits && filled {
            break;
        }
        if core_size > CORE_BYTES {
            core_limit =
                adjusted(core_limit, core_size, CORE_BYTES, core_works, FILLED_ENOUGH);
        }
        limit = adjusted(limit, total, budget, placed.len(), FILL_TARGET).min(fresh);
    }
    let fallback = smallest_core.filter(|_| best.is_none());
    if let Some((limit, core_limit, merged, core_size)) = fallback {
        eprintln!(
            "{}: core stays {core_size} bytes over {CORE_BYTES}, keeping the smallest",
            LANGUAGES[job.language]
        );
        return (limit, core_limit, merged);
    }
    best.unwrap_or((0, 0, merged))
}

fn is_well_read(entry: &Entry) -> bool {
    entry.score >= DESCRIPTION_MIN_SCORE
}

/// Gives up the places of the `count` least read works of the release before. They are
/// new ones from then on, which only fit after better read ones.
fn displace(entries: &mut [Entry], count: usize) {
    let is_weak = |entry: &Entry| entry.sticky.is_some() && !is_well_read(entry);
    let weak = entries.iter().enumerate().filter(|(_, entry)| is_weak(entry));
    let mut weak: Vec<(usize, f32)> =
        weak.map(|(index, entry)| (index, entry.score)).collect();
    weak.sort_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
    for (index, _) in weak.into_iter().take(count) {
        entries[index].displaced = entries[index].sticky.take();
    }
}

/// Fits a catalogue. Published works stay, but where they leave no room for new well read
/// ones the least read make way.
fn fit_well_read(job: &Job, entries: &mut [Entry]) -> (usize, usize, Merged) {
    let is_wanted = |entry: &&Entry| entry.sticky.is_none() && is_well_read(entry);
    let wanted = entries.iter().filter(is_wanted).count();
    let published = entries.iter().filter(|entry| entry.sticky.is_some()).count();
    let mut fitted = fit(job, entries);
    for _ in 0..DISPLACING_ROUNDS {
        let missing = wanted.saturating_sub(fitted.0);
        if missing == 0 {
            break;
        }
        eprintln!("{}: no room for {missing} well read works", LANGUAGES[job.language]);
        displace(entries, published / DISPLACED_SHARE);
        fitted = fit(job, entries);
    }
    fitted
}

fn publish(job: &Job, pack: &str, bytes: &[u8]) -> Published {
    let file = format!("{}-{pack}-{}.bin", LANGUAGES[job.language], job.month);
    assert!(
        bytes.len() <= PAGES_FILE_BYTES,
        "{file} has {} bytes, over the {PAGES_FILE_BYTES} byte mirror limit: split its pack",
        bytes.len()
    );
    std::fs::write(job.output.join(&file), bytes)
        .unwrap_or_else(|error| panic!("write {file}: {error}"));
    eprintln!("{file}: {} bytes", bytes.len());
    Published {
        language: job.language,
        pack: pack.to_string(),
        month: job.month.to_string(),
        file,
    }
}

fn tracked(job: &Job, placed: &[Placed]) -> Vec<Tracked> {
    placed
        .iter()
        .map(|placed| Tracked {
            work: placed.work.id,
            pack: placed.pack,
            hash: segment::content_hash(&placed.work, job.authors),
        })
        .collect()
}

fn changes<'a>(
    job: &Job,
    placed: &[Placed<'a>],
    tracked: &[Tracked],
) -> (Vec<Placed<'a>>, Vec<Vec<u32>>) {
    match job.previous {
        Some(previous) => delta(previous, placed, tracked),
        None => (placed.to_vec(), vec![Vec::new(); PACKS.len()]),
    }
}

fn delta<'a>(
    previous: &State,
    placed: &[Placed<'a>],
    tracked: &[Tracked],
) -> (Vec<Placed<'a>>, Vec<Vec<u32>>) {
    let mut tombstones = vec![Vec::new(); PACKS.len()];
    let is_gone = |old: &&Tracked| {
        tracked.binary_search_by_key(&old.work, |known| known.work).is_err()
    };
    for gone in previous.works.iter().filter(is_gone) {
        tombstones[gone.pack as usize].push(gone.work);
    }
    let changed = placed
        .iter()
        .zip(tracked)
        .filter(|(_, new)| previous.get(new.work).is_none_or(|old| old.hash != new.hash))
        .map(|(placed, _)| *placed)
        .collect();
    (changed, tombstones)
}

fn ranks(job: &Job, placed: &[Placed]) -> Vec<u8> {
    let rows: Vec<Popularity> = placed
        .iter()
        .map(|&Placed { work, book, .. }| Popularity {
            id: work.id,
            score: book.scores[job.language],
            readers: book.signal.readers(),
            ratings: book.signal.ratings,
            mean_rating: book.signal.mean_rating(),
            editions: book.editions,
        })
        .collect();
    let works: Vec<Work> = placed.iter().map(|placed| placed.work).collect();
    segment::ranks(job.language, job.month, &works, &rows, job.authors, job.aliases)
}

fn localize(job: &Job, entries: &mut [Entry]) {
    let code = LANGUAGES[job.language];
    for entry in entries {
        let book = &job.books[entry.book];
        let Some(linked) = job.enrichment.wikidata.works.get(&book.work) else {
            continue;
        };
        let series = linked.series.iter().find(|series| series.language == code);
        if let Some(series) = series.filter(|_| entry.series.is_empty()) {
            entry.series = series.name.clone();
            entry.series_position = series.position;
        }
        let label = linked.labels.iter().find(|(language, _)| language == code);
        let Some((_, label)) = label else {
            continue;
        };
        if let Some(title) = catalog::localized_title(&entry.title, label, job.language) {
            entry.alternate = std::mem::replace(&mut entry.title, title);
        }
    }
}

fn build_language(job: &Job) -> Option<Vec<Published>> {
    let language = job.language;
    let code = LANGUAGES[language];
    let previous = job.previous;
    let mut entries = timed(&format!("{code} candidates"), || {
        catalog::candidates(job.books, job.titles, job.authors, language, previous)
    });
    localize(job, &mut entries);
    let merged = catalog::merge_duplicates(&mut entries, job.books, job.isbns, language);
    eprintln!("{code}: {} candidates, {} duplicates merged", entries.len(), merged.len());
    catalog::number_volumes(&mut entries, job.books);
    let aliases = libraries::with_merges(job.aliases, &merged);
    let job = &Job { aliases: &aliases, ..*job };
    let (limit, core_limit, merged) =
        timed(&format!("{code} fit"), || fit_well_read(job, &mut entries));
    if job.previous.is_some_and(|previous| release::previous_merged(previous) != merged) {
        eprintln!("{}: pack merge changed, rebasing", LANGUAGES[language]);
        return None;
    }
    let selection = release::select(&entries, job.books, limit, core_limit, &merged);
    let placed = placed_works(job, &selection);
    export_requests(job, &placed);
    let tracked = tracked(job, &placed);
    let (changed, tombstones) = changes(job, &placed, &tracked);

    let segments =
        timed(&format!("{code} packs"), || build_packs(job, &changed, &tombstones));
    let mut published: Vec<Published> = segments
        .iter()
        .enumerate()
        .filter(|(_, bytes)| !bytes.is_empty())
        .map(|(pack, bytes)| publish(job, PACKS[pack], bytes))
        .collect();
    published.push(publish(job, "ranks", &ranks(job, &placed)));
    timed(&format!("{code} website"), || write_website(job, &entries, &tracked));
    let state = State {
        base: job.base.to_string(),
        taxonomy: tags::fingerprint(),
        works: tracked,
        aliases: job.aliases.to_vec(),
    };
    state.save(&job.output.join(format!("state-{}.bin", LANGUAGES[language])));
    Some(published)
}

/// Writes what only the website reads: the works phones have no room for, the ranks of all
/// works and their sidecars.
fn write_website(job: &Job, entries: &[Entry], on_phones: &[Tracked]) {
    let nothing_merged = [false; PACKS.len()];
    let selection = release::select(entries, job.books, usize::MAX, 0, &nothing_merged);
    let placed = placed_works(job, &selection);
    write_sidecars(job, &placed);
    let is_on_phones = |work: &Work| {
        on_phones.binary_search_by_key(&work.id, |known| known.work).is_ok()
    };
    let works = placed.iter().map(|placed| placed.work);
    let works: Vec<Work> = works.filter(|work| !is_on_phones(work)).collect();
    if works.is_empty() {
        return;
    }
    let (language, month) = (job.language, job.month);
    let meta = Meta { language, pack: WEB, month, base: month };
    let files = [
        (WEB, segment::segment(&meta, &works, &[], job.authors)),
        (WEB_RANKS, ranks(job, &placed)),
    ];
    for (pack, bytes) in files {
        let file = format!("{}-{pack}-{month}.bin", LANGUAGES[language]);
        eprintln!("{file}: {} bytes", bytes.len());
        std::fs::write(job.output.join(&file), bytes)
            .unwrap_or_else(|error| panic!("write {file}: {error}"));
    }
}

fn language_code(code: &str) -> String {
    let known = catalog::TARGET_CODES.iter().position(|&target| target == code);
    known.map_or_else(|| code.to_string(), |index| LANGUAGES[index].to_string())
}

fn open_library_ids(job: &Job, work: u32) -> Vec<u32> {
    let aliased = job.aliases.iter().filter(|&&(_, to)| to == work);
    let ids = std::iter::once(work).chain(aliased.map(|&(from, _)| from));
    ids.filter(|&id| is_open_library(id)).collect()
}

fn original_title(job: &Job, work: u32, details: Option<&Details>) -> String {
    let local = details.map(|details| details.original.clone()).unwrap_or_default();
    if !local.is_empty() {
        return local;
    }
    let Some(linked) = job.enrichment.wikidata.works.get(&work) else {
        return String::new();
    };
    let labelled =
        linked.labels.iter().find(|(language, _)| *language == linked.language);
    labelled.map_or_else(String::new, |(_, label)| label.clone())
}

fn gutenberg_ids(job: &Job, work: u32) -> Vec<u32> {
    let linked = job.enrichment.wikidata.works.get(&work);
    let mut ids = linked.map_or_else(Vec::new, |linked| linked.gutenberg.clone());
    let matched = job.enrichment.gutenberg.get(&work).into_iter().flatten();
    ids.extend(matched.map(|book| book.id));
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn majority_language(job: &Job, book: &Book) -> Option<usize> {
    let local = job.titles.of(book.work).iter().map(|record| record.language as usize);
    book.main_language.or_else(|| libraries::most_common(local))
}

fn links_of(job: &Job, placed: &Placed) -> Links {
    let (work, book) = (&placed.work, placed.book);
    let details = job.details.get(&work.id);
    let linked = job.enrichment.wikidata.works.get(&work.id);
    let first = work.authors.first().copied();
    let name = first.and_then(|id| job.authors.get(id)).map(|author| author.name);
    let mut authorities =
        details.map_or_else(Vec::new, |details| details.authorities.clone());
    if let Some(author) = first.filter(|&id| is_open_library(id)) {
        authorities.push(format!("ol:OL{author}A"));
        authorities.extend(job.enrichment.author_ids(author).iter().cloned());
    }
    authorities.sort();
    authorities.dedup();
    let (series, position) = match work.series {
        Some((series, order)) => (series.name.as_str(), order),
        None => {
            details.map_or(("", 0), |details| (details.series.as_str(), details.volume))
        }
    };
    let original_language = details
        .map(|details| language_code(&details.original_language))
        .filter(|language| !language.is_empty())
        .or_else(|| linked.map(|linked| linked.language.clone()))
        .unwrap_or_default();
    Links {
        work: work.id,
        wikidata: linked.map_or(0, |linked| linked.item),
        open_library: open_library_ids(job, work.id),
        gutenberg: gutenberg_ids(job, work.id),
        original_title: libraries::match_key(&original_title(job, work.id, details)),
        original_language,
        authorities,
        author: name.map(libraries::name_key).unwrap_or_default(),
        series: catalog::series_key(series),
        position,
        records: details.map_or(0, |details| details.records) + u32::from(book.editions),
        language: majority_language(job, book)
            .and_then(|language| LANGUAGES.get(language))
            .map_or_else(String::new, |code| code.to_string()),
        originals: details.map_or_else(Vec::new, |details| details.originals.clone()),
        compilation: details.is_some_and(|details| details.compilation)
            || libraries::is_compilation_title(work.title),
    }
}

fn descriptions(
    job: &Job,
    placed: &Placed,
    details: Option<&Details>,
) -> Vec<(String, String)> {
    let book = placed.book;
    let native =
        book.description_language.map(|language| (language, book.description.clone()));
    let translated =
        placed.work.translated.then_some((job.language, placed.work.description));
    let library =
        details.into_iter().flat_map(|details| details.descriptions.iter().cloned());
    let gutenberg = job.enrichment.gutenberg.get(&book.work).into_iter().flatten();
    let english = crate::language_index("en");
    let gutenberg = gutenberg.map(|book| (english, book.summary.clone()));
    let candidates = native
        .into_iter()
        .chain(job.titles.descriptions(book.work).iter().cloned())
        .chain(library)
        .chain(gutenberg)
        .chain(translated.map(|(language, text)| (language, text.to_string())));
    let mut chosen: Vec<(String, String)> = Vec::new();
    for (language, text) in candidates.filter(|(_, text)| !text.is_empty()) {
        let code = catalog::SOURCE_LANGUAGES[language].to_string();
        if !chosen.iter().any(|(known, _)| *known == code) {
            chosen.push((code, text));
        }
    }
    chosen
}

fn imprinted(isbns: &Isbns, edition: &mut Edition) {
    let found = catalog::isbn_key(&edition.isbn).and_then(|key| isbns.imprint(key));
    let Some(printing) = found else {
        return;
    };
    if edition.publisher.is_empty() {
        edition.publisher = printing.publisher.to_string();
    }
    if edition.year == 0 {
        edition.year = printing.year;
    }
    if edition.format == 0 {
        edition.format = printing.format;
    }
    if edition.cover == 0 {
        edition.cover = printing.cover;
    }
    if edition.language.is_empty() {
        edition.language =
            printing.language.map(libraries::language_code).unwrap_or_default();
    }
    if edition.identifier.is_empty() && printing.edition > 0 {
        edition.identifier = format!("ol:OL{}M", printing.edition);
    }
}

fn extras_of(job: &Job, placed: &Placed) -> Extras {
    let work = &placed.work;
    let details = job.details.get(&work.id);
    let linked = job.enrichment.wikidata.works.get(&work.id);
    let mut identifiers: Vec<String> =
        open_library_ids(job, work.id).iter().map(|id| format!("ol:OL{id}W")).collect();
    identifiers.extend(linked.map(|linked| format!("wikidata:Q{}", linked.item)));
    identifiers.extend(gutenberg_ids(job, work.id).iter().map(|id| format!("pg:{id}")));
    let own = |(language, edition): &(usize, Edition)| {
        (*language == job.language).then(|| edition.clone())
    };
    let mut editions: Vec<Edition> = details
        .into_iter()
        .flat_map(|details| details.editions.iter().filter_map(own))
        .collect();
    for &isbn in work.isbns {
        let isbn = catalog::isbn13(isbn);
        if !editions.iter().any(|edition| edition.isbn == isbn) {
            editions.push(Edition { isbn, ..Edition::default() });
        }
    }
    editions.iter_mut().for_each(|edition| imprinted(job.isbns, edition));
    sidecar::without_reprints(&mut editions);
    editions.truncate(EDITION_CAP);
    let contributors = contributors(job, work.id, details);
    Extras {
        work: work.id,
        descriptions: descriptions(job, placed, details),
        identifiers,
        titles: linked.map_or_else(Vec::new, |linked| linked.labels.clone()),
        translators: translators(job, details, &contributors),
        original_title: original_title(job, work.id, details),
        editions,
        contributors,
    }
}

fn translators(
    job: &Job,
    details: Option<&Details>,
    contributors: &[(String, String)],
) -> Vec<String> {
    let library = details.into_iter().flat_map(|details| &details.translators);
    let library = library.filter(|(language, _)| *language == job.language);
    let credited = contributors.iter().filter(|(role, _)| role == "translator");
    let names = library.map(|(_, name)| name).chain(credited.map(|(_, name)| name));
    let mut found: Vec<String> = Vec::new();
    for name in names {
        if !found.iter().any(|known| people::same_name(known, name)) {
            found.push(name.clone());
        }
    }
    found
}

fn contributors(
    job: &Job,
    work: u32,
    details: Option<&Details>,
) -> Vec<(String, String)> {
    let library = details.into_iter().flat_map(|details| details.contributors.iter());
    let open_library = job.titles.contributors.get(&work).into_iter().flatten();
    let own =
        library.chain(open_library).filter(|(language, _)| *language == job.language);
    let mut found: Vec<(String, String)> = Vec::new();
    for (_, (role, name)) in own {
        let known = found.iter().any(|(_, seen)| people::same_name(seen, name));
        if !known && found.len() < people::MAX_CONTRIBUTORS {
            found.push((role.to_string(), name.clone()));
        }
    }
    found
}

/// Author page data of every credited author: Open Library record, Wikidata ids and the
/// authority ids libraries give the first author.
fn people_of(job: &Job, placed: &[Placed]) -> Vec<Person> {
    let mut found: BTreeMap<u32, Person> = BTreeMap::new();
    for placed in placed {
        let authorities = job.details.get(&placed.work.id).map(|d| &d.authorities);
        for (index, &number) in placed.work.authors.iter().enumerate() {
            let person = found.entry(number).or_insert_with(|| {
                let mut person = job.people.get(&number).cloned().unwrap_or_default();
                person.number = number;
                person
                    .identifiers
                    .extend(job.enrichment.author_ids(number).iter().cloned());
                person
            });
            if index == 0 {
                person.identifiers.extend(authorities.into_iter().flatten().cloned());
            }
        }
    }
    let mut people: Vec<Person> = found.into_values().collect();
    for person in &mut people {
        person.identifiers.sort();
        person.identifiers.dedup();
    }
    people.retain(|person| {
        person.died > 0
            || !person.bio.is_empty()
            || !person.names.is_empty()
            || !person.identifiers.is_empty()
    });
    people
}

fn write_sidecar(job: &Job, kind: &str, magic: &[u8; 4], records: Vec<(u32, Vec<u8>)>) {
    let language = LANGUAGES[job.language];
    let (file, count) = (format!("{kind}-{language}.bin"), records.len());
    let bytes = sidecar::file(magic, job.month, language, records);
    std::fs::write(job.output.join(&file), &bytes)
        .unwrap_or_else(|error| panic!("write {file}: {error}"));
    eprintln!("{file}: {count} records, {} bytes", bytes.len());
}

/// Records are encoded as soon as they are made: all of a large catalogue do not fit in
/// memory otherwise.
fn write_sidecars(job: &Job, placed: &[Placed]) {
    let links = |placed: &Placed| (placed.work.id, links_of(job, placed).encode());
    write_sidecar(job, "links", sidecar::LINKS, parallel::map(placed, links));
    let extras = |placed: &Placed| (placed.work.id, extras_of(job, placed).encode());
    write_sidecar(job, "extras", sidecar::EXTRAS, parallel::map(placed, extras));
    let people = people_of(job, placed);
    let people = people.iter().map(|person| (person.number, person.encode()));
    write_sidecar(job, "people", sidecar::PEOPLE, people.collect());
}

fn sticky_works(ids: impl Iterator<Item = u32>) -> Vec<bool> {
    let mut sticky = Vec::new();
    for id in ids {
        if sticky.len() <= id as usize {
            sticky.resize(id as usize + 1, false);
        }
        sticky[id as usize] = true;
    }
    sticky
}

fn log_outcome(outcome: &libraries::Outcome) {
    for (language, code) in LANGUAGES.iter().enumerate() {
        let (enriched, added) = (outcome.enriched[language], outcome.added[language]);
        if enriched + added > 0 {
            eprintln!("{code}: {enriched} works enriched, {added} added from libraries");
        }
    }
}

/// What every language is built from: the facts of all editions, authors and signals.
struct Base {
    signals: HashMap<u32, Signal>,
    facts: WorkFacts,
    shapes: Shapes,
    authors: Authors,
    gutenberg: Vec<GutenbergBook>,
    enrichment: Enrichment,
}

/// One language group: the titles and ISBNs of its editions, and its books from a pass
/// over the works dump.
struct Group {
    titles: Titles,
    isbns: Isbns,
    states: Vec<Option<State>>,
    books: Vec<Book>,
    details: HashMap<u32, Details>,
    renamed: Vec<Vec<(u32, u32)>>,
    people: HashMap<u32, Person>,
}

fn build_catalogue(options: &Build, base: &Base, group: &Group, language: usize) {
    let code = LANGUAGES[language];
    let month = options.month.as_str();
    let state = group.states[language].as_ref();
    let same_year = |state: &&State| state.base[..4] == month[..4];
    let same_tags = |state: &&State| state.taxonomy == tags::fingerprint();
    let previous = state.filter(same_year).filter(same_tags).filter(|_| !options.rebase);
    let known = state.map_or(&[][..], |state| state.aliases.as_slice());
    let aliases = libraries::aliases(known, &group.renamed[language], &group.books);
    let local = base.enrichment.wikidata.author_names(code, &base.authors);
    let translations = options.previous.join(format!("translations-{code}.bin"));
    let job = Job {
        language,
        month,
        base: previous.map_or(month, |state| state.base.as_str()),
        previous,
        books: &group.books,
        authors: &base.authors.localized(local),
        isbns: &group.isbns,
        output: &options.output,
        translations: &Translations::load(&translations),
        aliases: &aliases,
        titles: &group.titles,
        enrichment: &base.enrichment,
        details: &group.details,
        people: &group.people,
    };
    let fresh = Job { previous: None, base: month, ..job };
    let (published, rebased) = match build_language(&job) {
        Some(published) => (published, previous.is_none()),
        None => {
            (build_language(&fresh).expect("fresh build has no previous merge"), true)
        }
    };
    release::write_manifest(
        &options.previous,
        &options.output,
        language,
        rebased,
        &published,
    );
}

fn group_states(options: &Build, languages: &[usize]) -> Vec<Option<State>> {
    let state = |language: usize| {
        let file = format!("state-{}.bin", LANGUAGES[language]);
        State::load(&options.previous.join(file))
            .filter(|_| languages.contains(&language))
    };
    (0..LANGUAGE_COUNT).map(state).collect()
}

/// One pass over the works dump for `languages`, their books joined with `library`.
fn scan_group(
    options: &Build,
    base: &mut Base,
    languages: &[usize],
    mut library: Library,
    (mut titles, mut isbns): (Titles, Isbns),
) -> Group {
    let states = group_states(options, languages);
    let tracked = || {
        let works = states.iter().flatten().flat_map(|state| &state.works);
        works.map(|tracked| tracked.work)
    };
    let sticky = sticky_works(tracked().filter(|&id| is_open_library(id)));
    let synthetic: HashSet<u32> = tracked().filter(|&id| !is_open_library(id)).collect();
    let mut built = [false; LANGUAGE_COUNT];
    languages.iter().for_each(|&language| built[language] = true);

    library.link_authors(base.enrichment.wikidata.authors.clone());
    library.name_authors(base.enrichment.wikidata.author_labels.clone());
    timed("match library editions", || library.match_editions(&isbns));
    let context = Context {
        signals: &base.signals,
        facts: &base.facts,
        authors: &base.authors,
        shapes: &base.shapes,
        sticky: &sticky,
        titles: &titles,
        library: &library,
        built: &built,
    };
    let replay = options.output.join(REPLAY);
    let works = timed("scan works", || dumps::works(&options.source, &replay, &context));
    let is_listed = |book: &Book| {
        let sticky = sticky.get(book.work as usize).copied().unwrap_or(false);
        sticky || book.eligible.contains(&true)
    };
    let (mut books, claimants): (Vec<Book>, Vec<Book>) =
        works.books.into_iter().partition(is_listed);
    eprintln!("dumps of {}, {} books", works.month, books.len());
    base.enrichment.wikidata.correct_years(&mut books);
    base.enrichment.wikidata.add_subject_themes(&mut books);
    tags::fill_author_tags(&mut books);
    tags::rank_themes(&mut books);
    let credited = books.iter().flat_map(|book| book.authors.iter().copied());
    let credited: HashSet<u32> = credited.collect();
    let (people, gutenberg) = timed("scan people, match gutenberg", || {
        thread::scope(|scope| {
            let people = scope.spawn(|| dumps::people(&options.source, &credited));
            let wikidata = &base.enrichment.wikidata;
            let gutenberg = enrichment::match_gutenberg(
                &base.gutenberg,
                &books,
                &base.authors,
                wikidata,
            );
            (people.join().expect("people"), gutenberg)
        })
    });
    base.enrichment.gutenberg = gutenberg;
    let mut details = HashMap::new();
    let mut renamed = vec![Vec::new(); LANGUAGES.len()];
    if !library.is_empty() {
        let authors = &mut base.authors;
        let outcome = timed("extend with libraries", || {
            library.extend(
                &mut books,
                claimants,
                &mut titles,
                &mut isbns,
                authors,
                &synthetic,
            )
        });
        log_outcome(&outcome);
        (details, renamed) = (outcome.details, outcome.aliases);
        tags::fill_author_tags(&mut books);
        tags::rank_themes(&mut books);
    }
    let wikidata = &base.enrichment.wikidata;
    wikidata.find_original_years(&mut books, &titles, &base.authors);
    Group { titles, isbns, states, books, details, renamed, people }
}

fn scan_base(options: &Build, groups: &[Built]) -> (Base, Vec<(Titles, Isbns)>) {
    let source = options.source.as_str();
    let (wikidata, gutenberg) =
        (options.wikidata.as_deref(), options.gutenberg.as_deref());
    let redirects = dumps::redirects(source);
    let redirects = &redirects;
    let signals = dumps::signals(source, redirects);
    let (base, editions) = thread::scope(|scope| {
        let authors = scope.spawn(|| dumps::authors(source, redirects));
        let editions =
            scope.spawn(|| dumps::editions(source, groups, &signals, redirects));
        let (wikidata, gutenberg) = Enrichment::load(wikidata, gutenberg);
        let (facts, shapes, editions) = editions.join().expect("editions");
        let base = Base {
            signals: HashMap::new(),
            facts,
            shapes,
            authors: authors.join().expect("authors"),
            gutenberg,
            enrichment: Enrichment { wikidata, ..Enrichment::default() },
        };
        (base, editions)
    });
    (Base { signals, ..base }, editions)
}

/// Builds every pending language of `options` into its output directory. A language is
/// finished once its `manifest-<language>.json` exists, so an interrupted build resumes.
/// The editions dump is scanned once for all languages, the works dump once per group of
/// `GROUPS`, each with only its own titles, libraries and books in memory. A group's
/// libraries load once the catalogues of the group before it are built: both at once
/// need more than the 16 GB a build may use.
pub fn build(options: &Build) {
    std::fs::create_dir_all(&options.output).expect("create output directory");
    let pending =
        |language: &usize| !release::manifest_file(&options.output, *language).exists();
    let groups = GROUPS.iter().map(|codes| {
        let languages = codes.iter().map(|code| language_index(code));
        let chosen = languages.filter(|&language| options.built[language]);
        chosen.collect::<Vec<usize>>()
    });
    let groups: Vec<Vec<usize>> =
        groups.filter(|group| group.iter().any(pending)).collect();
    let built: Vec<Built> = groups
        .iter()
        .map(|group| std::array::from_fn(|language| group.contains(&language)))
        .collect();
    let load = |index: usize| {
        let languages = groups.get(index).map_or(&[][..], Vec::as_slice);
        let sources = options.libraries.iter();
        let wanted = sources.filter(|(source, _)| {
            languages.iter().any(|&language| source.feeds(language))
        });
        let wanted: Vec<(Source, String)> = wanted.cloned().collect();
        Library::load(&wanted, &options.cache)
    };
    if groups.is_empty() {
        return;
    }
    let (scanned, mut library) = timed("scan dumps", || {
        thread::scope(|scope| {
            let first = scope.spawn(|| load(0));
            (scan_base(options, &built), first.join().expect("libraries"))
        })
    });
    let (mut base, editions) = scanned;
    for ((index, languages), editions) in groups.iter().enumerate().zip(editions) {
        let label = |language: &usize| LANGUAGES[*language];
        let label = languages.iter().map(label).collect::<Vec<_>>().join(", ");
        let group = timed(&format!("scan {label}"), || {
            scan_group(options, &mut base, languages, library, editions)
        });
        run::release_memory();
        let pending: Vec<usize> = languages.iter().copied().filter(pending).collect();
        let catalogues = || {
            parallel::run(&pending, options.parallel, |&language| {
                let label = format!("catalogue {}", LANGUAGES[language]);
                timed(&label, || build_catalogue(options, &base, &group, language))
            });
        };
        catalogues();
        drop(group);
        run::release_memory();
        library = timed("load libraries", || load(index + 1));
    }
    let _ = std::fs::remove_file(options.output.join(REPLAY));
}

fn union_command(arguments: &[String]) {
    let [output, inputs @ ..] = arguments else { usage() };
    let inputs = inputs.iter().map(|input| {
        let (name, dump) = input.split_once('=').unwrap_or_else(|| usage());
        (name, PathBuf::from(dump))
    });
    let inputs: Vec<(&str, PathBuf)> = inputs.collect();
    union::extract(Path::new(output), &inputs);
}

fn survey(arguments: &[String]) {
    let sources = arguments.iter().map(|argument| {
        let (name, location) = argument.split_once('=').unwrap_or_else(|| usage());
        let source = libraries::Source::named(name).unwrap_or_else(|| usage());
        (source, location.to_string())
    });
    libraries::survey(&sources.collect::<Vec<_>>());
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        Some("run") => run::command(&arguments[1..]),
        Some("qa") => qa::command(&arguments[1..]),
        Some("union") => union_command(&arguments[1..]),
        Some("survey") => survey(&arguments[1..]),
        Some("fetch") => builder::fetch::command(&arguments[1..]),
        Some("web") => builder::web::command(&arguments[1..]),
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_least_read_published_works_make_way() {
        let entry = |book, score, sticky| {
            let mut entry = Entry::default();
            (entry.book, entry.score, entry.sticky) = (book, score, sticky);
            entry
        };
        let mut entries = vec![
            entry(0, 900.0, Some(1)),
            entry(1, 800.0, None),
            entry(2, 160.0, Some(1)),
            entry(3, 155.0, Some(1)),
            entry(4, 150.0, None),
        ];
        let kept = |entries: &[Entry]| -> Vec<usize> {
            let kept = entries.iter().filter(|entry| entry.sticky.is_some());
            kept.map(|entry| entry.book).collect()
        };
        displace(&mut entries, 1);
        assert_eq!(kept(&entries), [0, 2]);
        displace(&mut entries, 9);
        assert_eq!(kept(&entries), [0]);
        assert_eq!((entries[3].displaced, entries[4].displaced), (Some(1), None));
        let books: Vec<Book> = (0..5).map(|_| Book::default()).collect();
        let selection = release::select(&entries, &books, 3, 0, &[false; PACKS.len()]);
        let packs: Vec<u8> = selection.chosen.iter().map(|chosen| chosen.pack).collect();
        assert_eq!(packs[0], 1);
        assert_eq!(packs[2..], [1, 1], "displaced works return to their pack");
    }

    #[test]
    fn a_grown_core_does_not_keep_new_works_out_of_updates() {
        assert!(fits_core(CORE_BYTES, false) && !fits_core(CORE_BYTES + 1, false));
        assert!(fits_core(CORE_BYTES + 1, true));
    }

    #[test]
    fn the_largest_pack_caps_the_budget_at_the_mirror_limit() {
        let total = 63_371_761;
        let budget = pack_budget(total, 31_000_000);
        assert!(budget < total);
        assert!(31_000_000 * budget / total <= PAGES_FILE_BYTES);
        assert_eq!(pack_budget(60_000_000, 20_000_000), BUDGET_BYTES.min(78_643_200));
    }
}
