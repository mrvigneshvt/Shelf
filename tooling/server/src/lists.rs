//! Finds and lists books as edited, for the pages and the API.

use crate::{
    edits::{AUTHOR, Changes, MERGED, NEW, NO_IMAGE, WORK},
    shelf::Shelf,
};
use bookinfo::{
    Book, Error, Options, Result,
    offline::{
        Library,
        books::{COVERED, Edition},
        facts::About,
        isbn::{isbn_key, isbn13},
        search::Query,
        words::{ARTICLES, words},
    },
};
use std::{collections::HashSet, ops::RangeInclusive};

/// How deep lists without a language look into each catalogue.
const MOST_READ: usize = 25_000;
const LAST_YEAR: u16 = COVERED - 1;
const LATEST_YEAR: u16 = 2100;
/// How many years after the catalogued one a researched year can be.
const MAX_CORRECTION: u16 = 30;
const HIDDEN: u16 = u16::MAX;
/// The ids of books that visitors added start here, above those of all libraries.
const ADDED: u32 = 4_000_000_000;

#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    /// The number of an edition of the catalogue.
    Edition(u32),
    /// The number of a book that visitors added.
    Added(u32),
}

pub fn added_id(number: u32) -> u32 {
    ADDED + number
}

pub fn added_number(id: u32) -> Option<u32> {
    id.checked_sub(ADDED)
}

/// The year a book was first published: as edited, as found out, or as catalogued.
/// Research sometimes finds the year of a late reprint instead.
pub fn first_year(changes: &Changes, about: &About, id: u32, catalogued: u16) -> u16 {
    let edited = changes.text(WORK, id, "first_published", "");
    if let Some(year) = edited.and_then(|year| year.parse().ok()) {
        return year;
    }
    let year = about.first("first_published").and_then(|fact| fact.year);
    let latest = match catalogued {
        0 => LATEST_YEAR,
        year => year + MAX_CORRECTION,
    };
    let year = year.and_then(|year| u16::try_from(year).ok());
    year.filter(|year| (1..=latest).contains(year)).unwrap_or(catalogued)
}

/// A title the index of the catalogue does not have.
struct Title {
    words: Vec<String>,
    authors: Vec<String>,
    /// A book of the catalogue as its group, with the language of the title.
    place: Place,
    language: Option<u8>,
}

/// What differs from the catalogue, prepared for lists of all books.
#[derive(Default)]
pub struct Overlay {
    /// Per edition its year with a mark for a cover, or `HIDDEN` if it is a duplicate.
    marks: Vec<u16>,
    titles: Vec<Title>,
    /// The groups of duplicates.
    pub merged: Vec<u32>,
}

impl Overlay {
    pub fn new(library: &Library, changes: &Changes) -> Overlay {
        let books = &library.books;
        let mut marks = vec![0; books.editions().len()];
        for language in 0..books.languages.len() as u8 {
            for (&number, &mark) in
                books.listed(language).iter().zip(books.years(language))
            {
                marks[number as usize] = mark;
            }
        }
        let mut overlay = Overlay { marks, ..Overlay::default() };
        for (id, about) in library.facts.works() {
            if let Some(group) = books.group(id) {
                for &member in books.members(group) {
                    let mark = &mut overlay.marks[member as usize];
                    let year = first_year(changes, about, id, *mark & !COVERED);
                    *mark = *mark & COVERED | year;
                }
                overlay.add_titles(library, group, about);
            }
        }
        for edit in changes.all(WORK) {
            let Some(group) = books.group(edit.id) else { continue };
            let language = books.language(&edit.language);
            match edit.field.as_str() {
                "title" => overlay.add_title(library, group, &edit.value, language),
                MERGED if changes.merged_into(WORK, edit.id).is_some() => {
                    overlay.merged.push(group);
                }
                "cover" => {
                    let member = language.and_then(|code| books.member(group, code));
                    let Some(member) = member else { continue };
                    let mark = &mut overlay.marks[member as usize];
                    let covered = if edit.value == NO_IMAGE { 0 } else { COVERED };
                    *mark = *mark & !COVERED | covered;
                }
                _ => {}
            }
        }
        for &member in overlay.merged.iter().flat_map(|&group| books.members(group)) {
            overlay.marks[member as usize] = HIDDEN;
        }
        for number in changes.new_books() {
            overlay.titles.push(Title {
                words: words(changes.text(NEW, number, "title", "").unwrap_or_default()),
                authors: changes.values(NEW, number, "author").flat_map(words).collect(),
                place: Place::Added(number),
                language: None,
            });
        }
        overlay
    }

