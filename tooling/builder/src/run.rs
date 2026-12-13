//! `builder run <data dir>`: one catalogue release and the website database from the
//! files `builder fetch` keeps in the data directory, in one process.
//!
//! Stages, each kept under `<work>/stage/<release>/` once finished, so a run that was
//! killed starts again at the first unfinished one:
//!
//! 1. `build`: the union extracts (`builder union`, kept in `<work>/union`), then every
//!    language's segments, ranks, state and sidecars (`crate::build`).
//! 2. `pool`: merged sidecars and manifest, `works.bin`, the QA report, and what language
//!    versions lend each other: description requests and themes.
//! 3. `translations`: the description, author bio and title requests. When the
//!    translation service runs (`<data>/translate/out` exists) they go to its inbox
//!    `<data>/translate/requests` and the stage takes what it finished so far; otherwise
//!    `translate.py` runs here, model loaded once, within `--translate-minutes` or until
//!    the local time `--translate-until` (HH:MM), each language job getting an even share.
//! 4. `release`: `<work>/out/<release>/`, patched with translations and pooled themes.
//!    Publishing starts here: the directory holds exactly the files of a release.
//! 5. `web`: `<work>/out/<release>-web/`, `books.bin` in parts and `books.json` for the website;
//!    translated bios and titles are kept in `<work>/bios` for the next run.

use crate::{Build, qa, supplement};
use builder::fetch::{self, Layout};
use builder::libraries::{SHARED_LANGUAGES, Source};
use builder::reader::{is_web, parse_name};
use builder::works::Works;
use builder::{Built, LANGUAGE_COUNT, LANGUAGES, parallel, release, sidecar, unify};
use builder::{language_index, translations, web};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const MIN_FREE_BYTES: u64 = 20 << 30;
const TRANSLATE_MINUTES: u32 = 10;
const TRANSLATE_THREADS: usize = 8;
const PARALLEL_LANGUAGES: usize = 4;
const MODEL: &str = "nllb-200-3.3B";
const TRANSLATOR: &str = include_str!("../../translate.py");
const SIDECARS: [(&str, &[u8; 4]); 3] =
    [("links", sidecar::LINKS), ("extras", sidecar::EXTRAS), ("people", sidecar::PEOPLE)];

type Stage = fn(&Run, &Path);

struct Run {
    data: PathBuf,
    work: PathBuf,
    release: String,
    built: Built,
    rebase: bool,
    parallel: usize,
    minutes: u32,
    until: String,
}

pub fn timed<T>(label: &str, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let megabytes = |name: &str| {
        let value = status.lines().find_map(|line| line.strip_prefix(name));
        let kilobytes =
            value.and_then(|rest| rest.trim().trim_end_matches(" kB").parse().ok());
        kilobytes.unwrap_or(0u64) >> 10
    };
    let (used, peak) = (megabytes("VmRSS:"), megabytes("VmHWM:"));
    let elapsed = started.elapsed().as_secs_f32();
    eprintln!("{label}: {elapsed:.1} s, memory {used} MB, peak {peak} MB");
    result
}

fn release_label(label: String) -> String {
    let parts: Vec<&str> = label.split('-').collect();
    let widths_valid = matches!(parts.as_slice(), [year, month, day, ..]
        if year.len() == 4 && month.len() == 2 && day.len() == 2);
    let numeric = parts.iter().all(|part| part.parse::<u32>().is_ok());
    if !widths_valid || !numeric || parts.len() > 4 {
        crate::usage()
    }
    label
}

fn today() -> String {
    let date = Command::new("date").args(["-u", "+%F"]).output();
    String::from_utf8_lossy(&date.expect("run date").stdout).trim().to_string()
}

fn languages(list: &str) -> Built {
    let mut built = [false; LANGUAGE_COUNT];
    for code in list.split(',') {
        let known = LANGUAGES.iter().position(|&known| known == code);
        built[known.unwrap_or_else(|| crate::usage())] = true;
    }
    built
}

