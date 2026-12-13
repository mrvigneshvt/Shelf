use crate::catalog::{self, Traits};
use crate::cyrillic::marked_cyrillic;
use crate::libraries::{self, Library};
use crate::parallel;
use crate::people;
use crate::release;
use crate::sidecar::Person;
use crate::tags::{self, Classes};
use crate::{Built, LANGUAGE_COUNT, LANGUAGES};
use flate2::read::MultiGzDecoder;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const BLOCK_BYTES: usize = 4 << 20;
const MAX_AUTHORS: usize = 4;
const MIN_COVER_WIDTH: u16 = 250;
const BOOK_SHAPES: std::ops::RangeInclusive<f32> = 0.58..=0.72;
const MAX_WORK_COVERS: usize = 8;
const WORK_FIELDS: [&str; 7] = [
    "authors",
    "covers",
    "description",
    "first_publish_date",
    "subjects",
    "subtitle",
    "title",
];
const EDITION_FIELDS: [&str; 22] = [
    "by_statement",
    "contributions",
    "contributors",
    "covers",
    "description",
    "dewey_decimal_class",
    "edition_name",
    "isbn_10",
    "isbn_13",
    "key",
    "languages",
    "lc_classifications",
    "ocaid",
    "physical_format",
    "publish_date",
    "publishers",
    "series",
    "subjects",
    "subtitle",
    "title",
    "translated_by",
    "works",
];

const SPECIAL_EDITIONS: &[&str] = &[
    "illustrated",
    "ilustrad",
    "anniversary",
    "collector",
    "special edition",
    "edición especial",
    "sonderausgabe",
    "deluxe",
    "gift edition",
    "house edition",
    "large print",
    "bilingual",
    "library binding",
    "tie-in",
    "facsimile",
    "study guide",
    "graphic novel",
    "pearson",
    "english readers",
    "penguin readers",
];

const NON_BOOK_FORMATS: &[&str] = &[
    "audio",
    "cassette",
    "cd",
    "mp3",
    "dvd",
    "vhs",
    "blu-ray",
    "video",
    "film",
    "sound",
    "record",
    "braille",
    "ebook",
    "e-book",
    "kindle",
    "electronic",
    "downloadable",
    "streaming",
    "playaway",
    "calendar",
    "poster",
    "game",
    "toy",
    "puzzle",
    "microform",
    "microfilm",
    "microfiche",
];

const NON_BOOK_TITLES: &[&str] = &[
    "audiobook",
    "audio book",
    "audio cd",
    "audio edition",
    "unabridged",
    "abridged",
    "read by",
    "dvd",
    "vhs",
    "blu-ray",
    "cd-rom",
    "compact disc",
    "soundtrack",
    "motion picture",
    "movie tie",
    "film tie",
    "media tie",
    "the movie",
    "the film",
];

#[derive(Clone, Copy, Default)]
struct CoverImage {
    width: u16,
    height: u16,
}
pub const FLAG_ISBN: u8 = 1;
pub const FLAG_COVER: u8 = 2;
pub const FLAG_PUBLISHER: u8 = 4;
pub const FLAG_READABLE: u8 = 8;
pub const FLAG_SCAN: u8 = 16;

struct Named<R> {
    name: String,
    reader: R,
}

impl<R: Read> Read for Named<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(buffer);
        read.map_err(|error| io::Error::other(format!("{}: {error}", self.name)))
    }
}

fn unzipped(path: &Path) -> Box<dyn Read + Send> {
    let file = File::open(path)
        .unwrap_or_else(|error| panic!("open {}: {error}", path.display()));
    Box::new(Named {
        name: path.display().to_string(),
        reader: MultiGzDecoder::new(BufReader::with_capacity(1 << 20, file)),
    })
}

fn local_dump(source: &str, name: &str) -> Option<std::path::PathBuf> {
    let prefix = format!("ol_dump_{name}");
    let mut matches: Vec<_> = std::fs::read_dir(source)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|file_name| {
            file_name.ends_with(".txt.gz")
                && matches!(
                    file_name.strip_prefix(&prefix),
                    Some(rest) if rest.starts_with('_') || rest == ".txt.gz"
                )
        })
        .collect();
    matches.sort();
    let newest = matches.pop()?;
    Some(Path::new(source).join(newest))
}

fn open(source: &str, name: &str) -> Box<dyn Read + Send> {
    let path =
        local_dump(source, name).unwrap_or_else(|| panic!("no {name} dump in {source}"));
    unzipped(&path)
}

struct Unpacked {
    child: Child,
    output: ChildStdout,
}

impl Read for Unpacked {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.output.read(buffer)?;
        if count == 0 && !buffer.is_empty() && !self.child.wait()?.success() {
            return Err(io::Error::other("zstd failed"));
        }
        Ok(count)
    }
}

/// `<name>.zst.part00` and its following parts, joined and decompressed by `zstd`.
fn zstd_parts(first: &str) -> Box<dyn Read + Send> {
    let stem = first.trim_end_matches(|character: char| character.is_ascii_digit());
    let parts = (0..).map(|part| format!("{stem}{part:02}"));
    let parts: Vec<String> = parts.take_while(|part| Path::new(part).exists()).collect();
    assert!(!parts.is_empty(), "no {first}");
    let mut child = Command::new("sh")
        .args(["-c", "cat \"$@\" | zstd -dc", "sh"])
        .args(parts)
        .stdout(Stdio::piped())
        .spawn()
        .expect("run zstd");
    let output = child.stdout.take().expect("zstd output");
    let unpacked = Unpacked { child, output };
    Box::new(BufReader::with_capacity(1 << 20, unpacked))
}

fn zip_entries(location: &str, separator: &'static [u8]) -> Box<dyn Read + Send> {
    let file =
        File::open(location).unwrap_or_else(|error| panic!("open {location}: {error}"));
    let mut archive = zip::ZipArchive::new(file).expect("read zip directory");
    let (reader, mut writer) = io::pipe().expect("pipe");
    thread::spawn(move || {
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).expect("zip entry");
            let copied = io::copy(&mut entry, &mut writer)
                .and_then(|_| writer.write_all(separator));
            if copied.is_err() {
                return;
            }
        }
    });
    Box::new(BufReader::with_capacity(1 << 20, reader))
}

pub fn open_location(location: &str, separator: &'static [u8]) -> Box<dyn Read + Send> {
    if location.ends_with(".zip") {
        return zip_entries(location, separator);
    }
    if location.contains(".zst.part") {
        return zstd_parts(location);
    }
    if location.ends_with(".gz") {
        return unzipped(Path::new(location));
    }
    let file =
        File::open(location).unwrap_or_else(|error| panic!("open {location}: {error}"));
    Box::new(BufReader::with_capacity(1 << 20, file))
}

fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> usize {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]).expect("read dump") {
            0 => break,
            count => filled += count,
        }
    }
    filled
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let mut start = 0;
    let first = |&byte: &u8| byte == needle[0];
    while let Some(offset) = haystack[start..].iter().position(first) {
        let at = start + offset;
        if haystack[at..].starts_with(needle) {
            return Some(at);
        }
        start = at + 1;
    }
    None
}

fn records<'a>(block: &'a [u8], separator: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
    let mut rest = Some(block);
    std::iter::from_fn(move || {
        let current = rest?;
        let Some(at) = find(current, separator) else {
            rest = None;
            return Some(current);
        };
        rest = Some(&current[at + separator.len()..]);
        Some(&current[..at])
    })
}

fn read_blocks(
    mut reader: impl Read,
    separator: &[u8],
    sender: SyncSender<(usize, Vec<u8>)>,
) {
    let mut carry = Vec::new();
    let mut sequence = 0;
    loop {
        let mut block = std::mem::take(&mut carry);
        let start = block.len();
        block.resize(start + BLOCK_BYTES, 0);
        let filled = start + fill(&mut reader, &mut block[start..]);
        block.truncate(filled);
        if filled == start {
            if !block.is_empty() {
                let _ = sender.send((sequence, block));
            }
            return;
        }
        let last = block.windows(separator.len()).rposition(|window| window == separator);
        let Some(last) = last else {
            carry = block;
            continue;
        };
        carry = block.split_off(last + separator.len());
        if sender.send((sequence, block)).is_err() {
            return;
        }
        sequence += 1;
    }
}

pub fn each_record(
    reader: Box<dyn Read + Send>,
    separator: &[u8],
    mut each: impl FnMut(&[u8]),
) {
    let (sender, receiver) = mpsc::sync_channel::<(usize, Vec<u8>)>(2);
    thread::scope(|scope| {
        scope.spawn(|| read_blocks(reader, separator, sender));
        for (_, block) in receiver {
            records(&block, separator).for_each(&mut each);
        }
    });
}

fn scan<T: Send>(
    source: &str,
    name: &str,
    parse: impl Fn(&[u8]) -> Option<T> + Sync,
    absorb: impl FnMut(T),
) {
    let started = std::time::Instant::now();
    scan_records(open(source, name), b"\n", parse, absorb);
    eprintln!("scanned {name} in {:.0?}", started.elapsed());
}

/// Parses the reader's records on all threads and absorbs them in file order, so the
/// result does not depend on the thread count.
pub fn scan_records<T: Send>(
    reader: Box<dyn Read + Send>,
    separator: &[u8],
    parse: impl Fn(&[u8]) -> Option<T> + Sync,
    mut absorb: impl FnMut(T),
) {
    let workers = parallel::threads();
    let (block_sender, block_receiver) = mpsc::sync_channel::<(usize, Vec<u8>)>(1);
    let (item_sender, item_receiver) = mpsc::sync_channel::<(usize, Vec<T>)>(workers);
    let blocks = Mutex::new(block_receiver);
    thread::scope(|scope| {
        scope.spawn(|| read_blocks(reader, separator, block_sender));
        for _ in 0..workers {
            let item_sender = item_sender.clone();
            let (blocks, parse) = (&blocks, &parse);
            scope.spawn(move || {
                loop {
                    let next = blocks.lock().expect("block queue").recv();
                    let Ok((sequence, block)) = next else { return };
                    let lines = records(&block, separator);
                    let items = lines.filter(|line| !line.is_empty()).filter_map(parse);
                    if item_sender.send((sequence, items.collect())).is_err() {
                        return;
                    }
                }
            });
        }
        drop(item_sender);
        let mut waiting = BTreeMap::new();
        let mut wanted = 0;
        for (sequence, items) in item_receiver {
            waiting.insert(sequence, items);
            while let Some(items) = waiting.remove(&wanted) {
                items.into_iter().for_each(&mut absorb);
                wanted += 1;
            }
        }
    });
}