    fn add_titles(&mut self, library: &Library, group: u32, about: &About) {
        for fact in about.all("title_translation") {
            let language = library.books.language(&fact.detail);
            self.add_title(library, group, &fact.value, language);
        }
        for title in about.values("original_title") {
            self.add_title(library, group, title, None);
        }
    }

    fn add_title(
        &mut self,
        library: &Library,
        group: u32,
        title: &str,
        language: Option<u8>,
    ) {
        let title = words(title);
        let mut members = library.books.members(group).iter();
        if members.any(|&member| words(library.card(member).1.title) == title) {
            return;
        }
        let (_, card) = library.card(library.books.shown(group, language));
        let authors = library.authors(&card).into_iter();
        self.titles.push(Title {
            words: title,
            authors: authors.flat_map(|(_, name)| words(name)).collect(),
            place: Place::Edition(group),
            language,
        });
    }
}

impl Title {
    /// Whether the title and the authors have all words, the last one maybe unfinished.
    fn has(&self, wanted: &[String]) -> bool {
        let Some((last, others)) = wanted.split_last() else { return false };
        let mut known = self.words.iter().chain(&self.authors);
        known.clone().any(|word| word.starts_with(last.as_str()))
            && others.iter().all(|wanted| known.clone().any(|word| word == wanted))
            && known.next().is_some()
    }

    fn is_whole_in(&self, wanted: &[String]) -> bool {
        let mut own = without_articles(&self.words).peekable();
        own.peek().is_some() && own.all(|word| wanted.contains(word))
    }
}

fn without_articles(words: &[String]) -> impl Iterator<Item = &String> {
    words.iter().filter(|word| !ARTICLES.contains(&word.as_str()))
}

/// The options that narrow a list.
pub struct Filter {
    pub language: Option<u8>,
    author: Option<Author>,
    tag: Option<String>,
    years: RangeInclusive<u16>,
    cover: Option<bool>,
}

struct Author {
    places: Vec<Place>,
    groups: HashSet<u32>,
}

impl Filter {
    fn fits(&self, mark: u16) -> bool {
        mark != HIDDEN
            && self.years.contains(&(mark & !COVERED))
            && self.cover.is_none_or(|wanted| wanted == (mark & COVERED != 0))
    }

    fn accepts_edition(&self, shelf: &Shelf, number: u32) -> bool {
        let edition = shelf.books.edition(number);
        let is_by = |author: &Author| author.groups.contains(&edition.group);
        self.fits(shelf.overlay.marks[number as usize])
            && self.language.is_none_or(|language| language == edition.language)
            && self.author.as_ref().is_none_or(is_by)
            && self.tag.as_ref().is_none_or(|slug| has_tag(shelf, edition, slug))
    }

    pub fn accepts(&self, shelf: &Shelf, place: Place) -> bool {
        let number = match place {
            Place::Edition(number) => return self.accepts_edition(shelf, number),
            Place::Added(number) => number,
        };
        let book = shelf.added_book(number);
        let year = book.year.map_or(0, |year| year as u16);
        let language = self.language.map(|language| shelf.books.code(language));
        self.fits(year | if book.cover { COVERED } else { 0 })
            && language.is_none_or(|code| code == book.language)
            && self.author.as_ref().is_none_or(|author| author.places.contains(&place))
            && self.tag.is_none()
    }
}

fn has_tag(shelf: &Shelf, edition: &Edition, slug: &str) -> bool {
    let language = &shelf.books.languages[usize::from(edition.language)];
    let card = shelf.books.card(edition);
    let mut tags = card.tags.iter().filter_map(|&tag| language.tag(tag));
    tags.any(|tag| tag.slug == slug)
}

fn invalid(message: &str) -> Error {
    let (code, message) = ("invalid_parameter".to_string(), message.to_string());
    Error::Api { status: 400, code, message }
}

impl Shelf {
    pub fn wanted_language(&self, options: &Options) -> Result<Option<u8>> {
        let Some(code) = options.language.filter(|code| !code.is_empty()) else {
            return Ok(None);
        };
        let language = self.books.language(code).map(Some);
        language.ok_or_else(|| invalid("language must be a catalogue code like en or de"))
    }

