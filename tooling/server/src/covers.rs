use crate::{
    Loaded, Site,
    edits::{NEW, NO_IMAGE},
    lists::added_number,
    not_found, random_number,
};
use axum::{
    body::Bytes,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use bookinfo::offline::{
    books::Books,
    isbn::{isbn10, isbn13},
    library::is_open_library,
};
use image::{
    DynamicImage, GrayImage, ImageReader, Limits, codecs::jpeg::JpegEncoder,
    imageops::FilterType,
};
use ravif::{BitDepth, Encoder, Img};
use reqwest::{Client, redirect};
use rgb::FromSlice;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Cursor},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{
        OnceCell, Semaphore,
        mpsc::{Receiver, Sender, channel},
    },
    task::{JoinSet, spawn_blocking},
    time::{sleep, timeout},
};

const USER_AGENT: &str = "Shelf (https://github.com/tn3w/Shelf)";
const FOUND: &str = "public, max-age=31536000, immutable";
const EDITED: &str = "public, max-age=3600, s-maxage=604800";
const MISSING: &str = "public, max-age=86400, s-maxage=604800";
const DAY: Duration = Duration::from_secs(86_400);
const MISSING_FOR: Duration = DAY.saturating_mul(30);
const UNAVAILABLE_FOR: Duration = Duration::from_secs(900);
const TIMEOUT: Duration = Duration::from_secs(6);
const HEAD_START: Duration = Duration::from_millis(400);
const COVERS_AT_ONCE: usize = 128;
const ENCODERS: usize = 3;
const DECODERS: usize = 4;
const MAX_WAIT: Duration = Duration::from_secs(10);
const MAX_DECODED_BYTES: u64 = 64 << 20;
const MAX_RATIO: u32 = 4;
const MIN_FREE_SHARE: u64 = 10;
const MAX_WAITING_SIZES: usize = 128;
const MAX_REDIRECTS: usize = 5;
const DOWNLOAD_BYTES: std::ops::RangeInclusive<usize> = 1000..=8 << 20;
const HEADER_BYTES: usize = 1800;
const MIN_SIDE: u32 = 60;
const MIN_CONTRAST: f32 = 6.0;
const OTHER_LIBRARIES: u32 = 1_000_000_000;

const DNB: u8 = 1;
const DIGAR: u8 = 2;
const ISBN: u8 = 3;
const BOOKBITES: u8 = 4;
const OPEN_LIBRARY: u8 = 5;

const PLACEHOLDERS: [&str; 9] = [
    "8bf2a9cd37b94da1ed83f086f43a738f1f019deb65cf985e3e0e3c67c1cccfdf",
    "bb49df40d81c350fec267825e160f2c535df58a90e2196e6576095983e5aa36d",
    "a9af512c1e52ed9cafd06b8f212bf13940976703ee3a38573df558e28ce31a21",
    "e3f8c414b288cbdf4e6d1e00eb6d3826157d10a5b5628b9318f726ea490eca12",
    "9a7d8d19a70d6b6011b74850b98f18228e8a97bfb673e0268fa2ab8ce54f1690",
    "b5ef1d4bff2d0f057b6b8239c03c08bfe44206c7f5ae92fe05864f22ad3eb7b9",
    "f84e75694fef8121d7fed94ab7f1a92751e48188e512d66207498f6825fc9408",
    "5acac714aa0a2e0fe540b28d371d10248a0f3e1ddd466a92233be75f3cc7047f",
    "064f59cc5c082ad3c25499d4428076fa0ebb38810015ecacd6135b99573e96c7",
];

type Waiting = Arc<OnceCell<Result<Bytes, Failure>>>;

pub struct Covers {
    directory: PathBuf,
    client: Client,
    running: Mutex<HashMap<PathBuf, Waiting>>,
    places: Semaphore,
    decoders: Arc<Semaphore>,
    encoders: Arc<Semaphore>,
    others: Sender<(PathBuf, DynamicImage)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Book,
    Author,
}