fn field(line: &[u8], index: usize) -> &[u8] {
    line.split(|&byte| byte == b'\t').nth(index).unwrap_or_default()
}

fn json(line: &[u8]) -> Option<Value> {
    serde_json::from_slice(line.rsplit(|&byte| byte == b'\t').next()?).ok()
}

/// Reads only the named fields of a JSON object; the others are skipped unparsed.
struct Fields<'a>(&'a [&'a str]);

impl<'de> DeserializeSeed<'de> for Fields<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<Value, D::Error> {
        input.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Fields<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut object = serde_json::Map::new();
        while let Some(name) = entries.next_key::<String>()? {
            if self.0.contains(&name.as_str()) {
                object.insert(name, entries.next_value()?);
            } else {
                entries.next_value::<IgnoredAny>()?;
            }
        }
        Ok(Value::Object(object))
    }
}

/// The JSON object of a dump line with only its `wanted` fields, which is far faster to
/// parse than all of it.
fn json_fields(line: &[u8], wanted: &[&str]) -> Option<Value> {
    let text = line.rsplit(|&byte| byte == b'\t').next()?;
    let mut input = serde_json::Deserializer::from_slice(text);
    let object = Fields(wanted).deserialize(&mut input).ok()?;
    input.end().ok()?;
    Some(object)
}

pub fn ol_id(key: &[u8]) -> Option<u32> {
    let start = key.windows(2).position(|pair| pair == b"OL")? + 2;
    let digits = key[start..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    std::str::from_utf8(&key[start..start + digits]).ok()?.parse().ok()
}

fn slot<T: Clone + Default>(values: &mut Vec<T>, id: u32) -> &mut T {
    let index = id as usize;
    if index >= values.len() {
        values.reserve_exact(index + 1 - values.len());
        values.resize(index + 1, T::default());
    }
    &mut values[index]
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default().trim()
}

fn array<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    value.get(name).and_then(Value::as_array).into_iter().flatten()
}

fn strings<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = &'a str> {
    array(value, name).filter_map(Value::as_str)
}

fn keys<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = &'a str> {
    array(value, name).filter_map(|entry| entry.get("key").and_then(Value::as_str))
}

fn has_items(value: &Value, name: &str) -> bool {
    array(value, name).next().is_some()
}

fn first_cover(value: &Value) -> u32 {
    let mut ids = array(value, "covers").filter_map(Value::as_i64);
    let cover = ids.find(|&id| id > 0);
    cover.and_then(|id| u32::try_from(id).ok()).unwrap_or(0)
}

const PLACEHOLDER_YEARS: [u16; 2] = [1800, 1900];
const SECONDS_PER_YEAR: u64 = 31_556_952;
const LAUNCH_EDITIONS: u8 = 10;
/// Editions of works fewer people read are not searched for descriptions.
const DESCRIBED_READERS: u32 = 3;
/// Enough editions of a launch when none came out in the years since the stray one.
const LAUNCH_EDITIONS_AFTER_GAP: u8 = 6;
const STRAY_YEARS: usize = 5;

static LATEST_YEAR: LazyLock<u16> = LazyLock::new(|| {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH);
    let years = since_epoch.map_or(0, |elapsed| elapsed.as_secs() / SECONDS_PER_YEAR);
    1971 + years as u16
});

/// Whether an author born in `birth`, 0 if unknown, was old enough to write.
pub fn could_write(year: u16, birth: u16) -> bool {
    birth == 0 || year >= birth + 10
}

fn work_year(years: &[u16], birth: u16) -> u16 {
    let possible = |year: &&u16| **year > 0 && could_write(**year, birth);
    years.iter().filter(possible).min().copied().unwrap_or(0)
}

pub fn year_of(text: &str) -> u16 {
    text.split(|character: char| !character.is_ascii_digit())
        .filter(|digits| digits.len() == 4)
        .filter_map(|digits| digits.parse().ok())
        .find(|year| {
            (1450..=*LATEST_YEAR).contains(year) && !PLACEHOLDER_YEARS.contains(year)
        })
        .unwrap_or(0)
}

const MAX_REDIRECT_HOPS: usize = 8;

/// Where Open Library sends merged works and authors.
#[derive(Default)]
pub struct Redirects {
    works: HashMap<u32, u32>,
    authors: HashMap<u32, u32>,
}

fn follow(redirects: &HashMap<u32, u32>, id: u32) -> u32 {
    let mut current = id;
    for _ in 0..MAX_REDIRECT_HOPS {
        match redirects.get(&current) {
            Some(&next) if next != id => current = next,
            _ => return current,
        }
    }
    current
}

impl Redirects {
    pub fn work(&self, id: u32) -> u32 {
        follow(&self.works, id)
    }

    pub fn author(&self, id: u32) -> u32 {
        follow(&self.authors, id)
    }
}

fn redirect_line(line: &[u8]) -> Option<(bool, u32, u32)> {
    if field(line, 0) != b"/type/redirect" {
        return None;
    }
    let key = field(line, 1);
    let location = json_fields(line, &["location"])?;
    let location = text(&location, "location");
    let kind =
        |prefix: &str| key.starts_with(prefix.as_bytes()) && location.starts_with(prefix);
    let is_work = kind("/works/");
    if !is_work && !kind("/authors/") {
        return None;
    }
    Some((is_work, ol_id(key)?, ol_id(location.as_bytes())?))
}

pub fn redirects(source: &str) -> Redirects {
    let mut redirects = Redirects::default();
    let Some(path) = local_dump(source, "redirects") else {
        eprintln!("redirects: no dump in {source}");
        return redirects;
    };
    let reader = unzipped(&path);
    scan_records(reader, b"\n", redirect_line, |(is_work, from, to)| {
        let kind = if is_work { &mut redirects.works } else { &mut redirects.authors };
        kind.insert(from, to);
    });
    eprintln!(
        "redirects: {} works, {} authors",
        redirects.works.len(),
        redirects.authors.len()
    );
    redirects
}

#[derive(Clone, Copy, Default)]
pub struct Signal {
    pub want: u16,
    pub reading: u16,
    pub finished: u16,
    pub ratings: u16,
    pub rating_total: u32,
}

impl Signal {
    pub fn readers(&self) -> u32 {
        self.want as u32 + self.reading as u32 + self.finished as u32
    }

    pub fn mean_rating(&self) -> f32 {
        self.rating_total as f32 / self.ratings.max(1) as f32
    }
}

pub fn signals(source: &str, redirects: &Redirects) -> HashMap<u32, Signal> {
    let mut signals: HashMap<u32, Signal> = HashMap::new();
    let work = |line: &[u8]| Some(redirects.work(ol_id(field(line, 0))?));
    let shelf = |line: &[u8]| Some((work(line)?, *field(line, 2).first()?));
    scan(source, "reading-log", shelf, |(work, shelf)| {
        let signal = signals.entry(work).or_default();
        let counter = match shelf {
            b'W' => &mut signal.want,
            b'C' => &mut signal.reading,
            b'A' => &mut signal.finished,
            _ => return,
        };
        *counter = counter.saturating_add(1);
    });
    let rating = |line: &[u8]| {
        let digits = std::str::from_utf8(field(line, 2)).ok()?.trim();
        let score: u32 = digits.parse().ok()?;
        (1..=5).contains(&score).then_some((work(line)?, score))
    };
    scan(source, "ratings", rating, |(work, score)| {
        let signal = signals.entry(work).or_default();
        if signal.ratings < u16::MAX {
            signal.ratings += 1;
            signal.rating_total += score;
        }
    });
    signals
}

#[derive(Clone, Copy, Default)]
struct AuthorEntry {
    start: u32,
    length: u8,
    birth: u16,
}

#[derive(Default)]
struct Names {
    /// The people a record naming several stands for.
    groups: HashMap<u32, Vec<u32>>,
    text: String,
    entries: Vec<AuthorEntry>,
    library: HashMap<u32, AuthorEntry>,
    twins: HashMap<u32, u32>,
}

impl Names {
    fn canonical(&self, mut id: u32) -> u32 {
        while let Some(&next) = self.twins.get(&id) {
            id = next;
        }
        id
    }

    fn name(&self, id: u32) -> &str {
        self.entries.get(id as usize).map_or("", |entry| {
            let start = entry.start as usize;
            &self.text[start..start + entry.length as usize]
        })
    }

    /// Makes two records one author, the one of `target`.
    fn join(&mut self, id: u32, target: u32) {
        let (id, target) = (self.canonical(id), self.canonical(target));
        if id != target {
            self.twins.insert(id, target);
        }
    }

    fn entry(&mut self, name: &str, birth: u16) -> AuthorEntry {
        let start = u32::try_from(self.text.len()).expect("author names under 4 GB");
        self.text.push_str(name);
        AuthorEntry { start, length: name.len() as u8, birth }
    }
}

/// Author names, shared between the views `localized` makes for each catalogue language.
#[derive(Default)]
pub struct Authors {
    names: Arc<Names>,
    local: HashMap<u32, String>,
}

pub struct Author<'a> {
    pub name: &'a str,
    pub birth: u16,
}