fn options(arguments: &[String]) -> Run {
    let mut arguments = arguments.iter().cloned();
    let value = |arguments: &mut dyn Iterator<Item = String>| {
        arguments.next().unwrap_or_else(|| crate::usage())
    };
    let number = |text: String| text.parse().unwrap_or_else(|_| crate::usage());
    let data = PathBuf::from(value(&mut arguments));
    let mut run = Run {
        work: data.clone(),
        data,
        release: String::new(),
        built: [true; LANGUAGE_COUNT],
        rebase: false,
        parallel: PARALLEL_LANGUAGES,
        minutes: TRANSLATE_MINUTES,
        until: String::new(),
    };
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--languages" => run.built = languages(&value(&mut arguments)),
            "--release" => run.release = release_label(value(&mut arguments)),
            "--rebase" => run.rebase = true,
            "--threads" => parallel::set_threads(number(value(&mut arguments))),
            "--parallel" => run.parallel = number(value(&mut arguments)),
            "--work" => run.work = PathBuf::from(value(&mut arguments)),
            "--translate-minutes" => run.minutes = number(value(&mut arguments)) as u32,
            "--translate-until" => run.until = value(&mut arguments),
            _ => crate::usage(),
        }
    }
    if run.release.is_empty() {
        run.release = today();
    }
    run
}

impl Run {
    fn stage(&self, name: &str) -> PathBuf {
        self.work.join("stage").join(&self.release).join(name)
    }

    fn output(&self) -> PathBuf {
        self.work.join("out").join(&self.release)
    }

    fn previous(&self) -> PathBuf {
        self.data.join("previous")
    }

    fn web(&self) -> PathBuf {
        self.work.join("out").join(format!("{}-web", self.release))
    }

    fn bios(&self) -> PathBuf {
        self.work.join("bios")
    }

    fn service(&self) -> PathBuf {
        self.data.join("translate")
    }

    fn union(&self) -> PathBuf {
        self.work.join("union")
    }

