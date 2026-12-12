use crate::images::cover_url;
use crate::translated::{Translated, native};
use builder::reader::Series as ListedSeries;
use builder::reader::{Book, Catalogue, Data, Description, Facts, Popularity, isbn_of};
use builder::search::{Hit, search_all};
use builder::sidecar::{Extras, Person, Sidecar};
use builder::web::{AuthorEntry, Site, author_groups, merged, stats_at};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

pub const WEB: &str = "books.bin";
const SIMILARITY_SHARE: f64 = 0.7;
const MIN_SIMILARITY: f64 = 0.2;
const DAILY_CANDIDATES: usize = 20;
const ISBN_BASE: u64 = 978_000_000_000;
const MAX_QUERY_CHARACTERS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Member {
    pub language: usize,
    pub work: u32,
}

pub enum Found {
    Members(Vec<Member>),
    Moved(u32),
}

pub enum Choice {
    Member(Member),
    Moved(u32),
    Missing,
}

pub struct Author {
    pub number: u32,
    pub name: String,
    pub born: u32,
    pub person: Person,
    pub works: Vec<Member>,
}

pub struct Series {
    pub name: String,
    pub first: u32,
    pub position: u32,
    pub members: Vec<Member>,
    pub positions: Vec<u32>,
}

pub struct Library {
    pub release: String,
    pub version: String,
    pub catalogues: Vec<Catalogue>,
    members: HashMap<u32, Vec<Member>>,
    unified: HashMap<u32, u32>,
    extras: Option<Sidecar>,
    people: Option<Sidecar>,
    bios: Option<Sidecar>,
    titles: Option<Sidecar>,
    authors: Vec<AuthorEntry>,
    author_aliases: HashMap<u32, u32>,
    author_groups: HashMap<u32, Vec<u32>>,
    popular: Vec<Vec<(u32, Vec<u8>)>>,
    norms: Vec<Vec<f64>>,
    most_read: OnceLock<Vec<(Member, Book)>>,
    isbns: Vec<Vec<(u32, u32)>>,
    weights: Vec<Vec<f64>>,
    stats: Vec<Data>,
    pub work_count: usize,
    pub author_count: usize,
}

fn fill(mut merged: Extras, extras: Extras) -> Extras {
    let add_pairs = |target: &mut Vec<(String, String)>, found: Vec<(String, String)>| {
        for (language, text) in found {
            if !target.iter().any(|(known, _)| *known == language) {
                target.push((language, text));
            }
        }
    };
    add_pairs(&mut merged.descriptions, extras.descriptions);
    add_pairs(&mut merged.titles, extras.titles);
    for identifier in extras.identifiers {
        if !merged.identifiers.contains(&identifier) {
            merged.identifiers.push(identifier);
        }
    }
    for (role, name) in extras.contributors {
        let known = merged.contributors.iter().any(|(_, seen)| seen.starts_with(&name));
        if role != "translator" && !known {
            merged.contributors.push((role, name));
        }
    }
    if merged.original_title.is_empty() {
        merged.original_title = extras.original_title;
    }
    merged
}

const LANGUAGE_NAMES: [(&str, &str, &str); 37] = [
    ("en", "English", "English"),
    ("de", "German", "Deutsch"),
    ("fr", "French", "Français"),
    ("es", "Spanish", "Español"),
    ("et", "Estonian", "Eesti"),
    ("sv", "Swedish", "Svenska"),
    ("pl", "Polish", "Polski"),
    ("cs", "Czech", "Čeština"),
    ("ko", "Korean", "한국어"),
    ("fi", "Finnish", "Suomi"),
    ("ja", "Japanese", "日本語"),
    ("lv", "Latvian", "Latviešu"),
    ("lt", "Lithuanian", "Lietuvių"),
    ("it", "Italian", "Italiano"),
    ("nl", "Dutch", "Nederlands"),
    ("pt", "Portuguese", "Português"),
    ("ru", "Russian", "Русский"),
    ("zh", "Chinese", "中文"),
    ("da", "Danish", "Dansk"),
    ("no", "Norwegian", "Norsk"),
    ("hu", "Hungarian", "Magyar"),
    ("uk", "Ukrainian", "Українська"),
    ("bg", "Bulgarian", "Български"),
    ("sr", "Serbian", "Српски"),
    ("tr", "Turkish", "Türkçe"),
    ("ro", "Romanian", "Română"),
    ("hr", "Croatian", "Hrvatski"),
    ("ca", "Catalan", "Català"),
    ("el", "Greek", "Ελληνικά"),
    ("ar", "Arabic", "العربية"),
    ("he", "Hebrew", "עברית"),
    ("hi", "Hindi", "हिन्दी"),
    ("te", "Telugu", "తెలుగు"),
    ("ta", "Tamil", "தமிழ்"),
    ("kn", "Kannada", "ಕನ್ನಡ"),
    ("ml", "Malayalam", "മലയാളം"),
    ("bn", "Bengali", "বাংলা"),
];