impl Authors {
    pub fn get(&self, id: u32) -> Option<Author<'_>> {
        let names = &self.names;
        let entry = names
            .entries
            .get(id as usize)
            .or_else(|| names.library.get(&id))
            .filter(|entry| entry.length > 0)?;
        let start = entry.start as usize;
        let stored = &names.text[start..start + entry.length as usize];
        let name = self.local.get(&id).map_or(stored, String::as_str);
        Some(Author { name, birth: entry.birth })
    }

    pub fn localized(&self, names: HashMap<u32, String>) -> Authors {
        Authors { names: self.names.clone(), local: names }
    }

    pub fn canonical(&self, id: u32) -> u32 {
        self.names.canonical(id)
    }

    /// The people a record stands for, almost always one.
    fn people(&self, id: u32) -> Vec<u32> {
        let group = self.names.groups.get(&id).cloned().unwrap_or_else(|| vec![id]);
        group.into_iter().map(|id| self.canonical(id)).collect()
    }

    pub fn add(&mut self, id: u32, name: &str) {
        let names = Arc::get_mut(&mut self.names).expect("no localized views");
        let entry = names.entry(name, 0);
        names.library.insert(id, entry);
    }
}

fn latin_name(author: &Value) -> Option<&str> {
    let singles = ["name", "personal_name", "fuller_name"].map(|name| text(author, name));
    let mut names = singles
        .into_iter()
        .chain(strings(author, "alternate_names").map(str::trim))
        .filter(|name| !name.is_empty() && name.len() <= 120);
    let first = names.next()?;
    if catalog::is_mostly_latin(first) {
        return Some(first);
    }
    let latin = names.find(|name| catalog::is_mostly_latin(name));
    Some(latin.unwrap_or(first))
}

/// Author page data of the `wanted` Open Library authors.
pub fn people(source: &str, wanted: &HashSet<u32>) -> HashMap<u32, Person> {
    let parse = |line: &[u8]| {
        let number = ol_id(field(line, 1)).filter(|number| wanted.contains(number))?;
        let author = json(line)?;
        let name = libraries::normalized_name(latin_name(&author)?);
        people::person_from(number, &author, &name)
    };
    let mut found = HashMap::new();
    scan(source, "authors", parse, |person| {
        found.insert(person.number, person);
    });
    found
}

/// Committees and publishers. Shared pen names are organisations with a personal name.
fn is_corporate(author: &Value) -> bool {
    text(author, "entity_type") == "org" && text(author, "personal_name").is_empty()
}

/// The names in a record of several people, like `Anna Berg, Emil Falk; Olaf Dahl`. Full
/// names only: `Falk, Emil` and `Emil Falk, Jr.` are one person.
fn crowded_names(name: &str) -> Vec<String> {
    let parts = name.split([',', ';', '/']).map(str::trim);
    let parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    let is_full = |part: &&str| part.contains(' ');
    if parts.len() < 2 || !parts.iter().all(is_full) {
        return Vec::new();
    }
    parts.into_iter().map(libraries::normalized_name).collect()
}

struct AuthorRecord {
    id: u32,
    name: String,
    birth: u16,
    key: String,
    crowd: Vec<String>,
    wikidata: String,
    quality: libraries::SpellingQuality,
}

fn author_record(line: &[u8]) -> Option<AuthorRecord> {
    let author = json(line)?;
    if is_corporate(&author) {
        return None;
    }
    let written = latin_name(&author)?;
    let name = libraries::normalized_name(written);
    if name.is_empty() {
        return None;
    }
    let wikidata = author.get("remote_ids").map(|ids| text(ids, "wikidata"));
    Some(AuthorRecord {
        id: ol_id(field(line, 1))?,
        birth: year_of(text(&author, "birth_date")),
        key: libraries::name_key(&name),
        crowd: crowded_names(written),
        wikidata: wikidata.unwrap_or_default().to_string(),
        quality: libraries::spelling_quality(&name),
        name,
    })
}

fn identity(key: &str, birth: u16) -> u64 {
    libraries::hash(&[key.as_bytes(), &birth.to_le_bytes()])
}

pub fn authors(source: &str, redirects: &Redirects) -> Authors {
    let mut names = Names::default();
    let mut firsts: HashMap<u64, (u32, libraries::SpellingQuality)> = HashMap::new();
    let mut births: HashMap<u64, Option<u16>> = HashMap::new();
    let mut linked: HashMap<String, Vec<AuthorRecord>> = HashMap::new();
    let mut crowds: Vec<(u32, Vec<String>)> = Vec::new();
    scan(source, "authors", author_record, |author| {
        let AuthorRecord { id, birth, quality, ref name, ref key, .. } = author;
        if !key.is_empty() {
            let (first, known) =
                *firsts.entry(identity(key, birth)).or_insert((id, quality));
            let better = (quality, Reverse(id)) > (known, Reverse(first));
            let (representative, twin) = if better { (id, first) } else { (first, id) };
            if twin != representative {
                names.twins.insert(twin, representative);
                let best = (representative, quality.max(known));
                firsts.insert(identity(key, birth), best);
            }
        }
        if birth > 0 && !key.is_empty() {
            let only = births.entry(identity(key, 0)).or_insert(Some(birth));
            *only = only.filter(|&known| known == birth);
        }
        let entry = names.entry(name, birth);
        *slot(&mut names.entries, id) = entry;
        if !author.crowd.is_empty() {
            crowds.push((id, author.crowd.clone()));
        }
        if !author.wikidata.is_empty() {
            linked.entry(author.wikidata.clone()).or_default().push(author);
        }
    });
    for &from in redirects.authors.keys() {
        let target = redirects.author(from);
        let unnamed =
            names.entries.get(from as usize).is_none_or(|entry| entry.length == 0);
        if unnamed && !redirects.authors.contains_key(&target) {
            names.twins.insert(from, target);
        }
    }
    let mut linked: Vec<Vec<AuthorRecord>> = linked.into_values().collect();
    linked.sort_unstable_by_key(|records| records[0].id);
    let ids = linked.iter().flatten().map(|author| names.canonical(author.id));
    let identified: HashSet<u32> = ids.collect();
    for records in &linked {
        let rank = |author: &&AuthorRecord| {
            let (flaws, _) = author.quality;
            let is_direct = !author.name.contains(',');
            (author.birth > 0, is_direct, flaws, Reverse(author.id))
        };
        let Some(best) = records.iter().max_by_key(rank) else {
            continue;
        };
        let agreeing = records
            .iter()
            .filter(|author| libraries::names_agree(&author.name, &best.name));
        for author in agreeing {
            names.join(author.id, best.id);
            let undated = identity(&author.key, 0);
            let is_only = births.get(&undated).is_some_and(Option::is_some);
            let namesake = firsts.get(&undated).filter(|_| author.birth > 0 && is_only);
            let agrees = |id| libraries::names_agree(names.name(id), &best.name);
            let is_unknown = |id| !identified.contains(&names.canonical(id));
            let is_full = author.key.contains(' ');
            if let Some(&(namesake, _)) =
                namesake.filter(|found| is_full && is_unknown(found.0) && agrees(found.0))
            {
                names.join(namesake, best.id);
            }
        }
    }
    for (id, crowd) in crowds {
        let known = |name: &String| {
            let key = libraries::name_key(name);
            let undated = firsts.get(&identity(&key, 0));
            let only = births.get(&identity(&key, 0)).copied().flatten();
            let dated = only.and_then(|birth| firsts.get(&identity(&key, birth)));
            dated.or(undated).map(|&(person, _)| person).filter(|&person| person != id)
        };
        let people: Option<Vec<u32>> = crowd.iter().map(known).collect();
        if let Some(people) = people {
            names.groups.insert(id, people);
        }
    }
    Authors { names: Arc::new(names), local: HashMap::new() }
}

const MERGED: u32 = u32::MAX;

/// Edition facts per work. Most works have one edition and share its facts with many
/// others, so those are stored once; only works of several editions own their facts.
#[derive(Default)]
pub struct WorkFacts {
    rows: Vec<u32>,
    shared: Vec<Facts>,
    known: HashMap<Facts, u32>,
    merged: HashMap<u32, Facts>,
}

impl WorkFacts {
    pub fn of(&self, work: u32) -> Facts {
        match self.rows.get(work as usize).copied().unwrap_or(0) {
            0 => Facts::default(),
            MERGED => self.merged[&work],
            row => self.shared[row as usize - 1],
        }
    }