impl Shape {
    fn widths(self) -> &'static [u32] {
        match self {
            Shape::Book => &BOOK_WIDTHS,
            Shape::Author => &[96, 192],
        }
    }

    fn height(self, width: u32) -> u32 {
        if self == Shape::Book { width * 3 / 2 } else { width }
    }

    fn width(self, file: &str) -> Option<u32> {
        let mut widths = self.widths().iter().copied();
        widths.find(|width| file.strip_suffix(".avif") == Some(&width.to_string()))
    }
}

/// Why there is no image: there is none, or its source does not answer right now.
#[derive(Clone, Copy)]
enum Failure {
    Missing,
    Unavailable,
}

/// `/b/{work}/{language}/{width}.avif`, the cover of an edition by its own number.
pub async fn book(
    site: &Site,
    Loaded(shelf): Loaded,
    (id, code, file): (u32, &str, &str),
) -> Response {
    let Some(width) = Shape::Book.width(file) else { return not_found() };
    if let Some(number) = added_number(id) {
        let image = shelf.changes.text(NEW, number, "cover", "").unwrap_or(NO_IMAGE);
        return accepted(site, image, width).await;
    }
    let language = shelf.books.language(code);
    let group = shelf.books.group(id);
    let number = group.zip(language);
    let number = number.and_then(|(group, language)| shelf.books.member(group, language));
    let Some(number) = number else { return missing() };
    if let Some(image) = shelf.edited_cover(shelf.books.edition(number)) {
        return accepted(site, image, width).await;
    }
    let sources = sources(&shelf.books, number);
    site.covers.answer(sources, Shape::Book, width).await
}

/// `/a/{author}/{width}.avif`, the photo Open Library has of an author.
pub async fn author(
    site: &Site,
    Loaded(shelf): Loaded,
    number: u32,
    file: &str,
) -> Response {
    let Some(width) = Shape::Author.width(file) else { return not_found() };
    if let Some(image) = shelf.edited_photo(number) {
        return accepted(site, image, width).await;
    }
    if !is_open_library(number) {
        return not_found();
    }
    let photo =
        format!("https://covers.openlibrary.org/a/olid/OL{number}A-L.jpg?default=false");
    site.covers.answer(vec![vec![photo]], Shape::Author, width).await
}

/// An image from the editor. Another one can take its place, so it is not kept forever.
async fn accepted(site: &Site, image: &str, width: u32) -> Response {
    if image == NO_IMAGE {
        return missing();
    }
    let file = site.directories.data.join(format!("images/{image}.{width}.avif"));
    match tokio::fs::read(file).await {
        Ok(image) => {
            let headers =
                [(header::CONTENT_TYPE, "image/avif"), (header::CACHE_CONTROL, EDITED)];
            (headers, image).into_response()
        }
        Err(_) => missing(),
    }
}

fn missing() -> Response {
    (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, MISSING)]).into_response()
}

/// Where a cover may be, in groups from the most to the least certain.
fn sources(books: &Books, number: u32) -> Vec<Vec<String>> {
    let edition = books.edition(number);
    let (cover, key) = (edition.cover, isbn13(edition.cover));
    let open_library = "https://covers.openlibrary.org/b";
    let catalogue = match edition.cover_source {
        OPEN_LIBRARY => vec![format!("{open_library}/id/{cover}-L.jpg"), archived(cover)],
        DNB => vec![format!("https://portal.dnb.de/opac/mvb/cover?isbn={key}")],
        DIGAR => vec![format!("https://www.digar.ee/arhiiv/nlib-digar:{cover}?thumb=1")],
        ISBN => {
            let own = format!("{open_library}/isbn/{key}-L.jpg?default=false");
            [vec![own], by_isbn(cover)].concat()
        }
        BOOKBITES => {
            vec![format!("https://bookbites-prod-se.covers.bookbites.com/{key}")]
        }
        _ => Vec::new(),
    };
    let isbns = books.details(number).isbns;
    let is_listed = edition.work < OTHER_LIBRARIES;
    let record = format!("https://openlibrary.org/works/OL{}W.json", edition.work);
    let groups = [
        catalogue,
        isbns.into_iter().flat_map(by_isbn).collect(),
        is_listed.then_some(record).into_iter().collect(),
    ];
    groups.into_iter().filter(|group| !group.is_empty()).collect()
}