    pub fn filter(&self, options: &Options) -> Result<Filter> {
        let language = self.wanted_language(options)?;
        let year = |year: u32| year.min(LAST_YEAR.into()) as u16;
        let years = match (options.year_from, options.year_to) {
            (None, None) => 0..=LAST_YEAR,
            (from, to) => year(from.unwrap_or(0).max(1))..=to.map_or(LAST_YEAR, year),
        };
        let author = options.author.map(|id| {
            let index = self.books.author_of_number(id);
            let places = index.map(|index| self.author_places(index, language));
            let places = places.unwrap_or_default();
            let groups = places.iter().filter_map(|&place| self.group_of(place));
            Author { groups: groups.collect(), places }
        });
        let tag = options.tag.filter(|tag| !tag.is_empty()).map(str::to_string);
        Ok(Filter { language, author, tag, years, cover: options.cover })
    }

    fn group_of(&self, place: Place) -> Option<u32> {
        match place {
            Place::Edition(number) => Some(self.books.edition(number).group),
            Place::Added(_) => None,
        }
    }

    /// The books of an author, then those that visitors added.
    pub fn author_places(&self, author: u32, language: Option<u8>) -> Vec<Place> {
        let author = self.merged_author(author);
        let own = self.author_editions(author, language).into_iter().map(Place::Edition);
        let is_by = |name: &str| {
            let index = self.books.author_of_name(name);
            index.map(|index| self.merged_author(index)) == Some(author)
        };
        let added = self.changes.new_books();
        let added =
            added.filter(|&number| self.changes.values(NEW, number, "author").any(is_by));
        own.chain(added.map(Place::Added)).collect()
    }

    /// The best books for a query, at most `limit`, best first.
    pub fn found(&self, query: &str, limit: usize, filter: &Filter) -> Vec<Place> {
        let isbn = isbn_key(query).and_then(|key| self.place_of_isbn(key));
        if let Some(place) = isbn.filter(|&place| filter.accepts(self, place)) {
            return vec![place];
        }
        let wanted = words(query);
        let titles = self.overlay.titles.iter().filter(|title| title.has(&wanted));
        let titled = titles.map(|title| {
            let place = match title.place {
                Place::Edition(group) => {
                    let language = filter.language.or(title.language);
                    Place::Edition(self.books.shown(group, language))
                }
                added => added,
            };
            (title.is_whole_in(&wanted), place)
        });
        let titled = titled.filter(|&(_, place)| filter.accepts(self, place));
        let (whole, partial): (Vec<_>, Vec<_>) =
            titled.partition(|&(is_whole, _)| is_whole);

        let leading: HashSet<u32> =
            whole.iter().filter_map(|&(_, place)| self.group_of(place)).collect();
        let hits = Query::new(&self.books, query).search(limit, |number, edition| {
            filter.accepts_edition(self, number) && !leading.contains(&edition.group)
        });
        let mut found: Vec<Place> =
            hits.iter().map(|hit| Place::Edition(hit.edition)).collect();
        for &(_, place) in &whole {
            let is_behind = |&other: &Place| {
                !self.is_titled(other, &wanted)
                    || self.popularity(other) < self.popularity(place)
            };
            let at = found.iter().position(is_behind).unwrap_or(found.len());
            found.insert(at, place);
        }
        if !partial.is_empty() {
            let at = found.iter().position(|&other| !self.has_words(other, &wanted));
            let at = at.unwrap_or(found.len());
            found.splice(at..at, partial.into_iter().map(|(_, place)| place));
        }
        let mut known = HashSet::new();
        found.retain(|&place| known.insert(self.place_id(place)));
        found.truncate(limit);
        found
    }

    /// Whether the title and the authors of a book have all words of a query.
    fn has_words(&self, place: Place, wanted: &[String]) -> bool {
        let book = self.book(place);
        let authors = book.authors.iter();
        let title = Title {
            words: words(&book.title),
            authors: authors.flat_map(|author| words(&author.name)).collect(),
            place,
            language: None,
        };
        title.has(wanted)
    }

    fn popularity(&self, place: Place) -> f32 {
        match place {
            Place::Edition(number) => self.books.edition(number).popularity,
            Place::Added(_) => 0.0,
        }
    }

    fn is_titled(&self, place: Place, wanted: &[String]) -> bool {
        let title = match place {
            Place::Edition(number) => words(self.card(number).1.title),
            Place::Added(_) => return true,
        };
        without_articles(&title).eq(without_articles(wanted))
    }