pub fn language_name(code: &str) -> &'static str {
    names(code).map_or("Other", |(english, _)| english)
}

pub fn native_name(code: &str) -> &'static str {
    names(code).map_or("Other", |(_, native)| native)
}

fn names(code: &str) -> Option<(&'static str, &'static str)> {
    let found = LANGUAGE_NAMES.iter().find(|(known, _, _)| *known == code)?;
    Some((found.1, found.2))
}

pub fn shortened(query: &str) -> &str {
    let end = query.char_indices().nth(MAX_QUERY_CHARACTERS);
    end.map_or(query, |(index, _)| &query[..index])
}

pub fn isbn_key(text: &str) -> Option<u32> {
    let digits: Vec<u32> = text
        .chars()
        .filter(|character| !matches!(character, '-' | ' '))
        .map(|character| match character {
            'X' | 'x' => Some(10),
            _ => character.to_digit(10),
        })
        .collect::<Option<_>>()?;
    let twelve = match digits.len() {
        10 => {
            let sum: u32 = digits.iter().zip((1..=10).rev()).map(|(d, w)| d * w).sum();
            if !sum.is_multiple_of(11) || digits[..9].contains(&10) {
                return None;
            }
            [&[9, 7, 8][..], &digits[..9]].concat()
        }
        13 => {
            let sum: u32 =
                digits.iter().zip([1, 3].iter().cycle()).map(|(d, w)| d * w).sum();
            if !sum.is_multiple_of(10) || digits.contains(&10) {
                return None;
            }
            digits[..12].to_vec()
        }
        _ => return None,
    };
    let number =
        twelve.iter().fold(0u64, |number, &digit| number * 10 + u64::from(digit));
    u32::try_from(number.checked_sub(ISBN_BASE)?).ok()
}

impl Library {
    pub fn open(path: &Path) -> Result<Library, String> {
        let database = path.join(WEB);
        if path.is_file() {
            return Ok(Library::new(Site::open(path)?));
        }
        if database.is_file() {
            return Ok(Library::new(Site::open(&database)?));
        }
        Ok(Library::new(Site::from_release(path)?))
    }

    fn new(site: Site) -> Library {
        let mut library = Library {
            release: site.month,
            version: site.digest,
            catalogues: site.catalogues,
            members: HashMap::new(),
            unified: site.works.unified_ids(),
            extras: site.extras,
            people: site.people,
            bios: site.bios,
            titles: site.titles,
            authors: site.index.authors,
            author_aliases: site.works.authors.iter().copied().collect(),
            author_groups: author_groups(&site.works),
            popular: site.index.popular,
            norms: Vec::new(),
            most_read: OnceLock::new(),
            isbns: site.index.isbns,
            weights: site.index.weights,
            stats: site.index.stats,
            work_count: 0,
            author_count: 0,
        };
        let mut numbers: Vec<u32> =
            library.authors.iter().map(|entry| library.author_of(entry.number)).collect();
        numbers.sort_unstable();
        numbers.dedup();
        library.author_count = numbers.len();
        for (unified, members) in site.works.works {
            let members = members.into_iter().filter_map(|(language, work)| {
                let code = site.works.languages.get(language as usize)?;
                Some(Member { language: library.language(code)?, work })
            });
            library.members.insert(unified, members.collect());
        }
        let total: usize =
            library.catalogues.iter().map(|c| c.work_count() as usize).sum();
        let merged: usize =
            library.members.values().map(|m| m.len().saturating_sub(1)).sum();
        library.work_count = total.saturating_sub(merged);
        library.norms = library.tag_norms();
        library
    }