/// The archive behind Open Library's covers, for when Open Library is slow.
fn archived(id: u32) -> String {
    let path = if id < 8_000_000 {
        let item = format!("olcovers{}", id / 10_000);
        format!("{item}/{item}-L.zip/{id}-L.jpg")
    } else {
        let item = format!("l_covers_{:04}", id / 1_000_000);
        format!("{item}/{item}_{:02}.zip/{id:010}-L.jpg", id / 10_000 % 100)
    };
    format!("https://archive.org/download/{path}")
}

fn by_isbn(key: u32) -> Vec<String> {
    let google = format!(
        "https://books.google.com/books/content?vid=ISBN{}\
         &printsec=frontcover&img=1&zoom=1&fife=w800",
        isbn13(key)
    );
    let amazon = isbn10(key).map(|isbn| {
        format!("https://images-na.ssl-images-amazon.com/images/P/{isbn}.01.L.jpg")
    });
    [Some(google), amazon].into_iter().flatten().collect()
}

impl Covers {
    pub fn new(directory: PathBuf) -> Covers {
        let client = Client::builder()
            .connect_timeout(TIMEOUT)
            .timeout(TIMEOUT)
            .user_agent(USER_AGENT)
            .redirect(redirect::Policy::custom(|attempt| {
                let is_too_long = attempt.previous().len() >= MAX_REDIRECTS;
                match is_too_long || attempt.url().scheme() != "https" {
                    true => attempt.stop(),
                    false => attempt.follow(),
                }
            }))
            .build()
            .expect("HTTP client can be built");
        let (others, waiting) = channel(MAX_WAITING_SIZES);
        let encoders = Arc::new(Semaphore::new(ENCODERS));
        tokio::spawn(encode_in_background(waiting, encoders.clone()));
        Covers {
            directory,
            client,
            running: Mutex::default(),
            places: Semaphore::new(COVERS_AT_ONCE),
            decoders: Arc::new(Semaphore::new(DECODERS)),
            encoders,
            others,
        }
    }

    /// Where the results of a source are kept.
    fn file(&self, source: &str, name: &str) -> PathBuf {
        let key = hex(&Sha256::digest(format!("1\n{source}"))[..12]);
        self.directory.join(&key[..2]).join(format!("{key}.{name}"))
    }

