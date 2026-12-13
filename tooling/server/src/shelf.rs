use crate::edits::{AUTHOR, Changes, EDITION, Edit, NO_IMAGE, SERIES, WORK};
use bookinfo::offline::{
    Library,
    books::{self, Card, Details, Edition, Person},
    languages::english_name,
    library::{Series, is_open_library},
    names::formats,
};
use bookinfo::{Author, Text, Work};
use std::{
    io,
    ops::Deref,
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

/// Lists longer than this are not searched for books they have twice.
const MANY_WORKS: usize = 2000;

/// Everything the pages and the API are made of, replaced as a whole when a part changes.
#[derive(Clone)]
pub struct Shelf {
    pub library: Library,
    pub changes: Arc<Changes>,
    pub version: u64,
}

impl Deref for Shelf {
    type Target = Library;

    fn deref(&self) -> &Library {
        &self.library
    }
}

pub fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.unwrap_or_default().as_secs()
}

impl Shelf {
    /// Reads a catalogue and what `data` has about it, once.
    pub fn open(catalogue: &Path, data: &Path) -> io::Result<Shelf> {
        let library = Library::open(catalogue).and_then(|books| books.with_data(data));
        Ok(Shelf {
            library: library.map_err(io::Error::other)?,
            changes: Arc::default(),
            version: 0,
        })
    }
}

/// The catalogue with what was edited since it was built.
impl Shelf {
    fn edited(&self, edition: &Edition, field: &str) -> Option<&str> {
        let code = self.books.code(edition.language);
        self.changes.text("work", self.id(edition), field, code)
    }

    /// The name of the image that was accepted as cover, or `NO_IMAGE`.
    pub fn edited_cover(&self, edition: &Edition) -> Option<&str> {
        self.edited(edition, "cover")
    }

    pub fn edited_photo(&self, number: u32) -> Option<&str> {
        self.changes.text(AUTHOR, number, "photo", "")
    }

    pub fn card(&self, number: u32) -> (&Edition, Card<'_>) {
        let (edition, card) = self.library.card(number);
        match self.edited(edition, "title") {
            Some(title) => (edition, Card { title, subtitle: "", ..card }),
            None => (edition, card),
        }
    }

    pub fn year(&self, edition: &Edition) -> u16 {
        let edited = self.changes.text("work", self.id(edition), "first_published", "");
        edited.and_then(|year| year.parse().ok()).unwrap_or(edition.year)
    }