    fn tag_norms(&self) -> Vec<Vec<f64>> {
        let norm = |language: usize, tags: &[u8]| {
            let squares = tags.iter().map(|&tag| self.squared_weight(language, tag));
            squares.sum::<f64>().sqrt()
        };
        let languages = self.popular.iter().enumerate();
        let norms = languages.map(|(language, works)| {
            works.iter().map(|(_, tags)| norm(language, tags)).collect()
        });
        norms.collect()
    }

    pub fn language(&self, code: &str) -> Option<usize> {
        self.catalogues.iter().position(|catalogue| catalogue.language == code)
    }

    pub fn code(&self, member: Member) -> &str {
        &self.catalogues[member.language].language
    }

    pub fn unified_of(&self, work: u32) -> u32 {
        self.unified.get(&work).copied().unwrap_or(work)
    }

    fn holds(&self, member: Member) -> bool {
        let works = self.catalogues[member.language].works();
        works.binary_search(&member.work).is_ok()
    }

    fn score(&self, member: Member) -> f64 {
        self.catalogues[member.language].score(member.work)
    }

    fn by_popularity(&self, members: &mut [Member]) {
        members.sort_by(|a, b| {
            self.score(*b).total_cmp(&self.score(*a)).then(a.language.cmp(&b.language))
        });
    }

    pub fn display(&self, id: u32, wanted: Option<usize>) -> Option<Member> {
        let members = self.members(id);
        let preferred = members.iter().find(|member| Some(member.language) == wanted);
        preferred.or(members.first()).copied()
    }

    pub fn find(&self, id: u32) -> Option<Found> {
        let unified = self.unified_of(id);
        if unified != id {
            return Some(Found::Moved(unified));
        }
        let mut members: Vec<Member> = match self.members.get(&id) {
            Some(members) => members.clone(),
            None => (0..self.catalogues.len())
                .map(|language| Member { language, work: id })
                .collect(),
        };
        members.retain(|&member| self.holds(member));
        if !members.is_empty() {
            members.sort_by_key(|member| member.language);
            return Some(Found::Members(members));
        }
        let moved = self.catalogues.iter().find_map(|catalogue| catalogue.alias(id));
        let moved = moved.filter(|&work| work != id)?;
        Some(Found::Moved(self.unified_of(moved)))
    }

    pub fn choose(&self, id: u32, code: Option<&str>) -> Choice {
        let members = match self.find(id) {
            Some(Found::Members(members)) => members,
            Some(Found::Moved(to)) => return Choice::Moved(to),
            None => return Choice::Missing,
        };
        let wanted =
            |member: &&Member| code.is_none_or(|code| self.code(**member) == code);
        members
            .iter()
            .find(wanted)
            .map_or(Choice::Missing, |&member| Choice::Member(member))
    }

    pub fn members(&self, id: u32) -> Vec<Member> {
        match self.find(id) {
            Some(Found::Members(members)) => members,
            _ => Vec::new(),
        }
    }

    /// The edition of a work in one language, by its shared or its own id.
    pub fn edition(&self, work: u32, code: &str) -> Option<Member> {
        let mut members = self.members(self.unified_of(work)).into_iter();
        let shared = members.find(|&member| self.code(member) == code);
        shared.or_else(|| Some(Member { language: self.language(code)?, work }))
    }

    pub fn book(&self, member: Member) -> Option<Book> {
        self.catalogues[member.language].book(member.work)
    }

    pub fn facts(&self, member: Member) -> Option<Facts> {
        self.catalogues[member.language].facts(member.work)
    }