    /// The books allowed, most read first. Without a language those among the most read
    /// of each, language by language.
    pub fn browse<'a>(
        &'a self,
        filter: &'a Filter,
    ) -> Box<dyn Iterator<Item = Place> + 'a> {
        if let Some(author) = &filter.author {
            let places = author.places.iter().copied();
            return Box::new(places.filter(|&place| filter.accepts(self, place)));
        }
        if let Some(language) = filter.language {
            return Box::new(
                self.listed(filter, language, usize::MAX).map(Place::Edition),
            );
        }
        let mut seen = HashSet::new();
        let languages = 0..self.books.languages.len() as u8;
        let found =
            languages.flat_map(|language| self.listed(filter, language, MOST_READ));
        let found =
            found.filter(move |&number| seen.insert(self.books.edition(number).group));
        Box::new(found.map(Place::Edition))
    }

    /// The editions allowed among the first `depth` of a language, most read first.
    fn listed<'a>(
        &'a self,
        filter: &'a Filter,
        language: u8,
        depth: usize,
    ) -> Box<dyn Iterator<Item = u32> + 'a> {
        let listed = self.books.listed(language);
        let fits = |number: &u32| filter.fits(self.overlay.marks[*number as usize]);
        let Some(slug) = &filter.tag else {
            return Box::new(listed.iter().copied().take(depth).filter(fits));
        };
        let mut tags = self.books.languages[usize::from(language)].tags.iter();
        let tagged = tags.find(|tag| tag.slug == *slug);
        let tagged = tagged.map_or(&[][..], |tag| self.books.tagged(tag)).iter();
        let places = tagged.map(|&place| place as usize);
        let places = places.take_while(move |&place| place < depth);
        Box::new(places.map(|place| listed[place]).filter(fits))
    }

    /// The book that stands for this one.
    pub fn merged_group(&self, group: u32) -> u32 {
        let into = self.changes.merged_into(WORK, self.books.id(group));
        into.and_then(|id| self.books.group(id)).unwrap_or(group)
    }

    /// The author that stands for this one after edits.
    pub fn merged_author(&self, index: u32) -> u32 {
        let number = self.changes.merged_into(AUTHOR, self.author_number(index));
        number.and_then(|number| self.books.author_of_number(number)).unwrap_or(index)
    }

    pub fn place_id(&self, place: Place) -> u32 {
        match place {
            Place::Edition(number) => self.id(self.books.edition(number)),
            Place::Added(number) => added_id(number),
        }
    }

    /// The book with an id of the API, in a language if it has that.
    pub fn place(&self, id: u32, language: Option<u8>) -> Option<Place> {
        if let Some(number) = added_number(id) {
            let is_known = self.changes.about(NEW, number).next().is_some();
            return is_known.then_some(Place::Added(number));
        }
        let group = self.merged_group(self.books.group(id)?);
        Some(Place::Edition(self.books.shown(group, language)))
    }

    pub fn place_of_isbn(&self, key: u32) -> Option<Place> {
        let isbn = isbn13(key);
        if let Some(id) = self.changes.book_of(&isbn) {
            return self.place(id, None);
        }
        let has_isbn = |&number: &u32| {
            let mut isbns = self.changes.values(NEW, number, "isbn");
            isbns.any(|known| isbn_key(known) == Some(key))
        };
        if let Some(number) = self.changes.new_books().find(has_isbn) {
            return Some(Place::Added(number));
        }
        let number = self.books.isbn(key)?;
        let edition = self.books.edition(number);
        if self.changes.removes_edition(self.id(edition), &isbn) {
            return None;
        }
        let group = self.merged_group(edition.group);
        let is_merged = group != edition.group;
        let shown = || self.books.shown(group, Some(edition.language));
        Some(Place::Edition(if is_merged { shown() } else { number }))
    }

    /// Authors of found books whose name has all words of the query, each once.
    pub fn found_authors(&self, found: &[Place], query: &str) -> Vec<(u32, &str)> {
        let editions = found.iter().filter_map(|&place| match place {
            Place::Edition(number) => Some(number),
            Place::Added(_) => None,
        });
        let named = self.named_authors(&editions.collect::<Vec<_>>(), query);
        let mut authors: Vec<(u32, &str)> = Vec::new();
        for (index, name) in named {
            let index = self.merged_author(index);
            if !authors.iter().any(|&(known, _)| known == index) {
                authors.push((index, name));
            }
        }
        authors
    }

    /// The edition of the first volume of the series with this name.
    pub fn volume_of(&self, name: &str) -> Option<&Edition> {
        let is_volume = |_, edition: &Edition| edition.series().is_some();
        let hits = Query::new(&self.books, name).search(20, is_volume);
        let mut editions = hits.iter().map(|hit| self.books.edition(hit.edition));
        editions.find(|edition| {
            let series = self.series_of(edition);
            series.is_some_and(|series| series.name.to_lowercase() == name.to_lowercase())
        })
    }

    pub fn books_at(&self, places: impl Iterator<Item = Place>) -> Vec<Book> {
        places.map(|place| self.book(place)).collect()
    }
}