    async fn answer(
        &self,
        sources: Vec<Vec<String>>,
        shape: Shape,
        width: u32,
    ) -> Response {
        match self.image(sources, shape, width).await {
            Ok(image) => {
                let headers = [
                    (header::CONTENT_TYPE, "image/avif"),
                    (header::CACHE_CONTROL, FOUND),
                ];
                (headers, image).into_response()
            }
            Err(Failure::Missing) => missing(),
            Err(Failure::Unavailable) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }

    /// Requests for the same image wait for the first of them.
    async fn image(
        &self,
        sources: Vec<Vec<String>>,
        shape: Shape,
        width: u32,
    ) -> Result<Bytes, Failure> {
        let first = sources.iter().flatten().next().ok_or(Failure::Missing)?;
        let file = self.file(first, &format!("{width}.avif"));
        if let Ok(image) = tokio::fs::read(&file).await {
            return Ok(image.into());
        }
        let waiting = {
            let mut running = self.running.lock().unwrap();
            running.retain(|_, waiting| Arc::strong_count(waiting) > 1);
            running.entry(file).or_default().clone()
        };
        waiting.get_or_init(|| self.create(sources, shape, width)).await.clone()
    }

    async fn create(
        &self,
        sources: Vec<Vec<String>>,
        shape: Shape,
        width: u32,
    ) -> Result<Bytes, Failure> {
        let first = sources.iter().flatten().next().ok_or(Failure::Missing)?.clone();
        let file = |width: u32| self.file(&first, &format!("{width}.avif"));
        let failures = [
            (Failure::Missing, "absent", MISSING_FOR),
            (Failure::Unavailable, "unavailable", UNAVAILABLE_FOR),
        ];
        for (failure, name, lifetime) in failures {
            if is_recent(&self.file(&first, name), lifetime) {
                return Err(failure);
            }
        }

        let place = timeout(MAX_WAIT, self.places.acquire()).await;
        let _place = place.map_err(|_| Failure::Unavailable)?;
        if let Ok(image) = tokio::fs::read(file(width)).await {
            return Ok(image.into());
        }
        let others = shape.widths().iter().copied().filter(|&other| other != width);
        let files = [width].into_iter().chain(others).map(|width| (width, file(width)));
        let image = match self.download(sources, shape).await {
            Ok(image) => self.encoded(image, shape, files.collect()).await,
            Err(failure) => Err(failure),
        };
        let name = match image {
            Ok(_) => return image,
            Err(Failure::Missing) => "absent",
            Err(Failure::Unavailable) => "unavailable",
        };
        let marker = self.file(&first, name);
        let _ = spawn_blocking(move || store(&marker, b"")).await;
        image
    }

    /// The image from the best group that has one. Groups start one after the other.
    async fn download(
        &self,
        sources: Vec<Vec<String>>,
        shape: Shape,
    ) -> Result<DynamicImage, Failure> {
        let mut pending: Vec<usize> = sources.iter().map(Vec::len).collect();
        let mut running = JoinSet::new();
        for (group, addresses) in sources.into_iter().enumerate() {
            for address in addresses {
                let (client, decoders) = (self.client.clone(), self.decoders.clone());
                running.spawn(async move {
                    sleep(HEAD_START * group as u32).await;
                    (group, fetch(&client, &address, shape, decoders).await)
                });
            }
        }
        let mut failure = Failure::Missing;
        let mut best: Option<(usize, DynamicImage)> = None;
        while let Some(Ok((group, found))) = running.join_next().await {
            pending[group] -= 1;
            match found {
                Ok(image) if best.as_ref().is_none_or(|(known, _)| group < *known) => {
                    best = Some((group, image));
                }
                Err(Failure::Unavailable) => failure = Failure::Unavailable,
                _ => {}
            }
            let is_best = |(group, _): &(usize, DynamicImage)| {
                pending[..*group].iter().all(|&count| count == 0)
            };
            if best.as_ref().is_some_and(is_best) {
                break;
            }
        }
        best.map(|(_, image)| image).ok_or(failure)
    }

    /// Encodes the first size for the answer and leaves the others to the background.
    async fn encoded(
        &self,
        image: DynamicImage,
        shape: Shape,
        files: Vec<(u32, PathBuf)>,
    ) -> Result<Bytes, Failure> {
        let permit = self.encoders.clone().acquire_owned().await;
        let others = self.others.clone();
        let encoded = spawn_blocking(move || {
            let _permit = permit;
            let mut sizes = files
                .into_iter()
                .map(|(width, file)| (file, scaled(&image, shape, width)));
            let (file, wanted) = sizes.next()?;
            let encoded = avif(&wanted)?;
            store(&file, &encoded);
            for (file, other) in sizes {
                if (other.width(), other.height()) == (wanted.width(), wanted.height()) {
                    store(&file, &encoded);
                } else {
                    let _ = others.try_send((file, other));
                }
            }
            Some(encoded)
        });
        encoded.await.ok().flatten().map(Bytes::from).ok_or(Failure::Missing)
    }
}

async fn encode_in_background(
    mut waiting: Receiver<(PathBuf, DynamicImage)>,
    encoders: Arc<Semaphore>,
) {
    while let Some((file, image)) = waiting.recv().await {
        let permit = encoders.clone().acquire_owned().await;
        let encoding = spawn_blocking(move || {
            let _permit = permit;
            if !file.exists()
                && let Some(encoded) = avif(&image)
            {
                store(&file, &encoded);
            }
        });
        let _ = encoding.await;
    }
}

async fn fetch(
    client: &Client,
    address: &str,
    shape: Shape,
    decoders: Arc<Semaphore>,
) -> Result<DynamicImage, Failure> {
    let unavailable = |_| Failure::Unavailable;
    let response = client.get(address).send().await.map_err(unavailable)?;
    let status = response.status();
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return Err(Failure::Unavailable);
    }
    let length = response.content_length().unwrap_or(0) as usize;
    if !status.is_success() || length > *DOWNLOAD_BYTES.end() {
        return Err(Failure::Missing);
    }
    if address.ends_with(".json") {
        let record: serde_json::Value = response.json().await.map_err(unavailable)?;
        let covers = record["covers"].as_array().into_iter().flatten();
        let cover = covers.filter_map(|cover| cover.as_u64()).find(|&cover| cover > 0);
        let cover = cover.ok_or(Failure::Missing)?;
        let address = format!("https://covers.openlibrary.org/b/id/{cover}-L.jpg");
        return Box::pin(fetch(client, &address, shape, decoders)).await;
    }
    let bytes = response.bytes().await.map_err(unavailable)?;
    let permit = decoders.acquire_owned().await;
    let image = spawn_blocking(move || {
        let _permit = permit;
        let largest = *shape.widths().last()?;
        Some(scaled(&decode(&bytes)?, shape, largest))
    });
    image.await.ok().flatten().ok_or(Failure::Missing)
}

fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let header = &bytes[..bytes.len().min(HEADER_BYTES)];
    let is_placeholder = [bytes, header]
        .iter()
        .any(|part| PLACEHOLDERS.contains(&hex(&Sha256::digest(part)).as_str()));
    if is_placeholder || !DOWNLOAD_BYTES.contains(&bytes.len()) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.limits(limits);

    let image = without_borders(reader.decode().ok()?);
    let (shorter, longer) =
        (image.width().min(image.height()), image.width().max(image.height()));
    let is_usable = longer <= shorter * MAX_RATIO
        && image.width() >= MIN_SIDE
        && image.height() >= MIN_SIDE
        && contrast(&image.to_luma8()) >= MIN_CONTRAST;
    is_usable.then_some(image)
}

/// Cuts off the empty borders of scans, up to an eighth per side.
fn without_borders(image: DynamicImage) -> DynamicImage {
    let gray = image.to_luma8();
    let (width, height) = gray.dimensions();
    let blank = |limit: u32, length: u32, pixel: &dyn Fn(u32, u32) -> (u32, u32)| {
        let is_blank = |&depth: &u32| {
            let values = (0..length).map(|at| pixel(depth, at));
            let values = values.map(|(x, y)| gray.get_pixel(x, y)[0]);
            let (low, high) = values.fold((u8::MAX, 0), |(low, high), value| {
                (low.min(value), high.max(value))
            });
            high - low <= 20 && (low >= 225 || high <= 30)
        };
        (0..limit).take_while(is_blank).count() as u32
    };
    let top = blank(height / 8, width, &|depth, at| (at, depth));
    let bottom = blank(height / 8, width, &|depth, at| (at, height - 1 - depth));
    let left = blank(width / 8, height, &|depth, at| (depth, at));
    let right = blank(width / 8, height, &|depth, at| (width - 1 - depth, at));
    image.crop_imm(left, top, width - left - right, height - top - bottom)
}

fn contrast(gray: &GrayImage) -> f32 {
    let count = gray.pixels().len() as f32;
    let values = || gray.pixels().map(|pixel| f32::from(pixel[0]));
    let mean = values().sum::<f32>() / count;
    (values().map(|value| (value - mean).powi(2)).sum::<f32>() / count).sqrt()
}

/// The image just large enough to fill its place, never enlarged.
fn scaled(image: &DynamicImage, shape: Shape, width: u32) -> DynamicImage {
    let scale = f64::max(
        f64::from(width) / f64::from(image.width()),
        f64::from(shape.height(width)) / f64::from(image.height()),
    );
    if scale >= 1.0 {
        return image.clone();
    }
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    image.resize_exact(side(image.width()), side(image.height()), FilterType::Lanczos3)
}

fn avif(image: &DynamicImage) -> Option<Vec<u8>> {
    let image = image.to_rgb8();
    let (width, height) = (image.width() as usize, image.height() as usize);
    let encoder = Encoder::new()
        .with_quality(if width <= 200 { 62.0 } else { 56.0 })
        .with_speed(7)
        .with_bit_depth(BitDepth::Eight)
        .with_num_threads(Some(1));
    let pixels = Img::new(image.as_raw().as_rgb(), width, height);
    Some(encoder.encode_rgb(pixels).ok()?.avif_file)
}

const KEPT_WIDTH: u32 = 1280;
pub const BOOK_WIDTHS: [u32; 3] = [160, 320, 640];
pub const PHOTO_WIDTHS: [u32; 3] = [96, 192, 384];