    pub fn isbns(&self, member: Member) -> Vec<String> {
        let pairs = &self.isbns[member.language];
        let start = pairs.partition_point(|&(work, _)| work < member.work);
        let owned = pairs[start..].iter().take_while(|&&(work, _)| work == member.work);
        owned.map(|&(_, isbn)| isbn_of(isbn)).collect()
    }

    pub fn description(&self, member: Member) -> Option<Description> {
        self.catalogues[member.language].description(member.work)
    }

    pub fn extras(&self, member: Member) -> Option<Extras> {
        self.extras.as_ref()?.extras_of(self.code(member), member.work)
    }

    pub fn work_extras(&self, id: u32, member: Member) -> Extras {
        let own = self.extras(member).unwrap_or_default();
        let others = self.members(id).into_iter().filter(|&other| other != member);
        others.filter_map(|other| self.extras(other)).fold(own, fill)
    }

    pub fn tags(&self, member: Member, book: &Book) -> Vec<(String, String)> {
        let catalogue = &self.catalogues[member.language];
        let Some((segment, _)) = catalogue.locate(member.work) else {
            return Vec::new();
        };
        let tags = &catalogue.segments[segment].tags;
        let found = book.tags.iter().filter_map(|&tag| tags.get(tag as usize));
        found.map(|tag| (tag.slug.clone(), tag.label.clone())).collect()
    }

    pub fn has_tag(&self, member: Member, tags: &[u8], slug: &str) -> bool {
        let catalogue = &self.catalogues[member.language];
        let Some((segment, _)) = catalogue.locate(member.work) else { return false };
        let known = &catalogue.segments[segment].tags;
        tags.iter()
            .any(|&tag| known.get(tag as usize).is_some_and(|tag| tag.slug == slug))
    }

    pub fn tag_label(&self, member: Member, slug: &str) -> Option<String> {
        let catalogue = &self.catalogues[member.language];
        let (segment, _) = catalogue.locate(member.work)?;
        let tags = &catalogue.segments[segment].tags;
        tags.iter().find(|tag| tag.slug == slug).map(|tag| tag.label.clone())
    }

    fn series_sources(&self, member: Member) -> Vec<(Member, ListedSeries)> {
        let title = self.book(member).map(|book| book.title.to_lowercase());
        let members = self.members(self.unified_of(member.work)).into_iter();
        let mut found: Vec<(Member, ListedSeries)> = members
            .filter_map(|source| {
                Some((source, self.catalogues[source.language].series(source.work)?))
            })
            .collect();
        found.sort_by_key(|(source, series)| {
            let named =
                title.as_ref().is_some_and(|t| t.contains(&series.name.to_lowercase()));
            (*source != member, !named)
        });
        found
    }

    fn volumes(&self, source: Member, series: &ListedSeries) -> BTreeMap<u32, u32> {
        let catalogue = &self.catalogues[source.language];
        let mut volumes = BTreeMap::new();
        for (index, &work) in series.members.iter().enumerate() {
            let at = catalogue.facts(work).map_or(0, |facts| facts.position);
            let position = if at > 0 { at } else { index as u32 + 1 };
            volumes.entry(position).or_insert(self.unified_of(work));
        }
        volumes
    }

    pub fn series(&self, member: Member) -> Option<Series> {
        let id = self.unified_of(member.work);
        let sources = self.series_sources(member);
        let (first, listed) = sources.first()?;
        let mut volumes = self.volumes(*first, listed);
        let agreeing: Vec<BTreeMap<u32, u32>> = sources[1..]
            .iter()
            .map(|(source, listed)| self.volumes(*source, listed))
            .filter(|theirs| {
                let at = |work: &u32| volumes.iter().find(|(_, known)| *known == work);
                let shared = theirs.iter().any(|(p, work)| volumes.get(p) == Some(work));
                let fits = theirs.iter().all(|(position, work)| {
                    volumes.get(position).is_none_or(|known| known == work)
                        && at(work).is_none_or(|(known, _)| known == position)
                });
                shared && fits
            })
            .collect();
        let gapless =
            |found: &BTreeMap<u32, u32>| found.keys().copied().eq(1..=found.len() as u32);
        let last =
            |found: &BTreeMap<u32, u32>| found.keys().next_back().copied().unwrap_or(0);
        let complete = agreeing.iter().filter(|theirs| gapless(theirs));
        let end = complete.map(last).fold(last(&volumes), u32::max);
        for theirs in agreeing {
            let open = gapless(&theirs);
            let filling =
                theirs.into_iter().filter(|(position, _)| open || *position <= end);
            for (position, work) in filling {
                volumes.entry(position).or_insert(work);
            }
        }
        let shown = volumes.iter().filter_map(|(&position, &work)| {
            Some((position, self.display(work, Some(member.language))?))
        });
        let (positions, members): (Vec<u32>, Vec<Member>) = shown.unzip();
        let position =
            volumes.iter().find(|(_, work)| **work == id).map_or(0, |(at, _)| *at);
        let name = self.local_series_name(member, *first, listed, volumes.values())?;
        Some(Series {
            name,
            first: *volumes.values().next()?,
            position,
            members,
            positions,
        })
    }