    pub fn description<'a>(
        &'a self,
        edition: &Edition,
        details: &'a Details,
    ) -> (&'a str, bool) {
        if let Some(text) = self.edited(edition, "summary") {
            return (text, false);
        }
        let (text, is_translated) = self.library.description(edition, details);
        let code = self.books.code(edition.language);
        match self.changes.removes(WORK, self.id(edition), "summary", code, text) {
            true => ("", false),
            false => (text, is_translated),
        }
    }

    pub fn author_name(&self, index: u32, language: Option<u8>) -> &str {
        let number = self.author_number(index);
        let edited = language.and_then(|language| {
            self.changes.text("author", number, "name", self.books.code(language))
        });
        edited.unwrap_or_else(|| self.books.author_name(index, language))
    }

    /// The bio of an author as shown in a language, and whether a machine translated it.
    pub fn shown_bio(&self, number: u32, person: &Person, code: &str) -> (String, bool) {
        if let Some(bio) = self.changes.text("author", number, "bio", code) {
            return (bio.to_string(), false);
        }
        let (bio, is_translated) = self.library.bio(number, person, code);
        let researched = self.facts.author(number).text_in("bio", code);
        let researched = researched.filter(|_| bio.is_empty() || code != "en");
        let is_translated = is_translated && researched.is_none();
        let bio = researched.unwrap_or(bio).replace("**", "");
        match self.changes.removes(AUTHOR, number, "bio", code, &bio) {
            true => (String::new(), false),
            false => (bio, is_translated),
        }
    }

    /// The name of a series of the catalogue in a language.
    fn series_name(&self, series: u32, language: u8) -> &str {
        let first = self.books.id(self.books.volumes(series)[0][1]);
        let code = self.books.code(language);
        let edited = self.changes.text(SERIES, first, "name", code);
        edited.unwrap_or_else(|| self.books.series_name(series))
    }

    /// The edit that says which series a book is in, for its language or for all.
    fn series_edit(&self, id: u32, code: &str) -> Option<&Edit> {
        let edits = self.changes.about(WORK, id).filter(|edit| edit.field == SERIES);
        let fitting = edits.filter(|edit| [code, ""].contains(&edit.language.as_str()));
        fitting.max_by_key(|edit| !edit.language.is_empty())
    }

    /// The name and number of the series a book is in.
    pub fn series_place(&self, edition: &Edition) -> Option<(&str, u32)> {
        let id = self.id(edition);
        let code = self.books.code(edition.language);
        if let Some(edit) = self.series_edit(id, code) {
            return Some((&edit.value, edit.detail.parse().unwrap_or(0)));
        }
        let series = edition.series()?;
        let name = self.series_name(series, edition.language);
        let is_removed = |name| self.changes.removes(WORK, id, SERIES, code, name);
        let is_gone = is_removed(name) || is_removed(self.books.series_name(series));
        (!is_gone).then_some((name, edition.position))
    }

    /// The series of the catalogue an edition is in, with the volumes as edited.
    pub fn series_of(&self, edition: &Edition) -> Option<Series<'_>> {
        let number = edition.series()?;
        let mut series = self.library.series_of(edition)?;
        let names = [series.name, self.series_name(number, edition.language)]
            .map(str::to_lowercase);
        let is_same = |name: &str| names.contains(&name.to_lowercase());
        let place = |number: u32| {
            let place = self.series_place(self.books.edition(number));
            place.filter(|(name, _)| is_same(name))
        };
        let code = self.books.code(edition.language);
        let edits = self.changes.volumes().filter(|edit| is_same(&edit.value));
        let edits = edits.filter(|edit| [code, ""].contains(&edit.language.as_str()));
        let added = edits.filter_map(|edit| self.books.group(edit.id));
        let added = added.map(|group| self.books.shown(group, Some(edition.language)));
        let mut volumes: Vec<(u32, u32)> = Vec::new();
        let known = series.volumes.iter().map(|&(_, number)| number);
        for number in known.chain(added) {
            let is_merged = self.is_merged(self.books.edition(number));
            let Some((_, position)) = place(number).filter(|_| !is_merged) else {
                continue;
            };
            if !volumes.iter().any(|&(_, known)| known == number) {
                volumes.push((position, number));
            }
        }
        volumes.sort_by_key(|&(position, _)| (position == 0, position));
        place(self.books.shown(edition.group, Some(edition.language)))?;
        series.name = self.series_name(number, edition.language);
        series.volumes = volumes;
        Some(series)
    }

    /// What was written about a series of the catalogue.
    pub fn series_text(&self, edition: &Edition) -> &str {
        let Some(series) = edition.series() else { return "" };
        let first = self.books.id(self.books.volumes(series)[0][1]);
        let code = self.books.code(edition.language);
        self.changes.text(SERIES, first, "summary", code).unwrap_or_default()
    }

    /// Whether an edit says that this book is the same as another one.
    pub fn is_merged(&self, edition: &Edition) -> bool {
        self.changes.merged_into(WORK, self.id(edition)).is_some()
    }

    /// The author that stands for this one after edits.
    fn merged_author(&self, index: u32) -> u32 {
        let number = self.changes.merged_into(AUTHOR, self.author_number(index));
        number.and_then(|number| self.books.author_of_number(number)).unwrap_or(index)
    }

    /// The authors of a book as index, if they have a page, and name.
    pub fn credits(&self, edition: &Edition, card: &Card) -> Vec<(Option<u32>, &str)> {
        let id = self.id(edition);
        let known = self.library.authors(card).into_iter();
        let known = known
            .filter(|(_, name)| !self.changes.removes(WORK, id, AUTHOR, "", name))
            .map(|(index, name)| (Some(self.merged_author(index)), name));
        let edits = self.changes.about(WORK, id).filter(|edit| edit.field == AUTHOR);
        let added = edits.map(|edit| {
            let number = edit.detail.parse().ok();
            let index = number.and_then(|number| self.books.author_of_number(number));
            (index.map(|index| self.merged_author(index)), edit.value.as_str())
        });
        let mut credits: Vec<(Option<u32>, &str)> = Vec::new();
        for (index, name) in known.chain(added) {
            let is_known = |(other, known): &(Option<u32>, &str)| {
                *known == name || index.is_some() && *other == index
            };
            if !credits.iter().any(is_known) {
                credits.push((index, name));
            }
        }
        credits
    }

    pub fn first_author(&self, edition: &Edition, card: &Card) -> &str {
        self.credits(edition, card).first().map_or("", |(_, name)| name)
    }

    /// The books of an author and of those merged into them, as edited.
    pub fn author_editions(&self, author: u32, wanted: Option<u8>) -> Vec<u32> {
        let number = self.author_number(author);
        let duplicates = self.changes.duplicates_of(AUTHOR, number);
        let duplicates =
            duplicates.filter_map(|number| self.books.author_of_number(number));
        let added = self.changes.works_of(number);
        let added = added.filter_map(|id| self.books.group(id));
        let added = added.map(|group| self.books.shown(group, wanted));
        let own = std::iter::once(author).chain(duplicates);
        let own = own.flat_map(|author| self.library.author_editions(author, wanted));
        let mut editions: Vec<u32> = Vec::new();
        let is_own = |number: &u32| {
            let (edition, card) = self.card(*number);
            let has_edits = self.changes.about(WORK, self.id(edition)).next().is_some()
                || self.changes.has_removals();
            let is_credited = || {
                let credits = self.credits(edition, &card);
                credits.iter().any(|(index, _)| *index == Some(author))
            };
            !has_edits || !self.is_merged(edition) && is_credited()
        };
        for number in own.chain(added).filter(is_own) {
            if !editions.contains(&number) || editions.len() > MANY_WORKS {
                editions.push(number);
            }
        }
        editions
    }

    /// The editions a page of a book lists, then those that were added.
    pub fn printings(&self, id: u32, details: &Details) -> Vec<Printing> {
        self.edited_printings(id, details.printings().map(Printing::from).collect())
    }

    /// The editions on the pages of a book in all languages.
    pub fn all_printings(&self, id: u32) -> Vec<Printing> {
        let group = self.books.group(id);
        let members = group.map(|group| self.books.members(group)).unwrap_or_default();
        let mut printings: Vec<Printing> = Vec::new();
        for &member in members {
            let details = self.books.details(member);
            for printing in details.printings().map(Printing::from) {
                if !printings.iter().any(|known| known.isbn == printing.isbn) {
                    printings.push(printing);
                }
            }
        }
        self.edited_printings(id, printings)
    }

    fn edited_printings(&self, id: u32, mut printings: Vec<Printing>) -> Vec<Printing> {
        printings.retain(|known| {
            known.isbn.is_empty() || !self.changes.removes_edition(id, &known.isbn)
        });
        for edit in self.changes.about(EDITION, id) {
            let place = printings.iter().position(|known| known.isbn == edit.edition);
            let place = place.unwrap_or_else(|| {
                printings
                    .push(Printing { isbn: edit.edition.clone(), ..Printing::default() });
                printings.len() - 1
            });
            if let Some(value) = printings[place].field(&edit.field) {
                value.clone_from(&edit.value);
            }
        }
        printings
    }
}

