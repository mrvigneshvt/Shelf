# Shelf server

The whole of `shlf.bid`, behind Cloudflare: the home page with the app download, book,
author and series pages, the JSON API and AVIF covers. The app loads covers from it when
"Fast covers" is on (Android 12+). API docs: Swagger UI at `/docs`, spec at
`/openapi.json` (`openapi.json`).

| Part | Holds |
| --- | --- |
| `src/main.rs` | State, router, image routes, refresh loop, listener |
| `src/library.rs` | Loaded release: unified works, author index, similar books |
| `src/release.rs` | Mirrors the newest `catalogue-*` release's website database into `SHELF_DATA` |
| `src/lab.rs` | Research export: work and author facts merged into pages and API |
| `src/pages.rs`, `templates/` | HTML pages (askama), home page FAQ |
| `static/`, `build.rs` | CSS, scripts, fonts, images; minified, hashed and served from `/s/`. `swagger_*` is [Swagger UI](https://github.com/swagger-api/swagger-ui) 5.17.14 (Apache-2.0), unchanged |
| `src/v1.rs`, `src/v1/` | JSON API; every answer is tested against `openapi.json` |
| `src/http.rs` | Canonical URLs, cache and security headers, ETag, assets |
| `src/images.rs` | Cover fetch, trim, AVIF encode, disk cache |
| `src/gate.rs` | Retired `/api/pow`, answered for old apps |
| `src/docs.rs` | `/docs` (Swagger UI) and `/openapi.json` |
| `../builder` | Website database (`src/web.rs`), readers (segments, ranks, `works.bin`, sidecars), unified search |

## Data

The site reads one file, the website database `books.bin`, memory-mapped. `builder web
<release dir> books.bin` writes it and `books.json` from a finished release directory, in
the same run that builds the app files; the app files stay as they are.

With `SHELF_WEB=/path/to/books.bin` the server reads that file and reads it again when
its modification time changes (checked every minute); `builder web` replaces it in one
rename. A file that does not open keeps the loaded one.

Without `SHELF_WEB`, every 30 min: newest release with `books.json` → its `parts` joined
into `SHELF_DATA/next/books.bin`, checked against its `sha256` → loaded → atomic swap →
`SHELF_DATA/catalogue`. A broken download keeps the old data. Before the first load
everything but `/health` answers 503.

Older releases without `books.json` still load from their `manifest.json` files (segments,
ranks, `works.bin`, `extras.bin`, `people.bin`); the indexes below are then derived at
load. The sidecars are optional: without them works stand alone and pages drop extras.

### `books.bin`

Little endian: `SHWB`, u32 version (2), u32 section count, per section a 24 byte NUL
padded name, u64 offset, u64 length; then the sections. A reader rejects other versions;
a new section needs no new version, a changed one does.

| Section | Holds |
| --- | --- |
| `meta` | `key=value` lines: `format`, `month` (release label), `languages` (codes in catalogue order), `digest` (SHA-256 over the other sections, part of every ETag) |
| `works` | `works.bin` (`SHWK`): unified works, old ids, author aliases |
| `extras` | `extras.bin` (`SHEX`), a section per language |
| `people` | `SHPE` file with one section `all`: each author's records of all catalogues and alias numbers merged under the author's own number |
| `bios` | `SHBI` file, a section per language: machine translated bio by author number |
| `titles` | `SHBI` file, a section per language: machine translated title by unified work number |
| `authors` | Every author record of every segment, by author number, then language: u32 author number, u32 language index << 16 \| segment index, u32 slot |
| `xx.0`, `xx.1`, … | Language `xx`: the segments (`SHLF`) of its current chains in reading order |
| `xx.ranks` | Its ranks segment |
| `xx.works`, `xx.scores` | u32 ids of its visible works, ascending, and their f32 rank scores |
| `xx.stats` | Per visible work, in `xx.works` order, 10 bytes: u32 readers, u32 ratings, u8 rating × 20, u8 editions |
| `xx.visible` | One byte per work of every segment in order: 1 when that segment shows it |
| `xx.isbns` | u32 work, u32 ISBN key, by work, at most three per work (cover lookups) |
| `xx.popular` | The 2,500 most read works, most read first: varint work, varint tag count, tag bytes |
| `xx.weights` | f64 weight per tag id (similar books) |

Same input, same bytes. `books.json`: `format`, `release`, `size`, `sha256` of the whole
file and `parts`, the release asset names to join in order: `["books.bin"]`, or
`books.bin.0`, `books.bin.1`, … of at most 1.9 GB each when the file is larger (GitHub
caps an asset at 2 GB).

Author bios come from Open Library author records, most of them English. The
translations stage of `builder run` writes `bios-<language>.jsonl` for
`tooling/translate.py`: per catalogue the authors it credits whose bio is written in
another language, most read first, without those `bios-<language>.bin` already holds. Bios whose language cannot be told are left as they
are. `builder web` stores a translation only for such a bio and only when it reads as the
catalogue's language. `/a/{author}/{language}` and `/api/v1/authors/{id}?language=` show
it in place of the bio, marked "Translated biography." and `"translated": true`.

Titles: the same stage writes `titles-<language>.jsonl`, at most 5,000 per language, most
read first: works on the pages of authors a catalogue credits that it holds no edition of,
with no Wikidata label in its language. Author pages show a work another catalogue holds
under its Wikidata label, else a translated title from the lab, else the machine title,
with the original as subtitle and "translated title" in the detail line. Machine titles
are display only: never searched, linked or used to match works.

Translation service: `translate.py --inbox` keeps translating the request files the build
and the server drop into its inboxes and writes `translations-`, `bios-` and
`titles-<language>.bin` as it goes. The server reads that directory
(`SHELF_TRANSLATIONS`) at start and whenever a file changes (checked every minute), so
finished descriptions, bios and titles show before the next catalogue; their state is
part of every ETag. With `SHELF_TRANSLATE_QUEUE` it also writes the lab's summaries and
bios there as `requests-` and `bios-<language>.jsonl` (group readable): into every
language a page has that has neither a text of its own nor a translation yet, rewritten
whenever the catalogue, the lab export or the finished translations change.

Research export: `SHELF_LAB` (JSON lines, one fact per line: `kind`, `id`, `field`, `value`,
`detail`, `year`, `language`, `confirmed`, `sources`), read at start and again when its
modification time changes (checked every minute). Junk lines, unknown fields and non-http(s)
sources are skipped; at most 10 facts per field and 500 per work or author. Missing file:
pages and API show the catalogue only. Facts merge into the existing sections, never as a
block of their own: tags join the tag list, key details (series, first publication,
original language, setting, characters, awards) show under the description, translators,
illustrators and other-language titles join "Other languages and details", descriptions
and bios fill missing languages, author facts go into the header with pseudonyms in the
alias line, and `link` facts join the external links. JSON-LD and `/api/v1/works/{id}`,
`/api/v1/authors/{id}` carry the same merged fields. The export's hash is part of every
ETag.

Ids: works are unified ids (`works.bin`); `/b/{work}` shows one member,
`/b/{work}/{language}` a chosen one. Old ids and aliases answer 301. Authors are segment
author numbers; alias numbers (`works.bin` v2: twin Open Library records, library ids) 301
to one, whose page joins all their books.

One indexed URL per page: `/a/{author}` and `/series/{id}` 301 to their language URL
(authors: their first catalogue language; Google chose the bare URLs over the canonical);
`/b/{work}` names it as canonical. A language the
work, author or series lacks answers 301 to one it has, a page number past the end 301
to the first page; only unknown ids answer 404. Series are the unified id of their first
volume, languages two-letter codes.

Language order: a work shows its member in the first catalogue of `LANGUAGES` (English,
German, French, …): search rows (among matching books), author and home lists. Home
picks only books shown in the first language.

Language pages (`/b/{work}/{language}`, `/a/{author}/{language}`,
`/series/{id}/{language}`): titles, author and series names, descriptions, tag labels,
translators and editions come from that catalogue; series, "More by" and similar rows show
their books in it where present and link on in it. Other members fill only gaps
(descriptions of other languages, ids, original title, illustrators); the UI stays
English.

Series: the member's catalogue series (else one its title names, else `LANGUAGES` order),
gaps filled from the other catalogues' series of the work when every shared volume sits
at the same position; a series with gaps only fills holes up to the end of the longest
gap-free one (a catalogue numbering Heroes of Olympus on from Percy Jackson). Volumes
show in the page language where present. Rows show `Series #n`, tags add those only other
members carry.

## Routes

| Path | Answer |
| --- | --- |
| `/` | App download, counts, search, 12 popular books (daily), app screenshots, recent books, series starters, highest rated, languages, FAQ; `/books` 308s here |
| `/api`, `/lost-books` | API overview, article |
| `/sitemap.xml`, `/sitemap/{language}-{n}.xml` | Sitemap index and one file per 15,000 books of a language, most read first, with their authors, series and covers; `pages.xml` lists `/`, `/api`, `/docs`, `/lost-books`; the old `/books/sitemap…` URLs 308 here |
| `/s?q=&p=` | Unified search; ISBN → 303 |
| `/b/{work}[/{language}]` | Book: cover, description, tags, links, translators, illustrators, editors, narrators, other languages, lab facts, series, more by author, similar, editions |
| `/a/{author}[/{language}]?p=` | Author: dates, other names, bio, authority links (Open Library, VIAF, GND, ISNI, LoC, BNE, Wikidata), lab facts, books not in the catalogue, books |
| `/series/{id}[/{language}]?p=`, `/l/{language}?p=` | Series in reading order, language catalogue |
| `/isbn/{isbn}`, `/random` | 303 to a book |
| `/suggest?q=` | Search suggestions as JSON, for the page script |
| `/b/{work}/{language}/{160,320,640}.avif` | Book cover, 2:3: catalogue work id, cover from the loaded release's segments (aliases followed) |
| `/a/{author}/{96,192}.avif` | Open Library author photo, square |
| `/robots.txt`, `/health`, `/s/{hash}.{ext}` | Robots with the sitemap, load check, assets |
| `/api/v1/…` | `search`, `suggest`, `works`, `works/{id}`, `similar/{id}`, `recommend`, `random`, `authors`, `authors/{id}`, `authors/{id}/works`, `series`, `series/{id}`, `isbn`, `isbn/{isbn}`, `isbn/{isbn}/check`, `languages`, `tags`, `catalogue/{language}` (see `openapi.json`) |

The API is open: no key, `Authorization` is ignored. Cloudflare rate limits it per IP
(429). Errors: `{"error":{"code","message"}}` with `invalid_parameter` 400, `not_found`
404, `rate_limited` 429, `unavailable` 503. JSON leaves out `null` and empty-text fields.
`/api/v1/`, `/openapi.json` and images send `Access-Control-Allow-Origin: *`.

`/api/pow` is retired: `GET` hands out a challenge any counter solves (`d` 0, `k` 1),
`POST` answers `{"t":"open"}` to any body, so apps built with the old proof of work keep
working. No route answers 401 any more, so those apps never ask.

## Caching

No cookie or token in responses, so the URL is the Cloudflare cache key. Pages, JSON and
3xx: edge 7 days + ETag; home and sitemap: edge 1 day; images and `/s/` assets
`immutable`; missing covers: edge 7 days. Everything else `no-store`: 4xx (attack probes
must reach the origin's abuse feed), 429, 5xx, `/api/pow`, `/random`, `/health`.
Junk URLs (leading zeros, trailing slashes, `p=0`, query keys the page ignores: only
`/s` reads `q`, only lists read `p`) 301 to one spelling. CSP
`default-src 'none'`, `nosniff`, `no-referrer` everywhere.

## Running

| Variable | Default | Meaning |
| --- | --- | --- |
| `SHELF_DATA` | `data` | Release mirror and AVIF cache |
| `SHELF_WEB` | unset | Website database file to serve instead of the release mirror |
| `SHELF_LISTEN` | unset | TCP `host:port`; unset → systemd socket fd 3 |
| `SHELF_LAB` | `SHELF_DATA/lab/extended.jsonl` | Research export; empty → off |
| `SHELF_TRANSLATIONS` | `SHELF_DATA/translations` | Translation service results; empty → off |
| `SHELF_TRANSLATE_QUEUE` | unset | Directory for the lab's translation requests; unset → off |

```bash
cargo test
SHELF_LISTEN=127.0.0.1:8080 target/release/server
```

`books.bin` of 32 languages is ≈ 1 GB. Deployment: `deploy/deploy-shelf-books.sh` in
the server repository, then purge `shlf.bid` at Cloudflare.
