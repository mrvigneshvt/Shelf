//! The answers of the API, as edited since the catalogue was built.

use crate::{
    edits::{AUTHOR, EDITION, Edit, NEW, WORK},
    lists::{Place, added_id},
    random_number,
    shelf::Shelf,
};
use bookinfo::{
    Author, AuthorHit, AuthorRef, Book, Contributor, Error, LanguageTitle, Options,
    Result, Series, SeriesHit, SeriesPlace, Sort, Suggestion, Text, Volume, Work,
    offline::{
        IsbnMatch, Isbns, Page, Works,
        books::Edition,
        isbn::{isbn_key, isbn13},
        search::Query,
    },
};
use std::{cmp::Reverse, collections::HashSet};

const DEFAULT_LIMIT: u32 = 20;
const DEFAULT_SIMILAR: u32 = 12;
const DEFAULT_NAMES: u32 = 5;
/// How many books a search finds at most, and how many of the most read are sorted.
const MAX_BOOKS: usize = 2500;
const SEARCHED: usize = 50;
const SUGGESTED_BOOKS: usize = 6;
const SUGGESTED_AUTHORS: usize = 2;
const RANDOM_DEPTH: usize = 1000;
const WELL_RATED: u32 = 50;
/// Further books to ask for, as some may be duplicates.
const SPARE: usize = 10;

fn not_found(what: &str) -> Error {
    let (code, message) = ("not_found".to_string(), format!("{what} not found"));
    Error::Api { status: 404, code, message }
}