    pub fn series_label(&self, member: Member) -> Option<String> {
        let (source, listed) = self.series_sources(member).into_iter().next()?;
        let position = self.catalogues[source.language].facts(source.work)?.position;
        let volumes = self.volumes(source, &listed);
        let name = self.local_series_name(member, source, &listed, volumes.values())?;
        Some(match position {
            0 => name,
            position => format!("{name} #{position}"),
        })
    }

    fn local_series_name<'a>(
        &self,
        member: Member,
        source: Member,
        listed: &ListedSeries,
        volumes: impl Iterator<Item = &'a u32>,
    ) -> Option<String> {
        if source.language == member.language {
            return Some(listed.name.clone());
        }
        let catalogue = &self.catalogues[member.language];
        let mut counts: HashMap<String, usize> = HashMap::new();
        for &volume in volumes {
            let local = self
                .members(volume)
                .into_iter()
                .find(|other| other.language == member.language);
            if let Some(series) = local.and_then(|local| catalogue.series(local.work)) {
                *counts.entry(series.name).or_default() += 1;
            }
        }
        let most = counts.into_iter().max_by(|(one, many), (other, more)| {
            many.cmp(more).then_with(|| other.cmp(one))
        });
        most.map(|(name, _)| name)
    }

    pub fn author_of(&self, number: u32) -> u32 {
        self.author_aliases.get(&number).copied().unwrap_or(number)
    }

    fn person(&self, numbers: &[u32]) -> Person {
        let Some(people) = &self.people else { return Person::default() };
        let records = people.codes().flat_map(|code| {
            numbers.iter().filter_map(move |&number| people.person_of(code, number))
        });
        merged(records)
    }

    /// The bio of `author` on a page in `code`: the stored translation of a bio
    /// `written` in another language, else one the service finished, else as written.
    pub fn bio(
        &self,
        author: u32,
        written: &str,
        code: &str,
        live: &Translated,
    ) -> Description {
        let stored = self.bios.as_ref().and_then(|bios| bios.text_of(code, author));
        let foreign = !native(written, code);
        let finished = live.text("bios", code, author).filter(|_| foreign);
        match stored.or_else(|| finished.map(str::to_string)) {
            Some(text) => Description { text, translated: true },
            None => Description { text: written.to_string(), translated: false },
        }
    }

    /// The machine title, for pages in `code`, of a work another language holds.
    pub fn machine_title(
        &self,
        member: Member,
        code: &str,
        live: &Translated,
    ) -> Option<String> {
        let unified = self.unified_of(member.work);
        let stored =
            self.titles.as_ref().and_then(|titles| titles.text_of(code, unified));
        stored.or_else(|| live.text("titles", code, unified).map(str::to_string))
    }

    fn credited(&self, number: u32) -> Vec<u32> {
        let mut numbers = vec![number];
        numbers.extend(self.author_groups.get(&number).into_iter().flatten());
        numbers
    }

    fn entries<'a>(
        &'a self,
        numbers: &'a [u32],
    ) -> impl Iterator<Item = &'a AuthorEntry> {
        numbers.iter().flat_map(|&credited| {
            let start = self.authors.partition_point(|entry| entry.number < credited);
            let entries = self.authors[start..].iter();
            entries.take_while(move |entry| entry.number == credited)
        })
    }

    pub fn author_languages(&self, number: u32) -> Vec<usize> {
        let numbers = self.credited(self.author_of(number));
        let entries = self.entries(&numbers);
        let mut languages: Vec<usize> =
            entries.map(|entry| entry.language as usize).collect();
        languages.sort_unstable();
        languages.dedup();
        languages
    }

    pub fn author(&self, number: u32, wanted: Option<usize>) -> Option<Author> {
        let number = self.author_of(number);
        let numbers = self.credited(number);
        let mut author = Author {
            number,
            name: String::new(),
            born: 0,
            person: Person::default(),
            works: Vec::new(),
        };
        for entry in self.entries(&numbers) {
            let language = entry.language as usize;
            let catalogue = &self.catalogues[language];
            let record = catalogue.segments[entry.segment as usize].author(entry.slot);
            if author.name.is_empty() || language == wanted.unwrap_or(0) {
                author.name = record.name;
            }
            author.born = author.born.max(record.born);
            let works = catalogue.visible_works(entry.segment as usize, &record.works);
            author.works.extend(works.into_iter().map(|work| Member { language, work }));
        }
        if author.works.is_empty() {
            return None;
        }
        self.by_popularity(&mut author.works);
        let mut seen = HashSet::new();
        author.works.retain(|member| seen.insert(self.unified_of(member.work)));
        for member in &mut author.works {
            *member =
                self.display(self.unified_of(member.work), wanted).unwrap_or(*member);
        }
        if let Some(language) = wanted {
            author.works.sort_by_key(|member| member.language != language);
        }
        author.person = self.person(&numbers);
        Some(author)
    }

    pub fn search(&self, query: &str, depth: usize) -> Vec<Hit> {
        let query = shortened(query);
        search_all(&self.catalogues, |work| self.unified_of(work), query, depth)
    }

    pub fn isbn(&self, key: u32) -> Option<Member> {
        self.catalogues.iter().enumerate().find_map(|(language, catalogue)| {
            let book = catalogue.book_of_isbn(key)?;
            Some(Member { language, work: book.work })
        })
    }

    pub fn popularity(&self, member: Member) -> Option<Popularity> {
        let catalogue = self.catalogues.get(member.language)?;
        let index = catalogue.works().binary_search(&member.work).ok()?;
        let score = f64::from(catalogue.scores()[index]);
        Some(Popularity { score, ..stats_at(&self.stats[member.language], index) })
    }

    pub fn pool(&self, language: usize) -> &[(u32, Vec<u8>)] {
        &self.popular[language]
    }

    pub fn tag_list(&self, language: usize) -> Vec<(String, String, String, u32)> {
        let catalogue = &self.catalogues[language];
        let segments = catalogue.segments.iter();
        let Some(tags) = segments.map(|segment| &segment.tags).max_by_key(|t| t.len())
        else {
            return Vec::new();
        };
        let mut counted: Vec<(String, String, String, u32)> = tags
            .iter()
            .map(|tag| {
                let works = catalogue.segments.iter().map(|s| s.tag_count(tag.id)).sum();
                (tag.slug.clone(), tag.label.clone(), tag.category.clone(), works)
            })
            .filter(|(.., works)| *works > 0)
            .collect();
        counted.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
        counted
    }

    pub fn daily(&self, day: u64, count: usize) -> Vec<Member> {
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        for rank in 0..DAILY_CANDIDATES * 12 {
            for works in &self.popular {
                let Some(&(work, _)) = works.get(rank) else { continue };
                let unified = self.unified_of(work);
                let Some(member) = self.display(unified, None) else { continue };
                let covered =
                    self.book(member).is_some_and(|book| cover_url(&book).is_some());
                if member.language == 0 && covered && seen.insert(unified) {
                    candidates.push(member);
                }
            }
            if candidates.len() >= DAILY_CANDIDATES * count {
                break;
            }
        }
        if candidates.is_empty() {
            return candidates;
        }
        let start = (day as usize * count) % candidates.len();
        candidates
            .iter()
            .cycle()
            .skip(start)
            .take(count.min(candidates.len()))
            .copied()
            .collect()
    }

    pub fn most_read(&self) -> &[(Member, Book)] {
        self.most_read.get_or_init(|| {
            let mut seen = HashSet::new();
            let works = self.popular.first().into_iter().flatten();
            let shown = works.filter_map(|&(work, _)| {
                let unified = self.unified_of(work);
                let member = self.display(unified, None)?;
                let book = self.book(member)?;
                let covered = member.language == 0 && cover_url(&book).is_some();
                (covered && seen.insert(unified)).then_some((member, book))
            });
            shown.collect()
        })
    }

    fn squared_weight(&self, language: usize, tag: u8) -> f64 {
        let weight = self.weights[language].get(tag as usize).copied().unwrap_or(0.0);
        weight * weight
    }

    pub fn similar(&self, member: Member, excluded: &[u32], limit: usize) -> Vec<Member> {
        let Some(book) = self.book(member) else { return Vec::new() };
        let language = member.language;
        let catalogue = &self.catalogues[language];
        let mut own = [0.0; 256];
        for &tag in &book.tags {
            own[tag as usize] = self.squared_weight(language, tag);
        }
        let own_norm = own.iter().sum::<f64>().sqrt();
        let mut scored: Vec<(f64, u32)> = self.popular[language]
            .iter()
            .zip(&self.norms[language])
            .filter(|((work, _), _)| *work != member.work)
            .filter_map(|((work, tags), norm)| {
                let common: f64 = tags.iter().map(|&tag| own[tag as usize]).sum();
                let similarity = common / (own_norm * norm).max(f64::EPSILON);
                let popularity = catalogue.popularity(*work);
                let score =
                    SIMILARITY_SHARE * similarity + (1.0 - SIMILARITY_SHARE) * popularity;
                (similarity >= MIN_SIMILARITY).then_some((score, *work))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut authors: HashSet<u32> = book.authors.iter().map(|a| a.number).collect();
        let mut titles = HashSet::from([book.title.to_lowercase()]);
        let fresh = scored
            .into_iter()
            .filter_map(|(_, work)| catalogue.book(work))
            .filter(|other| {
                let author = other.authors.first().map_or(0, |author| author.number);
                !other.is_companion()
                    && !excluded.contains(&self.unified_of(other.work))
                    && authors.insert(author)
                    && titles.insert(other.title.to_lowercase())
            });
        fresh.take(limit).map(|other| Member { language, work: other.work }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extras(language: &str, translator: &str, identifier: &str) -> Extras {
        Extras {
            descriptions: vec![(language.to_string(), format!("{language} text"))],
            identifiers: vec![identifier.to_string()],
            translators: vec![translator.to_string()],
            original_title: "Harry Potter and the Philosopher's Stone".to_string(),
            editions: vec![Default::default(); 2],
            contributors: vec![("illustrator".to_string(), "Mary GrandPré".to_string())],
            ..Extras::default()
        }
    }

    #[test]
    fn member_without_extras_takes_the_other_members() {
        let merged =
            fill(Extras::default(), extras("fr", "Jean-François Ménard", "pg:1"));
        let merged = fill(merged, extras("es", "Alicia Dellepiane", "pg:1"));
        assert_eq!(merged.original_title, "Harry Potter and the Philosopher's Stone");
        assert_eq!(merged.descriptions.len(), 2);
        assert_eq!(merged.identifiers, ["pg:1"]);
        assert_eq!(merged.contributors.len(), 1);
    }

    #[test]
    fn translators_and_editions_stay_the_members_own() {
        let own = extras("de", "Klaus Fritz", "ol:OL1W");
        let merged = fill(own, extras("fr", "Jean-François Ménard", "ol:OL1W"));
        assert_eq!(merged.descriptions[0], ("de".to_string(), "de text".to_string()));
        assert_eq!(merged.translators, ["Klaus Fritz"]);
        assert_eq!(merged.editions.len(), 2);
    }
}