    pub fn absorb(&mut self, work: u32, edition: &Facts) {
        let mut facts = self.of(work);
        facts.absorb(edition);
        if *slot(&mut self.rows, work) != 0 {
            self.merged.insert(work, facts);
            *slot(&mut self.rows, work) = MERGED;
            return;
        }
        let next = self.shared.len() as u32 + 1;
        let row = *self.known.entry(facts).or_insert(next);
        if row == next {
            self.shared.push(facts);
        }
        *slot(&mut self.rows, work) = row;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Facts {
    pub editions: u16,
    pub language_editions: [u16; LANGUAGE_COUNT],
    pub languages: u64,
    pub translated_languages: u64,
    pub first_year: u16,
    /// Editions besides the first one, by the years they came out after `first_year`.
    pub further_editions: [u8; STRAY_YEARS + 1],
    pub flags: u8,
    pub classes: Classes,
}

impl Default for Facts {
    fn default() -> Facts {
        Facts {
            editions: 0,
            language_editions: [0; LANGUAGE_COUNT],
            languages: 0,
            translated_languages: 0,
            first_year: 0,
            further_editions: [0; STRAY_YEARS + 1],
            flags: 0,
            classes: Classes::default(),
        }
    }
}

impl Facts {
    pub fn absorb(&mut self, other: &Facts) {
        self.editions = self.editions.saturating_add(other.editions);
        let counts = self.language_editions.iter_mut();
        for (mine, theirs) in counts.zip(other.language_editions) {
            *mine = mine.saturating_add(theirs);
        }
        self.languages |= other.languages;
        self.translated_languages |= other.translated_languages;
        self.absorb_years(other);
        self.flags |= other.flags;
        self.classes.absorb(other.classes);
    }

    fn absorb_years(&mut self, other: &Facts) {
        if other.first_year == 0 {
            return;
        }
        if self.first_year == 0 {
            self.first_year = other.first_year;
            self.further_editions = other.further_editions;
            return;
        }
        let first = self.first_year.min(other.first_year);
        let mut further = [0u8; STRAY_YEARS + 1];
        for facts in [&*self, other] {
            let offset = usize::from(facts.first_year - first);
            let counts = further.iter_mut().skip(offset).zip(facts.further_editions);
            counts.for_each(|(count, more)| *count = count.saturating_add(more));
        }
        let second = usize::from(self.first_year.abs_diff(other.first_year));
        if let Some(count) = further.get_mut(second) {
            *count = count.saturating_add(1);
        }
        self.first_year = first;
        self.further_editions = further;
    }

    /// The first year, or when many editions came out soon after a year only one of them
    /// names, the year of those.
    fn launch_year(&self) -> u16 {
        let further = &self.further_editions;
        if further[0] > 0 {
            return self.first_year;
        }
        let needed = |years: usize| match further[1..years].iter().any(|&count| count > 0)
        {
            false if years > 1 => LAUNCH_EDITIONS_AFTER_GAP,
            _ => LAUNCH_EDITIONS,
        };
        let is_launch = |&years: &usize| further[years] >= needed(years);
        let later = (1..=STRAY_YEARS).find(is_launch).unwrap_or(0);
        self.first_year + later as u16
    }

    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    pub fn language_count(&self) -> u32 {
        self.languages.count_ones()
    }
}

#[derive(Clone, Copy)]
pub struct TitleRecord {
    pub work: u32,
    pub language: u8,
    pub position: u16,
    pub year: u16,
    pub cover: u32,
    pub special: bool,
    pub scanned: bool,
    pub readers: u16,
    publisher: u32,
    start: u32,
    title_length: u8,
    series_length: u8,
}

pub type Volume<'a> = (&'a str, u16);

fn clipped(text: &str) -> &str {
    &text[..text.floor_char_boundary(u8::MAX as usize)]
}

#[derive(Default)]
pub struct Titles {
    records: Vec<TitleRecord>,
    text: String,
    publisher_editions: HashMap<u32, u32>,
    claimed_covers: Vec<bool>,
    pub contributors: HashMap<u32, Vec<(usize, people::Credit)>>,
    descriptions: HashMap<u32, Vec<(usize, String)>>,
}

impl Titles {
    pub fn has_local_title(&self, work: u32, language: usize, series: &str) -> bool {
        let local = |record: &&TitleRecord| record.language as usize == language;
        let mut records = self.of(work).iter().filter(local);
        records.any(|record| {
            let title = self.title(record);
            let named = catalog::series_key(title) == catalog::series_key(series);
            !named && !catalog::is_foreign_title(title, language)
        })
    }

    /// The longest description of an edition per language.
    pub fn descriptions(&self, work: u32) -> &[(usize, String)] {
        self.descriptions.get(&work).map_or(&[], Vec::as_slice)
    }

    fn describe(&mut self, work: u32, text: &str, built: &Built) {
        let language = catalog::detect_language(text);
        let Some(language) = language.filter(|&at| built.get(at) == Some(&true)) else {
            return;
        };
        let known = self.descriptions.entry(work).or_default();
        match known.iter_mut().find(|(at, _)| *at == language) {
            Some((_, longest)) if longest.len() >= text.len() => {}
            Some((_, longest)) => *longest = text.to_string(),
            None => known.push((language, text.to_string())),
        }
    }

    pub fn of(&self, work: u32) -> &[TitleRecord] {
        let start = self.records.partition_point(|record| record.work < work);
        let end = self.records.partition_point(|record| record.work <= work);
        &self.records[start..end]
    }

    fn full_title(&self, record: &TitleRecord) -> (&str, &str) {
        let start = record.start as usize;
        let text = &self.text[start..start + record.title_length as usize];
        text.split_once(catalog::SUBTITLE_SEPARATOR).unwrap_or((text, ""))
    }

    pub fn title(&self, record: &TitleRecord) -> &str {
        self.full_title(record).0
    }

    pub fn subtitle(&self, record: &TitleRecord) -> &str {
        self.full_title(record).1
    }

    pub fn publisher_editions(&self, record: &TitleRecord) -> u32 {
        self.publisher_editions.get(&record.publisher).copied().unwrap_or(0)
    }

    pub fn is_claimed_cover(&self, cover: u32) -> bool {
        self.claimed_covers.get(cover as usize).copied().unwrap_or(false)
    }

    pub fn series(&self, record: &TitleRecord) -> &str {
        let start = record.start as usize + record.title_length as usize;
        &self.text[start..start + record.series_length as usize]
    }

    pub fn add(&mut self, key: (u32, u8), title: &str, series: Volume, year: u16) {
        let (work, language) = key;
        let start = u32::try_from(self.text.len()).expect("edition titles under 4 GB");
        let (title, name) = (clipped(title), clipped(series.0));
        self.text.push_str(title);
        self.text.push_str(name);
        self.records.push(TitleRecord {
            work,
            language,
            position: series.1,
            year,
            cover: 0,
            special: false,
            scanned: false,
            readers: 0,
            publisher: 0,
            start,
            title_length: title.len() as u8,
            series_length: name.len() as u8,
        });
    }

    pub fn sort(&mut self) {
        self.records.sort_unstable_by_key(|record| (record.work, record.language));
    }

    fn push(&mut self, edition: &Edition, language: u8) {
        let start = u32::try_from(self.text.len()).expect("edition titles under 4 GB");
        let (series, position) =
            edition.series.as_ref().map_or(("", 0), |(name, at)| (name.as_str(), *at));
        let (title, series) = (clipped(&edition.title), clipped(series));
        self.text.push_str(title);
        self.text.push_str(series);
        self.records.push(TitleRecord {
            work: edition.work,
            language,
            position,
            year: edition.facts.first_year,
            cover: edition.cover,
            special: edition.special,
            scanned: edition.scanned,
            readers: edition.readers,
            publisher: edition.publisher,
            start,
            title_length: title.len() as u8,
            series_length: series.len() as u8,
        });
    }
}

#[derive(Default)]
pub struct Isbns {
    keys: Vec<(u32, u8)>,
    codes: Vec<u32>,
    imprints: Vec<Imprint>,
    publishers: Vec<String>,
}

#[derive(Clone, Copy, Default)]
struct Imprint {
    isbn: u32,
    year: u16,
    publisher: u32,
    format: u8,
    language: u8,
    cover: u32,
    edition: u32,
}

pub struct Printing<'a> {
    pub year: u16,
    pub publisher: &'a str,
    pub format: u8,
    pub language: Option<usize>,
    pub cover: u32,
    pub edition: u32,
}

#[derive(Default)]
struct Imprints {
    rows: Vec<Imprint>,
    publishers: Vec<String>,
    known: HashMap<String, u32>,
}

impl Imprints {
    fn add(&mut self, edition: &Edition) {
        if self.publishers.is_empty() {
            self.publishers.push(String::new());
            self.known.insert(String::new(), 0);
        }
        let name = catalog::publisher_name(&edition.imprint);
        let year = edition.facts.first_year;
        let described = edition.format > 0 || edition.first_cover > 0;
        if year == 0 && name.is_empty() && !described {
            return;
        }
        let next = self.publishers.len() as u32;
        let index = *self.known.entry(name.clone()).or_insert(next);
        if index == next {
            self.publishers.push(name);
        }
        let imprint = Imprint {
            year,
            publisher: index,
            format: edition.format,
            language: edition.language,
            cover: edition.first_cover,
            edition: edition.key,
            ..Imprint::default()
        };
        let rows = edition.isbns.iter().map(|&isbn| Imprint { isbn, ..imprint });
        self.rows.extend(rows);
    }

    fn into_isbns(mut self, isbns: Isbns) -> Isbns {
        let rank = |row: &Imprint| {
            let missing =
                [row.publisher == 0, row.year == 0, row.format == 0, row.cover == 0];
            (row.isbn, missing.iter().filter(|&&gap| gap).count())
        };
        self.rows.sort_unstable_by_key(rank);
        self.rows.dedup_by_key(|row| row.isbn);
        self.rows.shrink_to_fit();
        Isbns { imprints: self.rows, publishers: self.publishers, ..isbns }
    }
}