impl From<books::Printing<'_>> for Printing {
    fn from(known: books::Printing) -> Printing {
        Printing {
            isbn: known.isbn.to_string(),
            year: match known.year {
                0 => String::new(),
                year => year.to_string(),
            },
            publisher: known.publisher.to_string(),
            format: formats(known.formats).collect::<Vec<_>>().join(", "),
            language: known.language.to_string(),
            price: known.price.to_string(),
            ..Printing::default()
        }
    }
}

/// An edition of a book, as a page shows it.
#[derive(Default)]
pub struct Printing {
    pub isbn: String,
    pub year: String,
    pub publisher: String,
    pub format: String,
    pub pages: String,
    /// The code of its language.
    pub language: String,
    pub translator: String,
    pub narrator: String,
    pub price: String,
}

impl Printing {
    pub fn language_name(&self) -> &'static str {
        if self.language.is_empty() { "" } else { english_name(&self.language) }
    }

    fn field(&mut self, name: &str) -> Option<&mut String> {
        Some(match name {
            "year" => &mut self.year,
            "publisher" => &mut self.publisher,
            "format" => &mut self.format,
            "pages" => &mut self.pages,
            "language" => &mut self.language,
            "translator" => &mut self.translator,
            "narrator" => &mut self.narrator,
            _ => return None,
        })
    }

    /// The fields that have a value, by their names in edits.
    pub fn fields(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let fields = [
            ("year", &self.year),
            ("publisher", &self.publisher),
            ("format", &self.format),
            ("pages", &self.pages),
            ("language", &self.language),
            ("translator", &self.translator),
            ("narrator", &self.narrator),
        ];
        let fields = fields.into_iter().map(|(name, value)| (name, value.as_str()));
        fields.filter(|(_, value)| !value.is_empty())
    }
}

