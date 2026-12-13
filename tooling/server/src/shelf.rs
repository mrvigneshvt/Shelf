use crate::edits::Changes;
use bookinfo::offline::{
    Library,
    books::{Card, Details, Edition, Person},
    library::{Series, is_open_library},
};
use bookinfo::{Author, Text, Work};
use std::{
    io,
    ops::Deref,
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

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
        match self.changes.is_text_removed(
            "work",
            self.id(edition),
            "summary",
            code,
            text,
        ) {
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
        match self.changes.is_text_removed("author", number, "bio", code, &bio) {
            true => (String::new(), false),
            false => (bio, is_translated),
        }
    }

    /// The name and number of the series a book is in.
    pub fn series_place(&self, edition: &Edition) -> Option<(&str, u32)> {
        let id = self.id(edition);
        let mut edited = self.changes.volumes();
        if let Some(edit) = edited.find(|edit| edit.id == id) {
            return Some((&edit.value, edit.detail.parse().unwrap_or(0)));
        }
        let name = self.books.series_name(edition.series()?);
        (!self.changes.leaves_series(id, name)).then_some((name, edition.position))
    }

    /// The series of the catalogue an edition is in, with the volumes as edited.
    pub fn series_of(&self, edition: &Edition) -> Option<Series<'_>> {
        let mut series = self.library.series_of(edition)?;
        let name = series.name;
        let place = |number: u32| self.series_place(self.books.edition(number));
        let same = |other: &str| other.to_lowercase() == name.to_lowercase();
        series.volumes = series
            .volumes
            .into_iter()
            .filter_map(|(_, number)| {
                let (_, position) = place(number).filter(|(other, _)| same(other))?;
                Some((position, number))
            })
            .collect();
        for edit in self.changes.volumes().filter(|edit| same(&edit.value)) {
            let Some(group) = self.books.group(edit.id) else { continue };
            let number = self.books.shown(group, Some(edition.language));
            if !series.volumes.iter().any(|&(_, known)| known == number) {
                series.volumes.push((edit.detail.parse().unwrap_or(0), number));
            }
        }
        series.volumes.sort_by_key(|&(position, _)| (position == 0, position));
        place(self.books.shown(edition.group, Some(edition.language)))
            .filter(|(other, _)| same(other))?;
        Some(series)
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
        author
    }
}

/// The addresses of the site.
impl Shelf {
    pub fn link(&self, edition: &Edition) -> String {
        format!("/b/{}/{}", self.id(edition), self.books.code(edition.language))
    }

    pub fn cover(&self, edition: &Edition, width: u32) -> Option<String> {
        if let Some(image) = self.edited(edition, "cover") {
            return Some(format!("/i/{image}/{width}.avif"));
        }
        let code = self.books.code(edition.language);
        let has_cover = edition.has_cover();
        has_cover.then(|| format!("/b/{}/{code}/{width}.avif", edition.work))
    }

    pub fn photo(&self, number: u32, width: u32) -> Option<String> {
        if let Some(image) = self.changes.text("author", number, "photo", "") {
            return Some(format!("/i/{image}/{width}.avif"));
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