impl Isbns {
    pub fn imprint(&self, isbn: u32) -> Option<Printing<'_>> {
        let found = self.imprints.binary_search_by_key(&isbn, |row| row.isbn).ok()?;
        let row = self.imprints[found];
        let language = usize::from(row.language);
        Some(Printing {
            year: row.year,
            publisher: &self.publishers[row.publisher as usize],
            format: row.format,
            language: (language < LANGUAGE_COUNT).then_some(language),
            cover: row.cover,
            edition: row.edition,
        })
    }

    pub fn from_rows(mut rows: Vec<(u32, u8, u32)>) -> Isbns {
        rows.sort_unstable();
        rows.dedup();
        Isbns {
            keys: rows.iter().map(|&(work, language, _)| (work, language)).collect(),
            codes: rows.iter().map(|&(.., isbn)| isbn).collect(),
            ..Isbns::default()
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = (u32, u32)> {
        self.keys.iter().zip(&self.codes).map(|(&(work, _), &isbn)| (work, isbn))
    }

    pub fn extend(&mut self, rows: Vec<(u32, u8, u32)>) {
        let keys = std::mem::take(&mut self.keys).into_iter();
        let known = keys.zip(std::mem::take(&mut self.codes));
        let known = known.map(|((work, language), isbn)| (work, language, isbn));
        let merged = Isbns::from_rows(known.chain(rows).collect());
        *self = Isbns {
            imprints: std::mem::take(&mut self.imprints),
            publishers: std::mem::take(&mut self.publishers),
            ..merged
        };
    }

    pub fn of(&self, work: u32, language: usize) -> &[u32] {
        let key = (work, language as u8);
        let start = self.keys.partition_point(|&known| known < key);
        let end = self.keys.partition_point(|&known| known <= key);
        &self.codes[start..end]
    }
}

#[derive(Default)]
struct Edition {
    work: u32,
    facts: Facts,
    cover: u32,
    special: bool,
    scanned: bool,
    readers: u16,
    title: String,
    series: Option<(String, u16)>,
    publisher: u32,
    imprint: String,
    format: u8,
    language: u8,
    first_cover: u32,
    key: u32,
    covers: Vec<u32>,
    isbns: Vec<u32>,
    contributors: Vec<(&'static str, String)>,
    description: String,
}

fn edition_readers(source: &str) -> HashMap<u32, u16> {
    let mut readers = HashMap::new();
    let edition = |line: &[u8]| ol_id(field(line, 1));
    scan(source, "reading-log", edition, |id| {
        let count: &mut u16 = readers.entry(id).or_default();
        *count = count.saturating_add(1);
    });
    readers
}

#[derive(Default)]
pub struct Shapes {
    images: Vec<CoverImage>,
}

impl Shapes {
    fn load(source: &str) -> Shapes {
        let mut loaded = Shapes::default();
        let parse = |line: &[u8]| {
            let column = |index| std::str::from_utf8(field(line, index)).ok();
            let id: u32 = column(0)?.parse().ok()?;
            let image = CoverImage {
                width: column(1)?.parse().ok()?,
                height: column(2)?.parse().ok()?,
            };
            Some((id, image))
        };
        scan(source, "covers_metadata", parse, |(id, image)| {
            *slot(&mut loaded.images, id) = image;
        });
        loaded
    }

    fn of(&self, cover: u32) -> CoverImage {
        self.images.get(cover as usize).copied().unwrap_or_default()
    }
}

fn is_usable(image: CoverImage) -> bool {
    let shape = f32::from(image.width) / f32::from(image.height.max(1));
    image.width >= MIN_COVER_WIDTH && BOOK_SHAPES.contains(&shape)
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    let lowered = text.to_lowercase();
    needles.iter().any(|needle| lowered.contains(needle))
}

fn is_non_book(format: &str, title: &str) -> bool {
    contains_any(format, NON_BOOK_FORMATS) || contains_any(title, NON_BOOK_TITLES)
}

fn is_special(edition: &Value) -> bool {
    let fields = ["title", "subtitle", "edition_name", "physical_format"];
    let named = fields.into_iter().map(|name| text(edition, name));
    let label: Vec<&str> = named.chain(strings(edition, "publishers")).collect();
    contains_any(&label.join(" "), SPECIAL_EDITIONS)
}

fn vetted_cover(edition: &Value, shapes: &Shapes) -> u32 {
    let cover = first_cover(edition);
    let format = text(edition, "physical_format");
    let reprint = strings(edition, "publishers").any(catalog::is_reprinter);
    let usable = cover > 0 && is_usable(shapes.of(cover));
    let book = !is_non_book(format, text(edition, "title"));
    if usable && book && !reprint { cover } else { 0 }
}

fn work_covers(work: &Value, shapes: &Shapes) -> Vec<u32> {
    let covers = array(work, "covers").filter_map(Value::as_i64);
    covers
        .take(MAX_WORK_COVERS)
        .map(|id| u32::try_from(id).unwrap_or(0))
        .map(|cover| if is_usable(shapes.of(cover)) { cover } else { 0 })
        .collect()
}

fn isbns(edition: &Value) -> impl Iterator<Item = &str> {
    strings(edition, "isbn_13").chain(strings(edition, "isbn_10"))
}

fn publisher_key(edition: &Value) -> u32 {
    let Some(publisher) = strings(edition, "publishers").next() else {
        return 0;
    };
    let hash = publisher
        .to_ascii_lowercase()
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .fold(0x811c_9dc5u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    hash.max(1)
}

fn implied_language(edition: &Value, isbn_language: Option<usize>) -> Option<usize> {
    if isbn_language.is_some() {
        return isbn_language;
    }
    if isbns(edition).any(catalog::is_foreign_isbn) {
        return None;
    }
    let title = format!("{} {}", text(edition, "title"), text(edition, "subtitle"));
    if catalog::is_mostly_hangul(&title) {
        return Some(crate::language_index("ko"));
    }
    if title.chars().any(catalog::is_kana) {
        return Some(crate::language_index("ja"));
    }
    if catalog::is_mostly_cyrillic(&title) {
        return catalog::cyrillic_language(&title);
    }
    if catalog::is_mostly_telugu(&title) {
        return Some(crate::language_index("te"));
    }
    if catalog::is_mostly_greek(&title) {
        return Some(crate::language_index("el"));
    }
    if catalog::is_mostly_hebrew(&title) {
        return Some(crate::language_index("he"));
    }
    if !catalog::is_mostly_latin(&title) {
        return None;
    }
    let detected = catalog::detect_language(&title);
    let language = detected.filter(|&language| language < LANGUAGE_COUNT);
    Some(language.unwrap_or(0))
}

/// A title romanised the Library of Congress way, in the script of its language.
fn written_title(title: String, language: u8) -> String {
    let Some(code) = LANGUAGES.get(usize::from(language)) else {
        return title;
    };
    marked_cyrillic(&title, code).unwrap_or(title)
}

fn edition_flags(edition: &Value) -> u8 {
    let readable = !tags::is_unreadable(text(edition, "physical_format"));
    let flags = [
        (has_items(edition, "isbn_13") || has_items(edition, "isbn_10"), FLAG_ISBN),
        (first_cover(edition) > 0, FLAG_COVER),
        (has_items(edition, "publishers"), FLAG_PUBLISHER),
        (readable, FLAG_READABLE),
        (!text(edition, "ocaid").is_empty(), FLAG_SCAN),
    ];
    flags.iter().filter(|(set, _)| *set).fold(0, |all, (_, flag)| all | flag)
}

fn published_languages(facts: &Facts) -> u64 {
    let published = (0..LANGUAGE_COUNT).filter(|&at| facts.language_editions[at] > 0);
    published.fold(0, |mask, language| mask | 1 << language)
}

fn first_language(counts: &[u16; LANGUAGE_COUNT]) -> u8 {
    let found = counts.iter().position(|&count| count > 0);
    found.map_or(u8::MAX, |language| language as u8)
}

fn edition_from(
    edition: &Value,
    shapes: &Shapes,
    readers: &HashMap<u32, u16>,
    signals: &HashMap<u32, Signal>,
    redirects: &Redirects,
) -> Option<Edition> {
    let work = redirects.work(ol_id(keys(edition, "works").next()?.as_bytes())?);
    let signal = signals.get(&work);
    let is_read = signal.is_some_and(|signal| signal.readers() >= DESCRIBED_READERS);
    let mut facts = Facts { editions: 1, ..Facts::default() };
    for key in keys(edition, "languages") {
        facts.languages |= catalog::language_bit(key);
        if let Some(target) = catalog::target_language(key) {
            facts.language_editions[target] = 1;
        }
    }
    let isbn_language = isbns(edition).find_map(catalog::isbn_language);
    if facts.languages == 0 {
        match implied_language(edition, isbn_language) {
            Some(target) => {
                facts.language_editions[target] = 1;
                facts.languages = 1 << target;
            }
            None => facts.languages = catalog::OTHER_LANGUAGE,
        }
    }
    facts.first_year = year_of(text(edition, "publish_date"));
    facts.classes = tags::classes_of(edition);
    facts.flags = edition_flags(edition);
    let contributors = people::edition_contributors(edition);
    let translated = contributors.iter().any(|(role, _)| *role == "translator");
    if translated && facts.has(FLAG_ISBN) {
        facts.translated_languages = published_languages(&facts);
    }
    let cover = vetted_cover(edition, shapes);
    let claimed = cover == 0 || facts.language_editions == [0; LANGUAGE_COUNT];
    let covers = array(edition, "covers").filter_map(Value::as_i64);
    let language = first_language(&facts.language_editions);
    let title = catalog::edition_title(text(edition, "title"), text(edition, "subtitle"));
    Some(Edition {
        work,
        facts,
        cover,
        special: is_special(edition),
        scanned: edition.get("ocaid").is_some(),
        title: written_title(title, language),
        series: release::parse_series(&strings(edition, "series").collect::<Vec<_>>()),
        publisher: publisher_key(edition),
        imprint: strings(edition, "publishers").next().unwrap_or_default().to_string(),
        format: libraries::format_of(text(edition, "physical_format")),
        language,
        first_cover: first_cover(edition),
        key: ol_id(text(edition, "key").as_bytes()).unwrap_or(0),
        readers: ol_id(text(edition, "key").as_bytes())
            .and_then(|id| readers.get(&id).copied())
            .unwrap_or(0),
        covers: match claimed {
            true => covers.filter_map(|id| u32::try_from(id).ok()).collect(),
            false => Vec::new(),
        },
        isbns: isbns(edition).filter_map(catalog::isbn_key).collect(),
        contributors,
        description: match is_read {
            true => catalog::clean_description(description_of(edition)),
            false => String::new(),
        },
    })
}

/// Titles, ISBNs and printings of the editions in one group of languages.
struct Collected {
    built: Built,
    titles: Titles,
    isbns: Vec<(u32, u8, u32)>,
    imprints: Imprints,
}

impl Default for Collected {
    fn default() -> Collected {
        Collected {
            built: [false; LANGUAGE_COUNT],
            titles: Titles::default(),
            isbns: Vec::new(),
            imprints: Imprints::default(),
        }
    }
}

impl Collected {
    fn absorb(&mut self, edition: &Edition) {
        let titles = &mut self.titles;
        if edition.publisher > 0 {
            *titles.publisher_editions.entry(edition.publisher).or_default() += 1;
        }
        for &cover in &edition.covers {
            *slot(&mut titles.claimed_covers, cover) = true;
        }
        titles.describe(edition.work, &edition.description, &self.built);
        let counts = edition.facts.language_editions.iter().enumerate();
        let wanted =
            counts.filter(|(language, count)| **count > 0 && self.built[*language]);
        let languages: Vec<usize> = wanted.map(|(language, _)| language).collect();
        if !languages.is_empty() {
            self.imprints.add(edition);
        }
        for &language in &languages {
            let rows = edition.isbns.iter();
            self.isbns.extend(rows.map(|&isbn| (edition.work, language as u8, isbn)));
            if !edition.title.is_empty() {
                titles.push(edition, language as u8);
            }
        }
        if edition.contributors.is_empty() {
            return;
        }
        for language in languages {
            let known = titles.contributors.entry(edition.work).or_default();
            for (role, name) in &edition.contributors {
                let same = |(at, (_, seen)): &&(usize, people::Credit)| {
                    *at == language && people::same_name(seen, name)
                };
                let used = known.iter().filter(|(at, _)| *at == language).count();
                if !known.iter().any(|credit| same(&credit))
                    && used < people::MAX_CONTRIBUTORS
                {
                    known.push((language, (role, name.clone())));
                }
            }
        }
    }

    fn finish(mut self) -> (Titles, Isbns) {
        self.titles.sort();
        self.titles.records.shrink_to_fit();
        self.titles.text.shrink_to_fit();
        let isbns = Isbns::from_rows(self.isbns);
        (self.titles, self.imprints.into_isbns(isbns))
    }
}

/// One pass over the editions dump: the facts of every work, and for each group of
/// languages the titles and ISBNs of its editions.
pub fn editions(
    source: &str,
    groups: &[Built],
    signals: &HashMap<u32, Signal>,
    redirects: &Redirects,
) -> (WorkFacts, Shapes, Vec<(Titles, Isbns)>) {
    let mut facts = WorkFacts::default();
    let collected = |built: &Built| Collected { built: *built, ..Collected::default() };
    let mut collected: Vec<Collected> = groups.iter().map(collected).collect();
    let shapes = Shapes::load(source);
    let readers = edition_readers(source);
    scan(
        source,
        "editions",
        |line| {
            let edition = json_fields(line, &EDITION_FIELDS)?;
            edition_from(&edition, &shapes, &readers, signals, redirects)
        },
        |edition| {
            facts.absorb(edition.work, &edition.facts);
            collected.iter_mut().for_each(|group| group.absorb(&edition));
        },
    );
    facts.known = HashMap::new();
    let collected: Vec<(Titles, Isbns)> =
        collected.into_iter().map(Collected::finish).collect();
    for (titles, _) in &collected {
        eprintln!(
            "editions: {} titles, {} bytes",
            titles.records.len(),
            titles.text.len()
        );
    }
    (facts, shapes, collected)
}

pub struct Book {
    pub work: u32,
    pub title: String,
    pub subtitle: String,
    pub authors: Vec<u32>,
    pub tags: Vec<u8>,
    pub themes: Vec<(u16, u8)>,
    pub description: String,
    pub description_language: Option<usize>,
    pub covers: Vec<u32>,
    pub year: u16,
    /// The earliest year an edition names.
    pub first_edition: u16,
    pub editions: u16,
    pub signal: Signal,
    pub scores: [f32; LANGUAGE_COUNT],
    pub eligible: [bool; LANGUAGE_COUNT],
    pub claim: Option<Box<Claim>>,
    pub library_cover: Option<LibraryCover>,
    pub main_language: Option<usize>,
}

impl Default for Book {
    fn default() -> Book {
        Book {
            work: 0,
            title: String::new(),
            subtitle: String::new(),
            authors: Vec::new(),
            tags: Vec::new(),
            themes: Vec::new(),
            description: String::new(),
            description_language: None,
            covers: Vec::new(),
            year: 0,
            first_edition: 0,
            editions: 0,
            signal: Signal::default(),
            scores: [0.0; LANGUAGE_COUNT],
            eligible: [false; LANGUAGE_COUNT],
            claim: None,
            library_cover: None,
            main_language: None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct LibraryCover {
    pub source: u8,
    pub key: u32,
    pub language: usize,
}

pub struct Claim {
    pub groups: Vec<u32>,
    pub scores: [f32; LANGUAGE_COUNT],
    pub eligible: [bool; LANGUAGE_COUNT],
    pub tags: Vec<u8>,
    pub themes: Vec<(u16, u8)>,
    pub editions: u16,
}

pub struct Context<'a> {
    pub signals: &'a HashMap<u32, Signal>,
    pub facts: &'a WorkFacts,
    pub authors: &'a Authors,
    pub shapes: &'a Shapes,
    pub sticky: &'a [bool],
    pub titles: &'a Titles,
    pub library: &'a Library,
    pub built: &'a Built,
}

fn author_ids(work: &Value, authors: &Authors) -> Vec<u32> {
    let keys = array(work, "authors").filter_map(|entry| {
        let key = entry.get("author").and_then(|author| author.get("key"));
        key.or_else(|| entry.get("key"))?.as_str()
    });
    let known = keys
        .filter_map(|key| ol_id(key.as_bytes()))
        .flat_map(|id| authors.people(id))
        .filter(|&id| authors.get(id).is_some());
    let mut ids: Vec<u32> = Vec::new();
    let name = |id: u32| authors.get(id).map_or("", |author| author.name);
    for id in known {
        let is_repeated =
            |&other: &u32| other == id || libraries::is_misspelt(name(other), name(id));
        if !ids.iter().any(is_repeated) {
            ids.push(id);
        }
    }
    ids.truncate(MAX_AUTHORS);
    ids
}

fn description_of(work: &Value) -> &str {
    let Some(description) = work.get("description") else {
        return "";
    };
    let text = description.as_str().or_else(|| description.get("value")?.as_str());
    text.unwrap_or_default().trim()
}

fn judged(
    traits: &Traits,
    facts: &Facts,
    signal: &Signal,
    built: &Built,
) -> ([f32; LANGUAGE_COUNT], [bool; LANGUAGE_COUNT]) {
    let mut scores = [0.0; LANGUAGE_COUNT];
    let mut eligible = [false; LANGUAGE_COUNT];
    for language in (0..LANGUAGE_COUNT).filter(|&language| built[language]) {
        scores[language] = catalog::score(traits, facts, signal, language);
        eligible[language] = catalog::is_eligible(traits, facts, signal, language);
    }
    (scores, eligible)
}

fn claim(id: u32, book: &Draft, context: &Context) -> Option<Box<Claim>> {
    if context.library.is_empty() {
        return None;
    }
    let author = book.authors.first().and_then(|&id| context.authors.get(id));
    let local = context.titles.of(id).iter().filter(|record| record.language > 0);
    let local = local.map(|record| context.titles.title(record));
    let titles: Vec<&str> = std::iter::once(book.title).chain(local).collect();
    let writer = author.map(|author| libraries::Writer {
        id: book.authors[0],
        name: author.name,
        birth: author.birth,
    });
    let groups = context.library.claim(id, &titles, writer);
    if groups.is_empty() {
        return None;
    }
    let mut facts = book.facts;
    facts.absorb(&context.library.facts(&groups));
    let (scores, eligible) = judged(&book.traits, &facts, &book.signal, context.built);
    let library = context.library.subjects(&groups);
    let subjects = book.subjects.iter().copied().chain(library);
    let themes = context.library.themes(&groups);
    Some(Box::new(Claim {
        tags: tags::confident_tags(subjects, &facts.classes, facts.editions),
        themes: tags::theme_support(book.subjects.iter().copied(), &themes),
        groups,
        scores,
        eligible,
        editions: facts.editions,
    }))
}

struct Draft<'a> {
    title: &'a str,
    authors: &'a [u32],
    subjects: &'a [&'a str],
    traits: Traits,
    facts: Facts,
    signal: Signal,
}

fn book_from(id: u32, work: &Value, context: &Context) -> Option<Book> {
    let facts = context.facts.of(id);
    let signal = context.signals.get(&id).copied().unwrap_or_default();
    let sticky = context.sticky.get(id as usize).copied().unwrap_or(false);
    let title = libraries::sanitized(text(work, "title"));
    let title = title.as_str();
    let authors = author_ids(work, context.authors);
    let subjects: Vec<&str> = strings(work, "subjects").collect();
    let description = catalog::clean_description(description_of(work));
    let traits = Traits {
        has_author: !authors.is_empty(),
        good_title: !title.is_empty() && !catalog::is_bad_title(title),
        has_subjects: !subjects.is_empty(),
        bad_subject: subjects.iter().any(|subject| tags::is_bad_subject(subject)),
        has_description: description.len() >= 40,
        has_cover: first_cover(work) > 0,
    };
    let (scores, eligible) = judged(&traits, &facts, &signal, context.built);
    let draft =
        Draft { title, authors: &authors, subjects: &subjects, traits, facts, signal };
    let claim = claim(id, &draft, context);
    let claimable = claim.as_ref().is_some_and(|claim| claim.eligible.contains(&true));
    if !sticky && !eligible.contains(&true) && !claimable {
        return None;
    }
    let claimed = claim.as_ref().map_or([0.0; LANGUAGE_COUNT], |claim| claim.scores);
    let described = scores
        .iter()
        .chain(&claimed)
        .any(|&score| score >= catalog::DESCRIPTION_MIN_SCORE);
    let birth = authors.first().and_then(|&author| context.authors.get(author));
    let birth = birth.map_or(0, |author| author.birth);
    let published = year_of(text(work, "first_publish_date"));
    let editions = context.titles.of(id).iter();
    let years: Vec<u16> = editions.map(|record| record.year).collect();
    let is_possible = |year: u16| work_year(&[year], birth) > 0;
    let possible = years.iter().copied().filter(|&year| is_possible(year)).min();
    let first_year = match is_possible(facts.first_year) {
        true => facts.launch_year(),
        false => possible.unwrap_or(0),
    };
    let year = work_year(&[published, first_year], birth);
    Some(Book {
        work: id,
        title: title.to_string(),
        subtitle: libraries::sanitized(text(work, "subtitle")),
        themes: tags::theme_support(subjects.iter().copied(), &[]),
        tags: tags::confident_tags(subjects.into_iter(), &facts.classes, facts.editions),
        description_language: catalog::detect_language(&description),
        description: if described { description } else { String::new() },
        authors,
        covers: work_covers(work, context.shapes),
        year,
        first_edition: first_year,
        editions: facts.editions,
        signal,
        scores,
        eligible,
        claim,
        library_cover: None,
        main_language: main_language(&facts),
    })
}

fn main_language(facts: &Facts) -> Option<usize> {
    let counted =
        (0..LANGUAGE_COUNT).filter(|&language| facts.language_editions[language] > 0);
    counted.max_by_key(|&language| (facts.language_editions[language], Reverse(language)))
}

type WorkLine = (Option<String>, String, Option<Book>);

/// The book of a works line and, when `kept`, the line again with only its wanted fields.
fn work_line(line: &[u8], context: &Context, kept: bool) -> Option<WorkLine> {
    if field(line, 0) != b"/type/work" {
        return None;
    }
    let id = ol_id(field(line, 1))?;
    let month = String::from_utf8_lossy(field(line, 3).get(..10)?).into_owned();
    let has_editions = context.facts.of(id).editions > 0;
    let sticky = context.sticky.get(id as usize).copied().unwrap_or(false);
    let listed = has_editions || sticky;
    let work = (listed || kept).then(|| json_fields(line, &WORK_FIELDS));
    if listed && work == Some(None) {
        return None;
    }
    let work = work.flatten();
    let replayed = work.as_ref().filter(|_| kept);
    let replayed =
        replayed.map(|work| format!("/type/work\t/works/OL{id}W\t\t{month}\t{work}\n"));
    let book = work.filter(|_| listed);
    let book = book.and_then(|work| book_from(id, &work, context));
    Some((replayed, month, book))
}

pub struct Works {
    pub books: Vec<Book>,
    pub month: String,
}

/// The books of the works dump. The first pass keeps the wanted fields of every line in
/// `replay`, which later passes read instead: nothing to unpack and far less to parse.
pub fn works(source: &str, replay: &Path, context: &Context) -> Works {
    let started = std::time::Instant::now();
    let mut works = Works { books: Vec::new(), month: String::new() };
    let partial = replay.with_extension("partial");
    let mut kept = (!replay.exists()).then(|| {
        let file = File::create(&partial).expect("create works replay");
        io::BufWriter::with_capacity(1 << 20, file)
    });
    let reader = match kept {
        Some(_) => open(source, "works"),
        None => open_location(&replay.to_string_lossy(), b"\n"),
    };
    let keeps = kept.is_some();
    let absorb = |(replayed, month, book): WorkLine| {
        if let (Some(file), Some(line)) = (&mut kept, replayed) {
            file.write_all(line.as_bytes()).expect("write works replay");
        }
        if month > works.month {
            works.month = month;
        }
        works.books.extend(book);
    };
    scan_records(reader, b"\n", |line| work_line(line, context, keeps), absorb);
    if let Some(mut file) = kept {
        file.flush().expect("write works replay");
        std::fs::rename(&partial, replay).expect("keep works replay");
    }
    eprintln!("scanned works in {:.0?}", started.elapsed());
    works.books.sort_unstable_by_key(|book| book.work);
    works
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_titles_are_clipped_on_a_character_boundary() {
        let title = "Книга ".repeat(30);
        let series = "Серия ".repeat(30);
        let mut titles = super::Titles::default();
        titles.add((7, 3), &title, (&series, 2), 2001);
        titles.add((7, 4), "Short", ("", 0), 2002);
        let [long, short] = titles.of(7) else { panic!("two records") };
        assert!(title.starts_with(titles.title(long)) && titles.title(long).len() <= 255);
        assert!(series.starts_with(titles.series(long)));
        assert!(titles.title(long).len() > 250 && titles.series(long).len() > 250);
        assert_eq!((titles.title(short), titles.series(short)), ("Short", ""));
    }

    #[test]
    fn pen_names_of_several_people_are_authors_and_committees_are_not() {
        let author =
            |name: &str| serde_json::json!({"entity_type": "org", "personal_name": name});
        assert!(!is_corporate(&author("A. B. Penname")));
        assert!(is_corporate(&author("")));
        assert!(!is_corporate(&serde_json::json!({"name": "Anna Berg"})));
    }

    #[test]
    fn the_longest_description_of_each_built_language_is_kept() {
        let mut built = [false; LANGUAGE_COUNT];
        built[0] = true;
        let mut titles = Titles::default();
        let long = "This is the story of a boy who finds that he can be a fox.";
        for text in ["It is the story of a fox.", long, "It was the fox.", ""] {
            titles.describe(7, text, &built);
        }
        let german = "Das ist die Geschichte von einem Jungen und einem Fuchs.";
        titles.describe(7, german, &built);
        assert_eq!(titles.descriptions(7), [(0, long.to_string())]);
        assert!(titles.descriptions(8).is_empty());
    }

    #[test]
    fn records_of_one_person_join_and_namesakes_stay_apart() {
        let directory =
            std::env::temp_dir().join(format!("authors-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let line = |id: u32, name: &str, birth: &str, wikidata: &str| {
            let author = serde_json::json!({
                "name": name,
                "birth_date": birth,
                "remote_ids": {"wikidata": wikidata},
            });
            format!("/type/author\t/authors/OL{id}A\t1\t2026-11-30\t{author}\n")
        };
        let lines = [
            line(1, "Emil Falk", "1847", "Q1"),
            line(2, "Emil Falk", "", ""),
            line(3, "Taro Yamada", "1980", "Q2"),
            line(4, "Yamada Taro", "", "Q2"),
            line(5, "John Holm", "1778", "Q3"),
            line(6, "John Holm", "1841", ""),
            line(7, "John Holm", "", ""),
            line(8, "Jane Roe", "1950", ""),
            line(9, "Jane Roe", "", ""),
            line(10, "Peter Vik", "", "Q1"),
            line(11, "D. R. Lund", "1889", "Q4"),
            line(12, "R. D. Lund", "", ""),
            line(13, "J. Olaf Dahl", "1816", "Q5"),
            line(14, "Olaf J. Dahl", "", "Q6"),
        ];
        write_dump(&directory, "authors", &lines);
        let authors = authors(&directory.to_string_lossy(), &Redirects::default());
        let canonical: Vec<u32> = (1..=14).map(|id| authors.canonical(id)).collect();
        assert_eq!(canonical, [1, 1, 3, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn records_of_several_known_people_stand_for_each_of_them() {
        let directory =
            std::env::temp_dir().join(format!("crowds-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let line = |id: u32, name: &str| {
            let author = serde_json::json!({"name": name});
            format!("/type/author\t/authors/OL{id}A\t1\t2026-11-30\t{author}\n")
        };
        let lines = [
            line(1, "Anna Berg"),
            line(2, "Emil Falk"),
            line(3, "Anna Berg, Emil Falk"),
            line(4, "Anna Berg/ Nobody Known"),
            line(5, "Falk, Emil"),
            line(6, "Emil Falk, Jr."),
        ];
        write_dump(&directory, "authors", &lines);
        let authors = authors(&directory.to_string_lossy(), &Redirects::default());
        assert_eq!(authors.people(3), [1, 2]);
        assert_eq!(authors.people(4), [4]);
        assert_eq!(authors.people(5), authors.people(2));
        assert_eq!(authors.people(6).len(), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn published(years: &[(u16, usize)]) -> Facts {
        let mut facts = Facts::default();
        for year in years.iter().flat_map(|&(year, count)| vec![year; count]) {
            facts.absorb(&Facts { first_year: year, ..Facts::default() });
        }
        facts
    }

    #[test]
    fn a_stray_year_before_a_launch_with_many_editions_is_ignored() {
        let launched = |years: &[(u16, usize)]| published(years).launch_year();
        assert_eq!(launched(&[(2021, 6), (2019, 1), (2021, 2)]), 2021);
        assert_eq!(launched(&[(2020, 10), (2019, 1)]), 2020);
        assert_eq!(launched(&[(2020, 9), (2019, 1)]), 2019);
        assert_eq!(launched(&[(2021, 9), (2019, 1), (2020, 1)]), 2019);
        assert_eq!(launched(&[(2021, 12), (2019, 2)]), 2019);
        assert_eq!(launched(&[(1813, 1), (1894, 12)]), 1813);
        assert_eq!(launched(&[(0, 3), (2014, 1), (2016, 5)]), 2014);
        assert_eq!(launched(&[]), 0);
    }

    #[test]
    fn years_of_merged_works_add_up() {
        let mut merged = published(&[(2021, 2), (2023, 1)]);
        merged.absorb(&published(&[(2019, 1), (2021, 1), (2030, 1)]));
        assert!(merged == published(&[(2019, 1), (2021, 3), (2023, 1), (2030, 1)]));
    }

    #[test]
    fn work_years_before_the_author_could_write_ignored() {
        assert_eq!(work_year(&[1927, 1732], 1873), 1927);
        assert_eq!(work_year(&[0, 1732], 1873), 0);
        assert_eq!(work_year(&[1927, 1925], 1873), 1925);
        assert_eq!(work_year(&[1732, 0], 0), 1732);
    }

    use super::*;

    #[test]
    fn romanised_open_library_titles_take_their_languages_script() {
        let language = |code| crate::language_index(code) as u8;
        let written =
            |title: &str, code| written_title(title.to_string(), language(code));
        assert_eq!(written("Sobranie sochineniĭ", "ru"), "Собрание сочинений");
        assert_eq!(written("Raspad", "ru"), "Raspad");
        assert_eq!(written("Kaliĭ", "de"), "Kaliĭ");
        assert_eq!(written_title("Voĭna i mir".to_string(), u8::MAX), "Voĭna i mir");
    }

    #[test]
    fn only_translated_editions_with_an_isbn_vouch_for_their_language() {
        let edition = |isbn: &str, translator: &str| {
            let listed = |text: &str| (!text.is_empty()).then(|| [text.to_string()]);
            let value = serde_json::json!({
                "works": [{"key": "/works/OL7W"}],
                "languages": [{"key": "/languages/ger"}],
                "title": "Stolz und Vorurteil",
                "isbn_13": listed(isbn),
                "translated_by": listed(translator),
            });
            let readers = HashMap::new();
            let (shapes, redirects) = (Shapes::default(), Redirects::default());
            let signals = HashMap::new();
            let edition = edition_from(&value, &shapes, &readers, &signals, &redirects);
            edition.expect("edition").facts.translated_languages
        };
        let german = 1 << crate::language_index("de");
        assert_eq!(edition("9783150099850", "Werner Beyer"), german);
        assert_eq!(edition("9783150099850", ""), 0);
        assert_eq!(edition("", "Werner Beyer"), 0);
    }

    fn printed(isbns: &[u32], year: u16, publisher: &str) -> Edition {
        Edition {
            isbns: isbns.to_vec(),
            facts: Facts { first_year: year, ..Facts::default() },
            imprint: publisher.to_string(),
            ..Edition::default()
        }
    }

    #[test]
    fn work_facts_add_up_like_one_table_row_per_work() {
        let edition = |year: u16, language: usize| {
            let mut facts = Facts {
                editions: 1,
                first_year: year,
                flags: FLAG_ISBN,
                ..Facts::default()
            };
            facts.language_editions[language] = 1;
            facts
        };
        let editions = [
            (7, edition(1990, 0)),
            (3, edition(2001, 1)),
            (9, edition(1990, 0)),
            (7, edition(1985, 1)),
            (7, edition(2010, 0)),
        ];
        let mut facts = WorkFacts::default();
        let mut table = vec![Facts::default(); 10];
        for (work, edition) in &editions {
            facts.absorb(*work, edition);
            table[*work as usize].absorb(edition);
        }
        assert!((0..12).all(|work| {
            let expected = table.get(work as usize).copied().unwrap_or_default();
            facts.of(work) == expected
        }));
        assert_eq!(facts.of(7).first_year, 1985);
        assert_eq!(facts.of(7).language_editions[..2], [2, 1]);
        assert_eq!((facts.shared.len(), facts.merged.len()), (2, 1));
    }

    fn write_dump(directory: &Path, name: &str, lines: &[String]) {
        let dump = directory.join(format!("ol_dump_{name}_2026-01-31.txt.gz"));
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        packed.write_all(lines.concat().as_bytes()).unwrap();
        std::fs::write(dump, packed.finish().unwrap()).unwrap();
    }

    fn redirect(from: &str, to: &str) -> String {
        let body = format!(r#"{{"key": "{from}", "location": "{to}"}}"#);
        format!("/type/redirect\t{from}\t2\t2026-01-01T00:00:00\t{body}\n")
    }

    #[test]
    fn redirects_resolve_merged_works_and_authors() {
        let directory =
            std::env::temp_dir().join(format!("redirects-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.to_str().unwrap();
        assert_eq!(redirects(source).work(5), 5);

        write_dump(
            &directory,
            "redirects",
            &[
                redirect("/works/OL1W", "/works/OL2W"),
                redirect("/works/OL2W", "/works/OL3W"),
                redirect("/works/OL7W", "/works/OL8W"),
                redirect("/works/OL8W", "/works/OL7W"),
                redirect("/authors/OL1A", "/authors/OL4A"),
                redirect("/authors/OL5A", "/works/OL6W"),
                redirect("/about", "/about/me"),
                "/type/redirect\t/works/OL9W\t1\t2026\t{broken\n".to_string(),
            ],
        );
        let author = |id: u32, name: &str| {
            let body = format!(r#"{{"name": "{name}"}}"#);
            format!("/type/author\t/authors/OL{id}A\t1\t2026\t{body}\n")
        };
        write_dump(&directory, "authors", &[author(4, "Jane Austen")]);
        let row = |work: u32, value: &str| format!("/works/OL{work}W\t\t{value}\t2026\n");
        write_dump(&directory, "ratings", &[row(1, "5"), row(3, "3")]);
        write_dump(&directory, "reading-log", &[row(2, "Want to Read"), row(3, "A")]);

        let redirects = redirects(source);
        assert_eq!([1, 2, 3, 4].map(|work| redirects.work(work)), [3, 3, 3, 4]);
        assert!([7, 8].contains(&redirects.work(7)));
        assert_eq!((redirects.author(1), redirects.author(5)), (4, 5));
        assert_eq!(redirects.works.len(), 4);

        let signals = signals(source, &redirects);
        let merged = signals[&3];
        assert_eq!((merged.ratings, merged.rating_total), (2, 8));
        assert_eq!((merged.want, merged.finished), (1, 1));
        assert_eq!(signals.len(), 1);

        let authors = authors(source, &redirects);
        let work = serde_json::json!({
            "authors": [
                {"author": {"key": "/authors/OL1A"}},
                {"author": {"key": "/authors/OL4A"}},
                {"author": {"key": "/authors/OL5A"}},
            ]
        });
        assert_eq!(author_ids(&work, &authors), [4]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn works_replay_gives_the_books_of_the_dump() {
        let directory =
            std::env::temp_dir().join(format!("works-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let line = |id: u32, body: &str| {
            format!("/type/work\t/works/OL{id}W\t2\t2026-01-0{id}T00:00:00\t{body}\n")
        };
        let work = |title: &str| {
            format!(r#"{{"title": "{title}", "type": {{"key": "/type/work"}}}}"#)
        };
        let lines = [
            line(1, &work("Emma")),
            "/type/redirect\t/works/OL2W\t1\t2026-02-01T00:00:00\t{}\n".to_string(),
            line(3, &work("Persuasion")),
            line(4, "{broken"),
        ];
        let dump = directory.join("ol_dump_works_2026-01-31.txt.gz");
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        packed.write_all(lines.concat().as_bytes()).unwrap();
        std::fs::write(&dump, packed.finish().unwrap()).unwrap();

        let (facts, authors, shapes) = Default::default();
        let (titles, library, signals) = Default::default();
        let context = Context {
            signals: &signals,
            facts: &facts,
            authors: &authors,
            shapes: &shapes,
            sticky: &[false, true, false, true, true],
            titles: &titles,
            library: &library,
            built: &[true; LANGUAGE_COUNT],
        };
        let replay = directory.join("works.jsonl");
        let source = directory.to_str().unwrap();
        let listed = |works: Works| {
            let books = works.books.into_iter();
            let titles: Vec<(u32, String)> =
                books.map(|book| (book.work, book.title)).collect();
            (works.month, titles)
        };
        let first = listed(works(source, &replay, &context));
        std::fs::remove_file(dump).unwrap();
        let second = listed(works(source, &replay, &context));
        let books = vec![(1, "Emma".to_string()), (3, "Persuasion".to_string())];
        assert_eq!(first, ("2026-01-03".to_string(), books));
        assert_eq!(first, second);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn wanted_fields_parse_like_the_whole_line() {
        let line = concat!(
            "/type/work\t/works/OL1W\t3\t2026-01-01\t",
            r#"{"title": "Emma", "links": [{"url": "x", "title": "y"}], "#,
            r#""covers": [12, -1], "type": {"key": "/type/work"}, "#,
            r#""description": {"type": "/type/text", "value": "A \"novel\"."}}"#,
        )
        .as_bytes();
        let whole = json(line).unwrap();
        let wanted = json_fields(line, &WORK_FIELDS).unwrap();
        let fields: Vec<&String> = wanted.as_object().unwrap().keys().collect();
        assert_eq!(fields, ["covers", "description", "title"]);
        assert!(fields.iter().all(|name| wanted[name.as_str()] == whole[name.as_str()]));
        let broken = [&b"key\t{\"title\": \"Emma\"} trailing"[..], b"key\t[1]"];
        assert!(broken.iter().all(|line| json_fields(line, &WORK_FIELDS).is_none()));
    }

    #[test]
    fn scan_absorbs_records_in_file_order_for_any_thread_count() {
        let count = 3 * BLOCK_BYTES / 8;
        let text: String = (0..count).map(|number| format!("{number:07}\n")).collect();
        let parse = |line: &[u8]| std::str::from_utf8(line).ok()?.parse::<usize>().ok();
        for threads in [1, 2, 16] {
            parallel::set_threads(threads);
            let reader = Box::new(io::Cursor::new(text.clone().into_bytes()));
            let mut absorbed = Vec::new();
            scan_records(reader, b"\n", parse, |number| absorbed.push(number));
            assert!(absorbed.iter().copied().eq(0..count), "{threads} threads");
        }
        parallel::set_threads(0);
    }

    #[test]
    fn imprints_prefer_named_publishers_and_survive_extension() {
        let mut imprints = Imprints::default();
        imprints.add(&printed(&[7], 2001, ""));
        imprints.add(&printed(&[7, 8], 1999, "Carlsen,"));
        imprints.add(&printed(&[9], 0, "[s.n.]"));
        let mut isbns = imprints.into_isbns(Isbns::from_rows(vec![(1, 0, 7)]));
        isbns.extend(vec![(2, 0, 8)]);
        let found = |isbn| isbns.imprint(isbn).map(|found| (found.year, found.publisher));
        assert_eq!(found(7), Some((1999, "Carlsen")));
        assert_eq!(found(8), Some((1999, "Carlsen")));
        assert_eq!(found(9), None);
        assert_eq!(isbns.of(2, 0), &[8]);
    }

    #[test]
    fn imprints_keep_format_cover_language_and_edition() {
        let mut imprints = Imprints::default();
        imprints.add(&printed(&[7], 2001, "Carlsen"));
        imprints.add(&Edition {
            format: libraries::HARDCOVER,
            first_cover: 42,
            language: 1,
            key: 99,
            ..printed(&[7], 2001, "Carlsen")
        });
        imprints.add(&Edition {
            format: libraries::EBOOK,
            language: u8::MAX,
            ..printed(&[8], 0, "")
        });
        let isbns = imprints.into_isbns(Isbns::default());
        let found = isbns.imprint(7).unwrap();
        assert_eq!((found.format, found.cover), (libraries::HARDCOVER, 42));
        assert_eq!((found.language, found.edition), (Some(1), 99));
        let bare = isbns.imprint(8).unwrap();
        assert_eq!((bare.format, bare.language), (libraries::EBOOK, None));
    }
}