/// An uploaded image as a small JPEG without anything else that was in the file.
pub fn cleaned(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = scaled(&decode(bytes)?, Shape::Book, KEPT_WIDTH).to_rgb8();
    let mut jpeg = Cursor::new(Vec::new());
    let encoder = JpegEncoder::new_with_quality(&mut jpeg, 88);
    image.write_with_encoder(encoder).ok()?;
    Some(jpeg.into_inner())
}

/// Writes `<name>.<width>.avif` in three sizes.
pub fn write_sizes(jpeg: &[u8], is_photo: bool, file: &Path) -> io::Result<()> {
    let image = image::load_from_memory(jpeg).map_err(io::Error::other)?;
    let (shape, widths) = match is_photo {
        true => (Shape::Author, &PHOTO_WIDTHS[..]),
        false => (Shape::Book, Shape::Book.widths()),
    };
    for &width in widths {
        let encoded = avif(&scaled(&image, shape, width));
        let encoded = encoded.ok_or_else(|| io::Error::other("image is not encoded"))?;
        store(&file.with_extension(format!("{width}.avif")), &encoded);
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn store(file: &Path, content: &[u8]) {
    let partial = file.with_extension(format!("{:x}.part", random_number()));
    let directory = file.parent().expect("file in a directory");
    let stored = fs::create_dir_all(directory)
        .and_then(|()| require_free_space(directory))
        .and_then(|()| fs::write(&partial, content))
        .and_then(|()| fs::rename(&partial, file));
    if let Err(error) = stored {
        let _ = fs::remove_file(partial);
        eprintln!("cannot store {}: {error}", file.display());
    }
}

fn require_free_space(directory: &Path) -> io::Result<()> {
    let disk = rustix::fs::statvfs(directory)?;
    if disk.f_bavail < disk.f_blocks / MIN_FREE_SHARE {
        return Err(io::Error::other("the disk is nearly full"));
    }
    Ok(())
}

fn is_recent(file: &Path, lifetime: Duration) -> bool {
    let modified = fs::metadata(file).and_then(|metadata| metadata.modified());
    modified.is_ok_and(|time| time.elapsed().is_ok_and(|age| age < lifetime))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookinfo::offline::isbn::isbn_key;
    use image::{ImageFormat, Rgb, RgbImage};

    fn png(image: &RgbImage) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn gradient(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            Rgb([(x * 7 % 256) as u8, (y * 5 % 256) as u8, (x * y % 256) as u8])
        })
    }

    #[test]
    fn useless_images_are_rejected_and_borders_cut_off() {
        let flat = RgbImage::from_pixel(200, 300, Rgb([120, 130, 140]));
        assert!(decode(&png(&flat)).is_none());
        assert!(decode(&png(&gradient(50, 50))).is_none());
        assert!(decode(b"<html>not an image</html>").is_none());

        let huge = png(&RgbImage::new(5000, 5000));
        assert!(huge.len() > *DOWNLOAD_BYTES.start() && decode(&huge).is_none());
        assert!(decode(&png(&gradient(100, 500))).is_none());

        let mut scan = RgbImage::from_pixel(200, 300, Rgb([255, 255, 255]));
        for (x, y, pixel) in gradient(160, 260).enumerate_pixels() {
            scan.put_pixel(x + 20, y + 20, *pixel);
        }
        let cut = decode(&png(&scan)).unwrap();
        assert_eq!((cut.width(), cut.height()), (160, 260));
    }

    #[test]
    fn uploads_are_encoded_anew_in_three_sizes() {
        let upload = png(&gradient(1500, 2250));
        let jpeg = cleaned(&upload).unwrap();
        let kept = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((kept.width(), kept.height()), (1280, 1920));
        assert!(cleaned(b"GIF89a<script>alert(1)</script>").is_none());

        let directory =
            std::env::temp_dir().join(format!("uploads-{}", std::process::id()));
        write_sizes(&jpeg, false, &directory.join("name")).unwrap();
        write_sizes(&jpeg, true, &directory.join("photo")).unwrap();
        let mut files: Vec<String> = fs::read_dir(&directory)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        fs::remove_dir_all(directory).unwrap();
        files.sort();
        let book = ["name.160.avif", "name.320.avif", "name.640.avif"];
        let photo = ["photo.192.avif", "photo.384.avif", "photo.96.avif"];
        assert_eq!(files, [book, photo].concat());
    }

    #[test]
    fn images_fill_their_place_without_growing() {
        let size = |width, height, shape, wanted| {
            let image = DynamicImage::ImageRgb8(gradient(width, height));
            let scaled = scaled(&image, shape, wanted);
            (scaled.width(), scaled.height())
        };
        assert_eq!(size(1200, 600, Shape::Book, 320), (960, 480));
        assert_eq!(size(400, 1200, Shape::Book, 160), (160, 480));
        assert_eq!(size(80, 120, Shape::Book, 320), (80, 120));
        assert_eq!(size(300, 400, Shape::Author, 96), (96, 128));
    }

    #[test]
    fn sources_have_the_addresses_of_the_app() {
        assert_eq!(
            archived(6_498_519),
            "https://archive.org/download/olcovers649/olcovers649-L.zip/6498519-L.jpg"
        );
        assert!(
            archived(12_345_678).ends_with("_0012/l_covers_0012_34.zip/0012345678-L.jpg")
        );
        let found = by_isbn(isbn_key("9780747532699").unwrap());
        assert!(found[0].contains("vid=ISBN9780747532699&"));
        assert!(found[1].ends_with("/0747532699.01.L.jpg"));
    }

    #[tokio::test]
    async fn images_are_encoded_once_and_failures_remembered() {
        let directory =
            std::env::temp_dir().join(format!("covers-{}", std::process::id()));
        let covers = Covers::new(directory.clone());
        let source = "https://unreachable.invalid/cover.jpg";
        let wanted = || vec![vec![source.to_string()]];
        let failed = covers.image(wanted(), Shape::Book, 160).await;
        assert!(matches!(failed, Err(Failure::Unavailable)));
        assert!(covers.file(source, "unavailable").exists());

        let image = DynamicImage::ImageRgb8(gradient(200, 300));
        let files =
            [160, 96].map(|width| (width, covers.file(source, &format!("{width}.avif"))));
        let encoded = covers.encoded(image, Shape::Book, files.to_vec());
        let encoded = encoded.await.ok().unwrap();
        assert_eq!(&encoded[4..12], b"ftypavif");
        let kept = covers.image(wanted(), Shape::Book, 160).await;
        assert_eq!(kept.ok().unwrap(), encoded);
        for _ in 0..100 {
            if files[1].1.exists() {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        assert_ne!(fs::read(&files[1].1).unwrap(), encoded);
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn requests_for_the_same_image_share_one_result() {
        let directory =
            std::env::temp_dir().join(format!("shared-covers-{}", std::process::id()));
        let covers = Covers::new(directory.clone());
        let sources = || vec![vec!["https://unreachable.invalid/shared.jpg".to_string()]];
        let file = covers.file(&sources()[0][0], "160.avif");
        let running = Waiting::default();
        covers.running.lock().unwrap().insert(file, running.clone());

        let first = running.get_or_init(async || {
            sleep(Duration::from_millis(50)).await;
            Ok(Bytes::from_static(b"shared"))
        });
        let second = covers.image(sources(), Shape::Book, 160);
        let (_, second) = tokio::join!(first, second);
        assert_eq!(second.ok().unwrap(), "shared");

        drop(running);
        let later = covers.image(sources(), Shape::Book, 160).await;
        assert!(matches!(later, Err(Failure::Unavailable)));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn failed_writes_leave_no_partial_file() {
        let directory =
            std::env::temp_dir().join(format!("failed-covers-{}", std::process::id()));
        let file = directory.join("cover.160.avif");
        fs::create_dir_all(file.join("in the way")).unwrap();
        store(&file, b"cover");
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn simultaneous_writers_never_expose_a_partial_file() {
        let directory =
            std::env::temp_dir().join(format!("stored-covers-{}", std::process::id()));
        let file = directory.join("cover.160.avif");
        let content = vec![7; 100_000];
        store(&file, &content);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| (0..200).for_each(|_| store(&file, &content)));
            }
            for _ in 0..2000 {
                assert!(fs::read(&file).unwrap() == content);
            }
        });
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(directory).unwrap();
    }
}