    fn codes(&self) -> Vec<&'static str> {
        let built = LANGUAGES.iter().zip(self.built).filter(|(_, built)| *built);
        let mut codes: Vec<&str> = built.map(|(code, _)| *code).collect();
        codes.sort_unstable();
        codes
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn files(directory: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let mut files: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
    files.sort();
    files
}

fn located(name: &str, location: String) -> (Source, String) {
    (Source::named(name).expect("source"), location)
}

/// One `(source, location)` per library feeding a built language: the national dumps of
/// `fetch::layout`, the union extracts for the built shared languages and the Library of
/// Congress dump read once for all of them.
fn libraries(layout: &Layout, union: &Path, built: &Built) -> Vec<(Source, String)> {
    let mut libraries = Vec::new();
    for (code, pairs) in &layout.libraries {
        if !built[language_index(code)] {
            continue;
        }
        let pairs = pairs.iter().filter_map(|pair| pair.split_once('='));
        libraries
            .extend(pairs.map(|(name, location)| located(name, location.to_string())));
    }
    let shared = SHARED_LANGUAGES.iter().filter(|code| built[language_index(code)]);
    let shared: Vec<&str> = shared.copied().collect();
    for name in builder::union::UNIONS.map(|union| union.name) {
        let extracts =
            shared.iter().map(|code| union.join(format!("{name}-{code}.xml.gz")));
        let extracts: Vec<String> = extracts
            .filter(|path| path.exists())
            .map(|path| path.display().to_string())
            .collect();
        if !extracts.is_empty() {
            libraries.push(located(name, extracts.join(",")));
        }
    }
    let fed = shared.iter().any(|code| Source::Loc.feeds(language_index(code)));
    if fed && !layout.loc.is_empty() {
        libraries.push(located("loc", layout.loc.join(",")));
    }
    libraries
}

/// `builder union` over the union catalogue dumps; fresh parts are kept.
fn union(run: &Run, layout: &Layout) {
    let dumps = layout
        .unions
        .iter()
        .flat_map(|(name, files)| files.iter().map(|file| (*name, PathBuf::from(file))));
    let dumps: Vec<(&str, PathBuf)> = dumps.collect();
    if dumps.is_empty() {
        return eprintln!("union: no union catalogue dump, built without");
    }
    timed("union", || builder::union::extract(&run.union(), &dumps));
}

fn free_bytes(directory: &Path) -> u64 {
    let report = Command::new("df")
        .args(["--output=avail", "-B1"])
        .arg(directory)
        .output()
        .expect("run df");
    let text = String::from_utf8_lossy(&report.stdout);
    let free = text.lines().last().and_then(|line| line.trim().parse().ok());
    free.unwrap_or_else(|| panic!("no free space reading for {}", directory.display()))
}

fn emptied(directory: &Path) {
    let _ = std::fs::remove_dir_all(directory);
    std::fs::create_dir_all(directory).expect("create stage directory");
}

/// Runs `work` into `<done>.partial` and renames it to `done`; a finished stage is kept.
/// `resumes` keeps what an interrupted run left in the partial directory.
fn stage(name: &str, done: &Path, resumes: bool, work: impl FnOnce(&Path)) {
    if done.exists() {
        return eprintln!("stage {name}: kept from an earlier run");
    }
    let partial = PathBuf::from(format!("{}.partial", done.display()));
    if !resumes {
        emptied(&partial);
    }
    std::fs::create_dir_all(&partial).expect("create stage directory");
    timed(&format!("stage {name}"), || work(&partial));
    std::fs::rename(&partial, done).expect("finish stage");
    release_memory();
}

unsafe extern "C" {
    fn malloc_trim(pad: usize) -> i32;
}

/// Hands the memory a finished stage freed back to the system, for the next stage and
/// the translator to use.
pub fn release_memory() {
    unsafe { malloc_trim(0) };
}

fn run_checked(command: &mut Command) {
    let status = command.status();
    let status = status.unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(status.success(), "{command:?} failed: {status}");
}

fn link(source: &Path, target: &Path) {
    std::fs::hard_link(source, target)
        .or_else(|_| std::fs::copy(source, target).map(|_| ()))
        .unwrap_or_else(|error| panic!("link {}: {error}", source.display()));
}

fn copy(source: &Path, directory: &Path) {
    std::fs::copy(source, directory.join(file_name(source)))
        .unwrap_or_else(|error| panic!("copy {}: {error}", source.display()));
}

fn build(run: &Run, output: &Path) {
    let layout = fetch::layout(&run.data);
    for missing in &layout.missing {
        eprintln!("missing, built without: {missing}");
    }
    union(run, &layout);
    let wikidata = layout.wikidata.exists().then(|| layout.wikidata.clone());
    let gutenberg =
        layout.gutenberg.exists().then(|| layout.gutenberg.display().to_string());
    crate::build(&Build {
        source: layout.open_library.to_string_lossy().into_owned(),
        output: output.to_path_buf(),
        rebase: run.rebase,
        previous: run.previous(),
        month: run.release.clone(),
        libraries: libraries(&layout, &run.union(), &run.built),
        cache: run.work.join("cache"),
        built: run.built,
        wikidata,
        gutenberg,
        parallel: run.parallel,
    });
}

/// Links the segments `manifest.json` in `view` lists from earlier releases into `view`.
fn completed(view: &Path, previous: &Path) {
    let manifest = std::fs::read_to_string(view.join("manifest.json")).expect("manifest");
    let manifest: Value = serde_json::from_str(&manifest).expect("manifest json");
    for entry in manifest["segments"].as_array().into_iter().flatten() {
        let file = format!("{}.bin", entry["id"].as_str().unwrap_or_default());
        if !view.join(&file).exists() {
            link(&previous.join(&file), &view.join(&file));
        }
    }
}

/// The release as readers open it: this build's files, the earlier segments its
/// manifest still lists, merged sidecars and `works.bin`.
fn pool(run: &Run, stage: &Path) {
    let (build, previous) = (run.stage("build"), run.previous());
    let (view, codes) = (stage.join("release"), run.codes());
    emptied(&view);
    let published = |path: &&PathBuf| parse_name(&file_name(path)).is_some();
    let translations = codes.iter().map(|code| format!("translations-{code}.bin"));
    let translations = translations.map(|name| previous.join(name));
    let kept = translations.filter(|path| path.exists());
    for path in files(&build).iter().filter(published).cloned().chain(kept) {
        link(&path, &view.join(file_name(&path)));
    }
    let manifest = release::merged_manifest(&build, &codes);
    std::fs::write(view.join("manifest.json"), &manifest).expect("write manifest");
    completed(&view, &previous);
    for (kind, magic) in SIDECARS {
        let inputs = codes.iter().map(|code| build.join(format!("{kind}-{code}.bin")));
        let inputs: Vec<PathBuf> = inputs.collect();
        let merged = sidecar::merge(magic, &inputs);
        let merged = merged.unwrap_or_else(|error| panic!("merge {kind}: {error}"));
        std::fs::write(view.join(format!("{kind}.bin")), merged).expect("write sidecar");
    }
    let known = Works::load(&previous.join("works.bin"));
    let release = unify::load(&view);
    let (works, stats) = unify::unify(&release.nodes, known.as_ref(), &release.aliases);
    drop(release);
    std::fs::write(view.join("works.bin"), works.encode()).expect("write works.bin");
    eprint!("{}", unify::summary(&works, &stats));
    let report = timed("qa", || qa::check(&view, None));
    std::fs::write(stage.join("qa.md"), &report).expect("write QA report");
    eprint!("{report}");
    timed("pool descriptions and themes", || supplement::pool(&view, stage));
}

fn lines(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().map(str::to_string).collect()
}

/// Request lines of all `sources` in order, the first one of each work.
fn merged_requests(sources: &[PathBuf]) -> String {
    let mut seen = HashSet::new();
    let requests = sources.iter().flat_map(|path| lines(path));
    let fresh = requests.filter(|line| {
        let request: Value = serde_json::from_str(line).unwrap_or_default();
        seen.insert(request["work"].as_u64())
    });
    fresh.map(|line| line + "\n").collect()
}

/// A requests file `<kind>-<language>.jsonl` in the stage: the translations file it
/// asks for and where the earlier runs' one is kept.
struct Requested {
    rank: usize,
    requests: PathBuf,
    file: String,
    code: String,
    stored: PathBuf,
}

/// Every requests file in `stage`, catalogue descriptions before author bios and titles.
fn requested(run: &Run, stage: &Path) -> Vec<Requested> {
    let kinds = ["requests", "bios", "titles"];
    let mut found = Vec::new();
    for path in files(stage) {
        let name = file_name(&path);
        let stem = name.strip_suffix(".jsonl").and_then(|stem| stem.split_once('-'));
        let Some((kind, code)) = stem else {
            continue;
        };
        let Some(rank) = kinds.iter().position(|known| *known == kind) else {
            continue;
        };
        let file = format!("{}-{code}.bin", kind.replace("requests", "translations"));
        let kept = if rank == 0 { run.previous() } else { run.bios() };
        let stored = kept.join(&file);
        found.push(Requested {
            rank,
            requests: path,
            file,
            code: code.to_string(),
            stored,
        });
    }
    found.sort_by(|a, b| a.rank.cmp(&b.rank).then(a.requests.cmp(&b.requests)));
    found
}

/// One translator job per requests file; its output starts as the stored file, so
/// requests left untranslated lose nothing.
fn translation_jobs(run: &Run, stage: &Path) -> String {
    let mut jobs = String::new();
    for requested in requested(run, stage) {
        let output = stage.join(&requested.file);
        if requested.stored.exists() {
            std::fs::copy(&requested.stored, &output).expect("keep stored translations");
        }
        let job = json!({
            "requests": requested.requests,
            "output": output,
            "language": requested.code,
            "previous": requested.stored,
        });
        jobs += &format!("{job}\n");
    }
    jobs
}

/// Hands every requests file to the translation service's inbox and writes each
/// translations file as the stored one with what the service finished laid over it.
fn hand_over(run: &Run, stage: &Path) {
    let (inbox, finished) = (run.service().join("requests"), run.service().join("out"));
    std::fs::create_dir_all(&inbox).expect("create translation inbox");
    for requested in requested(run, stage) {
        let queued = inbox.join(file_name(&requested.requests));
        let partial = queued.with_extension("partial");
        std::fs::copy(&requested.requests, &partial).expect("queue requests");
        std::fs::rename(&partial, &queued).expect("queue requests");
        let layers = [requested.stored, finished.join(&requested.file)];
        let merged = translations::merged(&layers);
        std::fs::write(stage.join(&requested.file), merged).expect("write translations");
    }
}

fn translate(run: &Run, stage: &Path) {
    let (build, pool) = (run.stage("build"), run.stage("pool"));
    for code in run.codes() {
        let name = format!("requests-{code}.jsonl");
        let requests = merged_requests(&[build.join(&name), pool.join(&name)]);
        std::fs::write(stage.join(&name), requests).expect("write requests");
    }
    let bios = web::requests(&pool.join("release"), stage, Some(&run.bios()));
    bios.unwrap_or_else(|error| panic!("bio and title requests: {error}"));
    if run.service().join("out").exists() {
        return hand_over(run, stage);
    }
    let jobs = translation_jobs(run, stage);
    let python = run.data.join("venv/bin/python");
    let models = run.data.join("models");
    if !python.exists() || !models.join(MODEL).exists() {
        return eprintln!(
            "stage translations: no translator, requests wait for the next run"
        );
    }
    let (script, list) = (stage.join("translate.py"), stage.join("jobs.jsonl"));
    std::fs::write(&script, TRANSLATOR).expect("write translator");
    std::fs::write(&list, jobs).expect("write translation jobs");
    let threads = parallel::threads().min(TRANSLATE_THREADS);
    let mut command = Command::new(python);
    command
        .arg(script)
        .arg(list)
        .arg("--models-dir")
        .arg(models)
        .arg("--cache")
        .arg(run.work.join("cache/translations.jsonl"))
        .args(["--chunk", "128"])
        .args(["--threads", &threads.to_string()])
        .env("HF_HUB_OFFLINE", "1");
    match run.until.is_empty() {
        true => command.args(["--minutes", &run.minutes.to_string()]),
        false => command.args(["--until", &run.until]),
    };
    run_checked(&mut command);
}

/// The files of a release: this build's segments, ranks and states with translations and
/// pooled themes patched in, translations, merged sidecars, `works.bin`, `manifest.json`.
fn release(run: &Run, output: &Path) {
    let (build, pool) = (run.stage("build"), run.stage("pool"));
    let codes = run.codes();
    let built = |path: &PathBuf| {
        let name = file_name(path);
        let kept = ["state-", "manifest-"].iter().any(|kind| name.starts_with(kind));
        parse_name(&name).is_some() && !is_web(&name) || kept
    };
    let translated = |path: &PathBuf| {
        let name = file_name(path);
        name.starts_with("translations-") && name.ends_with(".bin")
    };
    let sidecars = ["links.bin", "extras.bin", "people.bin", "works.bin"];
    let sidecars = sidecars.map(|name| pool.join("release").join(name));
    let build_files = files(&build).into_iter().filter(built);
    let translations = files(&run.stage("translations")).into_iter().filter(translated);
    let copied: Vec<PathBuf> = build_files.chain(translations).chain(sidecars).collect();
    parallel::run(&copied, parallel::threads(), |path| copy(path, output));
    parallel::run(&codes, parallel::threads(), |code| {
        supplement::patch(output, code, &pool, false)
    });
    let manifest = release::merged_manifest(output, &codes);
    std::fs::write(output.join("manifest.json"), manifest).expect("write manifest");
    for code in codes {
        let manifest = output.join(format!("manifest-{code}.json"));
        std::fs::remove_file(manifest).expect("remove language manifest");
    }
}

/// `builder run <data dir> [--languages a,b] [--release YYYY-MM-DD[-N]] [--rebase]
/// [--threads <count>] [--parallel <languages>] [--work <dir>] [--translate-minutes <n>]
/// [--translate-until <HH:MM>]`
pub fn command(arguments: &[String]) {
    if arguments.is_empty() {
        crate::usage()
    }
    let run = options(arguments);
    eprintln!("release {}, {} threads", run.release, parallel::threads());
    std::fs::create_dir_all(run.work.join("cache")).expect("create cache directory");
    let stages: [(&str, PathBuf, Stage); 5] = [
        ("build", run.stage("build"), build),
        ("pool", run.stage("pool"), pool),
        ("translations", run.stage("translations"), translate),
        ("release", run.output(), release),
        ("web", run.web(), web),
    ];
    for (name, done, work) in stages {
        let free = free_bytes(&run.work);
        assert!(
            free >= MIN_FREE_BYTES,
            "stage {name}: {free} bytes free, under {MIN_FREE_BYTES}"
        );
        stage(name, &done, name == "build", |partial| work(&run, partial));
    }
}

/// Keeps this run's translated bios and titles for the next run, then writes `books.bin`
/// and its `books.json` from the release with the earlier segments its manifest lists.
fn web(run: &Run, output: &Path) {
    let translations = run.stage("translations");
    std::fs::create_dir_all(run.bios()).expect("create bios directory");
    let bios = files(&translations).into_iter().filter(|path| {
        let name = file_name(path);
        let kept = ["bios-", "titles-"].iter().any(|kind| name.starts_with(kind));
        kept && name.ends_with(".bin")
    });
    for path in bios {
        let kept = run.bios().join(file_name(&path));
        let partial = kept.with_extension("partial");
        std::fs::copy(&path, &partial).expect("copy bios");
        std::fs::rename(&partial, &kept).expect("keep bios");
    }
    let view = output.join("release");
    emptied(&view);
    for path in files(&run.output()) {
        link(&path, &view.join(file_name(&path)));
    }
    completed(&view, &run.previous());
    let website = files(&run.stage("build")).into_iter();
    let website = website.filter(|path| is_web(&file_name(path)));
    website.for_each(|path| copy(&path, &view));
    let pool = run.stage("pool");
    parallel::run(&run.codes(), run.parallel, |code| {
        supplement::patch(&view, code, &pool, true)
    });
    release_memory();
    let built = web::build(&view, output, &run.bios());
    built.unwrap_or_else(|error| panic!("web database: {error}"));
    std::fs::remove_dir_all(&view).expect("remove release view");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("run-{name}-{}", std::process::id()));
        emptied(&directory);
        directory
    }

    #[test]
    fn delta_releases_borrow_their_earlier_segments() {
        let directory = scratch("completed");
        let (view, previous) = (directory.join("view"), directory.join("previous"));
        emptied(&view);
        emptied(&previous);
        let manifest = r#"{"segments": [{"id": "en-core-2026-12-09"},
            {"id": "en-core-2026-12-09-1"}]}"#;
        std::fs::write(view.join("manifest.json"), manifest).unwrap();
        std::fs::write(view.join("en-core-2026-12-09-1.bin"), "new").unwrap();
        std::fs::write(previous.join("en-core-2026-12-09.bin"), "old").unwrap();
        std::fs::write(previous.join("en-core-2026-11-05.bin"), "gone").unwrap();

        completed(&view, &previous);
        let read = |name: &str| std::fs::read_to_string(view.join(name)).unwrap();
        assert_eq!(read("en-core-2026-12-09.bin"), "old");
        assert_eq!(read("en-core-2026-12-09-1.bin"), "new");
        assert!(!view.join("en-core-2026-11-05.bin").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn finished_stages_are_kept_and_interrupted_ones_start_clean() {
        let directory = scratch("stage");
        let done = directory.join("pool");
        std::fs::create_dir_all(directory.join("pool.partial")).unwrap();
        std::fs::write(directory.join("pool.partial/stale"), "killed").unwrap();
        stage("pool", &done, false, |partial| {
            assert!(!partial.join("stale").exists());
            std::fs::write(partial.join("fresh"), "first").unwrap();
        });
        stage("pool", &done, false, |_| panic!("finished stage ran again"));
        assert_eq!(std::fs::read_to_string(done.join("fresh")).unwrap(), "first");
        assert!(!directory.join("pool.partial").exists());

        let build = directory.join("build");
        std::fs::create_dir_all(directory.join("build.partial")).unwrap();
        std::fs::write(directory.join("build.partial/manifest-en.json"), "{}").unwrap();
        stage("build", &build, true, |partial| {
            assert!(partial.join("manifest-en.json").exists());
        });
        assert!(build.join("manifest-en.json").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn libraries_come_from_complete_dumps_of_built_languages() {
        let directory = scratch("dumps");
        let (dumps, union) = (directory.join("dumps"), directory.join("union"));
        for folder in [dumps.join("sources"), union.clone()] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let touch = |path: PathBuf| std::fs::write(path, "").unwrap();
        touch(dumps.join("dnb-all_lds.rdf.gz"));
        touch(dumps.join("nkc.xml.gz"));
        touch(dumps.join("nkc.xml.gz.aria2"));
        touch(dumps.join("Fennica-bib-20260101.zip"));
        touch(dumps.join("Fennica-bib-20260413.zip"));
        touch(dumps.join("sources/BooksAll.2016.part01.utf8.gz"));
        touch(dumps.join("sources/BooksAll.2016.part02.utf8.gz"));
        touch(union.join("b3kat-da.xml.gz"));
        touch(union.join("k10plus-it.xml.gz"));
        touch(union.join("k10plus-tr.xml.gz"));
        let layout = fetch::layout(&directory);
        let found = libraries(&layout, &union, &languages("de,cs,fi,it,hi,da"));
        let named: Vec<(&str, usize)> = found
            .iter()
            .map(|(source, location)| (source.name(), location.split(',').count()))
            .collect();
        let expected = [
            ("dnb", 1),
            ("fennica", 1),
            ("loc_it", 2),
            ("loc_hi", 2),
            ("b3kat", 1),
            ("k10plus", 1),
            ("loc", 2),
        ];
        assert_eq!(named, expected);
        assert!(found[1].1.ends_with("Fennica-bib-20260413.zip"));
        assert_eq!(found[2].1, found[6].1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn every_language_is_built_in_one_group() {
        for code in LANGUAGES {
            let groups = crate::GROUPS.iter().filter(|group| group.contains(&code));
            assert_eq!(groups.count(), 1, "{code}");
        }
    }

    #[test]
    fn requests_of_a_work_are_translated_once() {
        let directory = scratch("requests");
        let (build, pool) = (directory.join("build.jsonl"), directory.join("pool.jsonl"));
        std::fs::write(&build, "{\"work\":7,\"text\":\"own\"}\n").unwrap();
        let pooled = "{\"work\":7,\"text\":\"lent\"}\n{\"work\":9,\"text\":\"lent\"}\n";
        std::fs::write(&pool, pooled).unwrap();
        let merged = merged_requests(&[build, pool, directory.join("missing.jsonl")]);
        let expected = "{\"work\":7,\"text\":\"own\"}\n{\"work\":9,\"text\":\"lent\"}\n";
        assert_eq!(merged, expected);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_service_gets_the_requests_and_its_translations_lie_over_the_stored_ones() {
        let directory = scratch("service");
        let run = options(&[directory.display().to_string()]);
        let stage = directory.join("stage");
        for folder in [&stage, &run.previous(), &run.bios(), &run.service().join("out")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let write = |path: PathBuf, texts: &[(u32, &str)]| {
            let texts = texts.iter().map(|&(number, text)| (number, text.to_string()));
            std::fs::write(path, translations::file(&texts.collect())).unwrap();
        };
        write(run.previous().join("translations-de.bin"), &[(1, "old"), (2, "kept")]);
        write(run.service().join("out/translations-de.bin"), &[(1, "new")]);
        write(run.bios().join("bios-de.bin"), &[(7, "bio")]);
        write(run.service().join("out/titles-de.bin"), &[(9, "Titel")]);
        for name in ["titles-de.jsonl", "bios-de.jsonl", "requests-de.jsonl", "qa.md"] {
            std::fs::write(stage.join(name), "{\"work\":1}\n").unwrap();
        }

        let ranked: Vec<String> =
            requested(&run, &stage).into_iter().map(|r| r.file).collect();
        assert_eq!(ranked, ["translations-de.bin", "bios-de.bin", "titles-de.bin"]);
        hand_over(&run, &stage);
        let queued = files(&run.service().join("requests"));
        let queued: Vec<String> = queued.iter().map(|path| file_name(path)).collect();
        assert_eq!(queued, ["bios-de.jsonl", "requests-de.jsonl", "titles-de.jsonl"]);
        let read =
            |name: &str| translations::Translations::load(&stage.join(name)).sorted();
        let text = |pairs: &[(u32, &str)]| -> Vec<(u32, String)> {
            pairs.iter().map(|&(number, text)| (number, text.to_string())).collect()
        };
        assert_eq!(read("translations-de.bin"), text(&[(1, "new"), (2, "kept")]));
        assert_eq!(read("bios-de.bin"), text(&[(7, "bio")]));
        assert_eq!(read("titles-de.bin"), text(&[(9, "Titel")]));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn manifests_merge_in_language_order() {
        let directory = scratch("manifest");
        for code in ["en", "de"] {
            let manifest = json!({"format": 2, "month": "m", "segments": [{"id": code}]});
            let path = directory.join(format!("manifest-{code}.json"));
            std::fs::write(path, manifest.to_string()).unwrap();
        }
        let merged: Value =
            serde_json::from_str(&release::merged_manifest(&directory, &["de", "en"]))
                .unwrap();
        let expected =
            json!({"format": 2, "month": "m", "segments": [{"id": "de"}, {"id": "en"}]});
        assert_eq!(merged, expected);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
