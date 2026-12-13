# Shelf server

The whole of `shlf.bid`, behind Cloudflare: the home page, book, author and series pages, the
JSON API and AVIF covers. Every page and answer takes well under a millisecond: the website
database is mapped into memory and nothing is unpacked or searched through.

| Part | Holds |
| --- | --- |
| `static/` | Pages that are the same for everyone, `openapi.json`, `robots.txt`. `index.html` is served at `/`, `name.html` at `/name`, `404.html` for missing pages |
| `static/s/` | Styles, scripts, fonts and images, named after their content. Run `./hash-assets.sh` after changing one. `swagger_*` is [Swagger UI](https://github.com/swagger-api/swagger-ui) 5.17.14 (Apache-2.0), unchanged |
| `templates/`, `src/pages.rs`, `src/pages/` | Book, author, series, language and search pages (askama) |
| `src/api.rs`, `src/api/` | JSON API; the tests check every answer against `openapi.json` |
| `src/books.rs`, `src/mapping.rs` | Reads the website database, format: ["Website database"](../../.github/CONTRIBUTING.md#website-database) |
| `src/search.rs`, `src/words.rs` | Search |
| `src/shelf.rs` | What pages and API share: books across languages, series, similar books |
| `src/facts.rs`, `src/translations.rs` | Research and translations made since the catalogue was built |
| `src/covers.rs` | Fetches, trims, encodes and keeps covers |
| `src/sitemap.rs`, `src/requests.rs` | Run after a build: sitemaps, and texts to translate |
| `src/lib.rs` | `router()`: the dynamic routes, one address per page, caching, loading |
| `src/main.rs` | Runs the site alone |

## Running

```sh
cargo run --release -- <catalogues> <data> <covers> [address]
```

| Directory | Contains |
| --- | --- |
| `<catalogues>` | `catalogue-<date>/` with the parts of `books.bin` and, uploaded last, `books.json`. The newest complete one is used |
| `<data>` | `facts.jsonl` from `tooling/lab`, `translations/` from `tooling/translate.py`, `sitemap.xml` and `sitemap/`. All optional |
| `<covers>` | Encoded covers and what could not be found, filled by the server |

Everything is checked once a minute and swapped as a whole; broken files keep what is loaded.
Replace files by renaming, never by writing into them: they are mapped. An old catalogue may
be deleted as soon as the new one is served.

```sh
shelf-site sitemap <catalogue-<date>> <data>            # sitemap.xml and sitemap/
shelf-site requests <catalogue-<date>> <data> <output>  # requests for translate.py
```

The program serves plain HTTP without security headers or compression. `shlf.bid` runs the
same `router()` inside a larger server that adds both.

## Behaviour

- **Ids.** Books have one id in all languages, series the id of their first volume. Old ids,
  ids of single languages and author aliases answer 301. A language a book, author or series
  lacks answers 301 to one it has.
- **Addresses.** Leading zeros, trailing slashes and unknown parameters answer 301, so every
  page has one entry in Cloudflare's cache.
- **Languages.** A page shows titles, names and descriptions of its language. Other editions
  only fill gaps. Lists show books in the page's language where they exist.
- **Search.** Looks for all words as typed, the last one also as a beginning. Only if that
  finds too little, for all but one word, then with up to two typos per word, then for any
  word. Candidates come in order of popularity and are ranked by title, author and series
  matches. Each step has a fixed budget.
- **Series** are resolved by `builder`: the catalogue's own series, gaps filled from other
  languages whose numbering agrees.
- **Caching.** Pages, JSON and redirects: 7 days at Cloudflare, with an `ETag` that changes
  with the data and with every start. Covers: forever. `/random`: never. Errors have no
  policy.
- **API errors** are `{"error":{"code","message"}}` with `invalid_parameter` 400, `not_found`
  404, `unavailable` 503 and, from Cloudflare, `rate_limited` 429.
- **Covers** come from the catalogue's source, else by ISBN, else from the Open Library record.
  Sources without a cover are asked again after 30 days, those that fail after 15 minutes.