/// Answers of the API with what was edited. Facts are in them already.
impl Shelf {
    pub fn edited_work(&self, mut work: Work) -> Work {
        let language = work.book.language.clone();
        let edited = |field: &str, language: &str| {
            let text = self.changes.text("work", work.book.id, field, language);
            text.map(str::to_string)
        };
        let (title, summary) = (edited("title", &language), edited("summary", &language));
        let cover = edited("cover", &language);
        let year = edited("first_published", "").and_then(|year| year.parse().ok());
        if let Some(title) = title {
            work.book.title = title;
        }
        if let Some(text) = summary {
            let mut description = Text::default();
            (description.language, description.text) = (language, text);
            work.description = Some(description);
            work.translated = false;
        }
        work.book.year = year.or(work.book.year);
        if let Some(cover) = cover {
            work.book.cover = cover != NO_IMAGE;
        }
        work
    }

    pub fn edited_author(&self, mut author: Author) -> Author {
        let index = self.books.author_of_number(author.id);
        let mut languages = index.into_iter().flat_map(|index| {
            self.books.author_languages(index).map(|language| self.books.code(language))
        });
        let edited = languages.find_map(|language| {
            self.changes.text("author", author.id, "name", language)
        });
        if let Some(name) = edited {
            author.name = name.to_string();
        }
        if let Some(photo) = self.edited_photo(author.id) {
            author.photo = photo != NO_IMAGE;
        }
        author
    }
}

/// The addresses of the site.
impl Shelf {
    pub fn link(&self, edition: &Edition) -> String {
        format!("/b/{}/{}", self.id(edition), self.books.code(edition.language))
    }

    pub fn cover(&self, edition: &Edition, width: u32) -> Option<String> {
        if let Some(image) = self.edited_cover(edition) {
            return (image != NO_IMAGE).then(|| format!("/i/{image}/{width}.avif"));
        }
        let code = self.books.code(edition.language);
        let has_cover = edition.has_cover();
        has_cover.then(|| format!("/b/{}/{code}/{width}.avif", edition.work))
    }

    pub fn photo(&self, number: u32, width: u32) -> Option<String> {
        if let Some(image) = self.edited_photo(number) {
            return (image != NO_IMAGE).then(|| format!("/i/{image}/{width}.avif"));
        }
        is_open_library(number).then(|| format!("/a/{number}/{width}.avif"))
    }

    pub fn series_label(&self, edition: &Edition) -> Option<String> {
        let (name, position) = self.series_place(edition)?;
        Some(match position {
            0 => name.to_string(),
            position => format!("{name} #{position}"),
        })
    }

    /// The page of a series: its first volume that is in a series in this language.
    pub fn series_link(&self, series: u32, language: u8) -> String {
        let volumes = self.books.volumes(series).iter().map(|[_, group]| *group);
        let mut listed = volumes.filter(|&group| {
            let member = self.books.member(group, language);
            member.is_some_and(|member| self.books.edition(member).series().is_some())
        });
        let code = self.books.code(language);
        let link = |group| format!("/series/{}/{code}", self.books.id(group));
        listed.next().map(link).unwrap_or_default()
    }
}
