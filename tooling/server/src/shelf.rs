use bookinfo::offline::{Library, books::Edition, library::is_open_library};
use std::{
    io,
    ops::Deref,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// Everything the pages and the API are made of, replaced as a whole when a part changes.
#[derive(Clone)]
pub struct Shelf {
    pub library: Library,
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
        Ok(Shelf { library: library.map_err(io::Error::other)?, version: 0 })
    }
}

/// The addresses of the site.
impl Shelf {
    pub fn link(&self, edition: &Edition) -> String {
        format!("/b/{}/{}", self.id(edition), self.books.code(edition.language))
    }

    pub fn cover(&self, edition: &Edition, width: u32) -> Option<String> {
        let code = self.books.code(edition.language);
        let has_cover = edition.has_cover();
        has_cover.then(|| format!("/b/{}/{code}/{width}.avif", edition.work))
    }

    pub fn photo(&self, number: u32, width: u32) -> Option<String> {
        is_open_library(number).then(|| format!("/a/{number}/{width}.avif"))
    }

    pub fn series_label(&self, edition: &Edition) -> Option<String> {
        let name = self.books.series_name(edition.series()?);
        Some(match edition.position {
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