fn filled(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

fn text(language: &str, text: &str) -> Text {
    let mut found = Text::default();
    (found.language, found.text) = (language.to_string(), text.to_string());
    found
}

/// The books before the wanted ones, and how many are wanted.
fn paging(options: &Options) -> (usize, usize) {
    let limit = options.limit.unwrap_or(DEFAULT_LIMIT) as usize;
    let before = (options.page.unwrap_or(1).max(1) as usize - 1) * limit;
    (options.cursor.map_or(before, |cursor| cursor as usize), limit)
}

fn sort(books: &mut [Book], sort: Option<Sort>) {
    let rating = |book: &Book| {
        let stats = book.stats.as_ref().filter(|stats| stats.ratings >= WELL_RATED)?;
        Some((stats.rating? * 100.0) as u32)
    };
    match sort {
        None | Some(Sort::Popular) => {}
        Some(Sort::Year) => books.sort_by_key(|book| book.year.unwrap_or(i32::MAX)),
        Some(Sort::Newest) => books.sort_by_key(|book| Reverse(book.year)),
        Some(Sort::Rating) => books.sort_by_key(|book| Reverse(rating(book))),
        Some(Sort::Title) => books.sort_by_cached_key(|book| book.title.to_lowercase()),
    }
}

/// The answers for lists of books.
impl Shelf {
    fn page(&self, places: impl Iterator<Item = Place>, options: &Options) -> Page {
        let (skipped, limit) = paging(options);
        let mut places = places.skip(skipped);
        let mut page = Page::default();
        page.results = self.books_at(places.by_ref().take(limit));
        page.more = places.next().is_some();
        page.next = page.more.then_some((skipped + limit) as u32);
        page
    }

    /// A list in the wanted order, with its length.
    fn sorted_page(&self, places: &[Place], options: &Options) -> Page {
        let is_sorted = !matches!(options.sort, None | Some(Sort::Popular));
        let mut page = self.page(places.iter().copied(), options);
        if is_sorted {
            let (skipped, limit) = paging(options);
            let mut books = self.books_at(places.iter().copied());
            sort(&mut books, options.sort);
            page.results = books.into_iter().skip(skipped).take(limit).collect();
        }
        page.total = Some(places.len());
        page
    }

    pub fn search(&self, query: &str, options: Options) -> Result<Page> {
        let filter = self.filter(&options)?;
        let query = query.trim();
        if query.is_empty() {
            return Ok(self.page(self.browse(&filter), &options));
        }
        let (skipped, limit) = paging(&options);
        let wanted = (skipped + limit + 1).min(MAX_BOOKS);
        Ok(self.page(self.found(query, wanted, &filter).into_iter(), &options))
    }

    pub fn suggest(&self, query: &str, options: Options) -> Result<Vec<Suggestion>> {
        let filter =
            self.filter(&Options { language: options.language, ..Options::default() })?;
        let query = query.trim_start();
        let found = self.found(query, SUGGESTED_BOOKS, &filter);
        let authors = self.found_authors(&found, query).into_iter();
        let authors = authors.take(SUGGESTED_AUTHORS).map(|(index, name)| {
            let mut author = Suggestion::default();
            author.kind = AUTHOR.to_string();
            author.id = self.author_number(index);
            author.label = name.to_string();
            author
        });
        let books = self.books_at(found.iter().copied()).into_iter().map(|book| {
            let mut work = Suggestion::default();
            work.kind = WORK.to_string();
            (work.id, work.label, work.year) = (book.id, book.title, book.year);
            work.language = Some(book.language);
            work.author = book.authors.into_iter().next().map(|author| author.name);
            work
        });
        Ok(authors.chain(books).collect())
    }

    pub fn works(&self, ids: &[u32], options: Options) -> Result<Works> {
        let language = self.wanted_language(&options)?;
        let mut works = Works::default();
        for &id in ids {
            match self.place(id, language) {
                Some(place) => works.results.push(self.book(place)),
                None => works.missing.push(id),
            }
        }
        Ok(works)
    }

    /// The book with an id, only in the wanted language.
    fn chosen(&self, id: u32, options: &Options) -> Result<Place> {
        let language = self.wanted_language(options)?;
        let place = self.place(id, language);
        let code = language.map(|language| self.books.code(language));
        let is_wanted =
            |place: &Place| code.is_none_or(|code| self.book(*place).language == code);
        place.filter(is_wanted).ok_or_else(|| not_found("Work"))
    }

    pub fn similar(&self, id: u32, options: Options) -> Result<Vec<Book>> {
        let limit = options.limit.unwrap_or(DEFAULT_SIMILAR) as usize;
        let Place::Edition(number) = self.chosen(id, &options)? else {
            return Ok(Vec::new());
        };
        let own = self.books.edition(number).group;
        let excluded = [&[own], self.overlay.merged.as_slice()].concat();
        let similar = self.similar_editions(number, &excluded, limit).into_iter();
        Ok(self.books_at(similar.map(Place::Edition)))
    }

    pub fn recommend(&self, ids: &[u32], options: Options) -> Result<Vec<Book>> {
        let limit = options.limit.unwrap_or(DEFAULT_SIMILAR) as usize;
        let language = self.wanted_language(&options)?;
        let seeds = ids.iter().filter_map(|&id| match self.place(id, language)? {
            Place::Edition(number) => Some(number),
            Place::Added(_) => None,
        });
        let seeds: Vec<u32> = seeds.collect();
        let found =
            self.recommended_editions(&seeds, language, limit + SPARE).into_iter();
        let found = found.filter(|&number| !self.is_merged(self.books.edition(number)));
        Ok(self.books_at(found.take(limit).map(Place::Edition)))
    }

    pub fn random(&self, options: Options) -> Result<Book> {
        let filter = self.filter(&options)?;
        let languages = match filter.language {
            Some(language) => language..language + 1,
            None => 0..self.books.languages.len() as u8,
        };
        let popular = languages.flat_map(|language| {
            self.books.listed(language).iter().copied().take(RANDOM_DEPTH)
        });
        let mut popular: Vec<Place> = popular.map(Place::Edition).collect();
        while !popular.is_empty() {
            let chosen = random_number() % popular.len() as u64;
            let place = popular.swap_remove(chosen as usize);
            if filter.accepts(self, place) {
                return Ok(self.book(place));
            }
        }
        let first = self.browse(&filter).next();
        first.map(|place| self.book(place)).ok_or_else(|| not_found("Matching work"))
    }

    pub fn isbn(&self, isbn: &str) -> Result<Book> {
        let mut found = self.isbns(&[isbn]);
        if !found.invalid.is_empty() {
            return self.library.isbn(isbn);
        }
        found.results.pop().map(|found| found.book).ok_or_else(|| not_found("ISBN"))
    }

    pub fn isbns(&self, isbns: &[&str]) -> Isbns {
        let mut found = Isbns::default();
        for &isbn in isbns {
            let Some(key) = isbn_key(isbn) else {
                found.invalid.push(isbn.to_string());
                continue;
            };
            let Some(place) = self.place_of_isbn(key) else {
                found.missing.push(isbn.to_string());
                continue;
            };
            let mut known = IsbnMatch::default();
            (known.isbn, known.book) = (isbn13(key), self.book(place));
            found.results.push(known);
        }
        found
    }

    pub fn catalogue(&self, language: &str, options: Options) -> Result<Page> {
        let options = Options { language: Some(language), ..options };
        let filter = self.filter(&options)?;
        if matches!(options.sort, None | Some(Sort::Popular)) {
            let mut page = self.page(self.browse(&filter), &options);
            page.total = Some(self.browse(&filter).count());
            return Ok(page);
        }
        let most_read: Vec<Place> = self.browse(&filter).take(MAX_BOOKS).collect();
        let mut page = self.sorted_page(&most_read, &options);
        page.total = Some(self.browse(&filter).count());
        Ok(page)
    }
}

/// The answers about authors and series.
impl Shelf {
    fn author_index(&self, id: u32) -> Result<u32> {
        let index = self.books.author_of_number(id);
        let index = index.map(|index| self.merged_author(index));
        index.ok_or_else(|| not_found("Author"))
    }

    pub fn search_authors(
        &self,
        query: &str,
        options: Options,
    ) -> Result<Vec<AuthorHit>> {
        let limit = options.limit.unwrap_or(DEFAULT_NAMES) as usize;
        let query = query.trim();
        let found = self.found(query, SEARCHED, &self.filter(&Options::default())?);
        let authors = self.found_authors(&found, query).into_iter().take(limit);
        let authors = authors.map(|(index, _)| {
            let number = self.author_number(index);
            let mut author = AuthorHit::default();
            author.id = number;
            author.name = self.edited_name(index, None);
            author.works = self.author_places(index, None).len() as u32;
            author.born = i32::try_from(self.books.author(index).born).ok();
            author.born = author.born.filter(|&year| year > 0);
            author.photo = self.photo(number, 0).is_some();
            author
        });
        Ok(authors.collect())
    }

    fn edited_name(&self, index: u32, language: Option<u8>) -> String {
        let edited = self.books.author_languages(index).find_map(|language| {
            let code = self.books.code(language);
            self.changes.text(AUTHOR, self.author_number(index), "name", code)
        });
        let own = || self.author_name(index, language);
        match language {
            None => edited.unwrap_or_else(own).to_string(),
            Some(_) => own().to_string(),
        }
    }

    pub fn author(&self, id: u32, options: Options) -> Result<Author> {
        let language = self.wanted_language(&options)?;
        let index = self.author_index(id)?;
        let number = self.author_number(index);
        let code = language.map_or("en", |language| self.books.code(language));
        let mut author = self.library.author(number, options)?;
        let (bio, translated) = self.shown_bio(number, &self.books.person(index), code);
        (author.bio, author.translated) = (filled(&bio), translated);
        author.name = self.edited_name(index, language);
        author.photo = self.photo(number, 0).is_some();
        author.work_count = self.author_places(index, language).len() as u32;
        let year = |field: &str| {
            let date = self.changes.text(AUTHOR, number, field, "")?;
            date.split('-').next()?.parse::<i32>().ok()
        };
        author.born = year("born").or(author.born);
        author.died = year("died").or(author.died);
        Ok(author)
    }

    pub fn author_works(&self, id: u32, options: Options) -> Result<Page> {
        let index = self.author_index(id)?;
        let filter = self.filter(&options)?;
        let mut places = self.author_places(index, filter.language);
        places.retain(|&place| filter.accepts(self, place));
        Ok(self.sorted_page(&places, &options))
    }

    pub fn search_series(&self, query: &str, options: Options) -> Result<Vec<SeriesHit>> {
        let limit = options.limit.unwrap_or(DEFAULT_NAMES) as usize;
        let language = self.wanted_language(&options)?;
        let hits =
            Query::new(&self.books, query.trim()).search(SEARCHED, |_, edition| {
                edition.series().is_some()
                    && language.is_none_or(|wanted| edition.language == wanted)
            });
        let mut seen = HashSet::new();
        let found = hits.iter().filter_map(|hit| {
            let edition = self.books.edition(hit.edition);
            let series = self.series_of(edition)?;
            let mut found = SeriesHit::default();
            (found.id, found.name) = (series.id, series.name.to_string());
            found.language = self.books.code(edition.language).to_string();
            found.volumes = series.volumes.len() as u32;
            seen.insert(series.id).then_some(found)
        });
        Ok(found.take(limit).collect())
    }

    pub fn series(&self, id: u32, options: Options) -> Result<Series> {
        let language = self.wanted_language(&options)?;
        let group = self.books.group(id).ok_or_else(|| not_found("Series"))?;
        let preferred = language.and_then(|language| self.books.member(group, language));
        let members =
            preferred.into_iter().chain(self.books.members(group).iter().copied());
        let mut editions = members.map(|number| self.books.edition(number));
        let found = editions.find_map(|edition| {
            let series = self.series_of(edition)?;
            (!series.volumes.is_empty()).then_some(series)
        });
        let found = found.ok_or_else(|| not_found("Series"))?;
        let first = self.books.edition(found.volumes[0].1);
        let volumes = found.volumes.iter().map(|&(position, number)| {
            let mut volume = Volume::default();
            (volume.position, volume.book) =
                (position, self.book(Place::Edition(number)));
            volume
        });
        let mut series = Series::default();
        (series.id, series.name) = (found.id, found.name.to_string());
        series.language = self.books.code(first.language).to_string();
        series.works = volumes.collect();
        Ok(series)
    }
}

/// The answers about one book.
impl Shelf {
    pub fn book(&self, place: Place) -> Book {
        let number = match place {
            Place::Edition(number) => number,
            Place::Added(number) => return self.added_book(number),
        };
        let (edition, card) = self.card(number);
        let mut book = self.library.book(number);
        book.title = card.title.to_string();
        book.subtitle = filled(card.subtitle);
        let credits = self.credits(edition, &card).into_iter();
        book.authors =
            credits.map(|(index, name)| self.author_ref(index, name)).collect();
        book.year = Some(self.year(edition).into()).filter(|&year| year > 0);
        book.cover = self.cover(edition, 0).is_some();
        book
    }

    /// Authors without a page have no number.
    fn author_ref(&self, index: Option<u32>, name: &str) -> AuthorRef {
        let mut author = AuthorRef::default();
        author.id = index.map(|index| self.author_number(index)).unwrap_or_default();
        author.name = name.to_string();
        author
    }

    pub fn added_book(&self, number: u32) -> Book {
        let first = |field: &str| self.changes.text(NEW, number, field, "");
        let owned = |field: &str| first(field).unwrap_or_default().to_string();
        let authors = self.changes.values(NEW, number, "author").map(|name| {
            let index = self.books.author_of_name(name);
            self.author_ref(index.map(|index| self.merged_author(index)), name)
        });
        let mut book = Book::default();
        book.id = added_id(number);
        (book.title, book.language) = (owned("title"), owned("language"));
        book.authors = authors.collect();
        book.year = first("first_published").and_then(|year| year.parse().ok());
        book.cover = first("cover").is_some();
        book
    }

    pub fn work(&self, id: u32, options: Options) -> Result<Work> {
        let number = match self.chosen(id, &options)? {
            Place::Edition(number) => number,
            Place::Added(number) => return Ok(self.added_work(number)),
        };
        let edition = self.books.edition(number);
        let code = self.books.code(edition.language);
        let id = self.id(edition);
        let options = Options { language: Some(code), ..Options::default() };
        let mut work = self.library.work(id, options)?;

        work.book = self.book(Place::Edition(number));
        for (known, &member) in
            work.languages.iter_mut().zip(self.books.members(edition.group))
        {
            known.title = self.card(member).1.title.to_string();
        }
        let details = self.details(number).0;
        let (description, translated) = self.description(edition, &details);
        work.description = filled(description).map(|shown| text(code, &shown));
        work.translated = translated;
        self.edit_descriptions(id, &mut work.descriptions);
        if let Some(title) = self.changes.text(WORK, id, "original_title", "") {
            work.original_title = Some(title.to_string());
        }
        work.series = self.series_answer(edition);
        self.edit_credits(id, &mut work);
        self.edit_editions(id, &mut work);
        Ok(work)
    }

    fn edit_descriptions(&self, id: u32, descriptions: &mut Vec<Text>) {
        descriptions.retain(|known| {
            !self.changes.removes(WORK, id, "summary", &known.language, &known.text)
        });
        let edits = self.changes.about(WORK, id).filter(|edit| edit.field == "summary");
        for edit in edits {
            descriptions.retain(|known| known.language != edit.language);
            descriptions.push(text(&edit.language, &edit.value));
        }
    }

    fn edit_credits(&self, id: u32, work: &mut Work) {
        let is_left =
            |field: &str, name: &str| !self.changes.removes(WORK, id, field, "", name);
        work.translators.retain(|name| is_left("translator", name));
        work.contributors.retain(|known| {
            let role = known.role.as_str();
            let is_field = ["translator", "illustrator"].contains(&role);
            is_left(if is_field { role } else { "contributor" }, &known.name)
        });
        let edits =
            self.changes.about(WORK, id).filter(|edit| edit.field == "contributor");
        work.contributors.extend(edits.map(|edit| {
            let mut added = Contributor::default();
            (added.role, added.name) = (edit.detail.clone(), edit.value.clone());
            added
        }));
    }

    fn edit_editions(&self, id: u32, work: &mut Work) {
        let is_left = |isbn: &str| !self.changes.removes_edition(id, isbn);
        work.editions.retain(|known| known.isbn.as_deref().is_none_or(is_left));
        work.isbns.retain(|isbn| is_left(isbn));
        for edit in self.changes.about(EDITION, id) {
            let isbn = Some(&edit.edition);
            let known =
                work.editions.iter().position(|known| known.isbn.as_ref() == isbn);
            let at = known.unwrap_or_else(|| {
                let mut added = bookinfo::Edition::default();
                added.isbn = isbn.cloned();
                work.editions.push(added);
                work.editions.len() - 1
            });
            edit_edition(&mut work.editions[at], edit);
            if !work.isbns.contains(&edit.edition) {
                work.isbns.push(edit.edition.clone());
            }
        }
    }

    /// The place of a book in a series, if that has a number.
    fn series_answer(&self, edition: &Edition) -> Option<SeriesPlace> {
        let (name, position) = self.series_place(edition)?;
        let own = self.series_of(edition).filter(|series| series.name == name);
        let series = own.or_else(|| self.series_of(self.volume_of(name)?))?;
        let ids = series.volumes.iter().map(|&(_, number)| self.books.edition(number));
        let ids: Vec<u32> = ids.map(|volume| self.id(volume)).collect();
        let at = ids.iter().position(|&id| id == self.id(edition));
        let mut place = SeriesPlace::default();
        (place.id, place.name, place.position) = (series.id, name.to_string(), position);
        place.previous = at.and_then(|at| ids.get(at.checked_sub(1)?).copied());
        place.next = at.and_then(|at| ids.get(at + 1).copied());
        Some(place)
    }

    fn added_work(&self, number: u32) -> Work {
        let first = |field: &str| self.changes.text(NEW, number, field, "");
        let owned = |field: &str| first(field).map(str::to_string);
        let all = |field: &str| {
            let values = self.changes.values(NEW, number, field);
            values.map(str::to_string).collect::<Vec<_>>()
        };
        let mut work = Work::default();
        work.book = self.added_book(number);
        let mut title = LanguageTitle::default();
        (title.language, title.title) =
            (work.book.language.clone(), work.book.title.clone());
        work.languages.push(title);
        work.description = first("summary").map(|shown| text(&work.book.language, shown));
        work.descriptions = work.description.iter().cloned().collect();
        work.original_title = owned("original_title");
        work.translators = all("translator");
        work.pages = first("page_count").and_then(|pages| pages.parse().ok());
        work.isbns =
            all("isbn").iter().filter_map(|isbn| isbn_key(isbn)).map(isbn13).collect();
        let mut edition = bookinfo::Edition::default();
        edition.isbn = work.isbns.first().cloned();
        edition.publisher = owned("publisher");
        edition.language = Some(work.book.language.clone());
        work.editions.push(edition);
        work
    }
}

fn edit_edition(edition: &mut bookinfo::Edition, edit: &Edit) {
    let value = || Some(edit.value.clone());
    match edit.field.as_str() {
        "year" => edition.year = edit.value.parse().ok(),
        "publisher" => edition.publisher = value(),
        "language" => edition.language = value(),
        "format" => edition.formats = vec![edit.value.to_lowercase()],
        _ => {}
    }
}
