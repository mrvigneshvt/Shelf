# Shelf server

The whole of `shlf.bid`, behind Cloudflare: the home page, book, author and series pages, the
JSON API and AVIF covers. Nearly every page and answer takes about a millisecond: the website
database is mapped into memory and nothing is unpacked or searched through.

| Part | Holds |
| --- | --- |
| `static/` | Pages that are the same for everyone, `openapi.json`, `robots.txt`. `index.html` is served at `/`, `name.html` at `/name`, `404.html` for missing pages |
| `static/s/` | Styles, scripts, fonts and images, named after their content. Run `./hash-assets.sh` after changing one. `swagger_*` is [Swagger UI](https://github.com/swagger-api/swagger-ui) 5.17.14 (Apache-2.0), unchanged |
| `templates/`, `src/pages.rs`, `src/pages/` | Book, author, series, language and search pages (askama) |
| `src/api.rs` | JSON API: checks the parameters. The tests check every answer against `openapi.json` |
| `src/answers.rs` | Answers of the API: those of [`bookinfo`](https://github.com/tn3w/bookinfo) with edits, researched years and merges |
| `src/lists.rs` | Search, filters and lists with edits, for the pages and the API |
| `src/shelf.rs` | The books, facts and translations `bookinfo` reads, and their addresses on the site |
| `src/edits.rs`, `src/edits/` | Facts added in the editor: `rules.rs` has the fields, `page.rs` reads sources, `guard.rs` keeps bots away, `log.rs` stores, queues and undoes |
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
| `<data>` | `facts.jsonl` from `tooling/lab`, `translations/` from `tooling/translate.py`, `sitemap.xml` and `sitemap/`, and the files of the editor. All optional |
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

## Editor

`/edit` changes books, authors and series and adds new books, without an account. `#page=`
opens a page, `#new=` a new book, `#many=` a table or JSON with many changes. Changes follow
`static/edit.schema.json`: a new value, a better one for `old`, or the removal of `old`.

| Kind | Is about |
| --- | --- |
| `work`, `author` | A book in all languages, an author. `merged_into` makes a duplicate lead to the one that stays; the image `none` hides a wrong cover |
| `edition` | One printing, by its ISBN. An unknown ISBN adds an edition to the book |
| `series` | Name and text of a series per language, by its first book. Its volumes are the field `series` of each book, also per language |
| `new` | A book the catalogue does not have |

Without the key a change is a suggestion: it waits in a queue nobody else sees. `/review`
lists the queue by book for those with the key, who accept, amend or reject each change, all
of a book, all of a sender or everything, and undo what they accepted. With the key the editor
also lists what was changed on a page, each change with its own undo, and deletes books that
readers added. Nothing is lost: the log keeps it, and undoing the deletion brings a book back. With the key changes are on the pages a second
later. `<data>/edits.key` holds the SHA-256 of the key. Opening `/review#key=<key>` once
keeps the key in that browser; what follows `#` never reaches a log.

Edits are kept apart from what `tooling/lab` finds, in files that are only added to:

| File in `<data>` | Holds |
| --- | --- |
| `edits.jsonl` | Changes that are on the pages, and what was undone |
| `suggestions.jsonl` | Changes that wait, and which were decided |
| `images/`, `images/waiting/` | Accepted images in three sizes (AVIF), and uploads for 60 days |
| `edits.closed` | While it exists only those with the key can send anything |

`src/shelf.rs` lays edits over the catalogue, so they win over the catalogue and the lab.
New books are at `/n/<number>` until a catalogue has them. Only the sender's browser
remembers what was sent from it, and shows it on the page as waiting.

Since nothing unchecked is ever public, spam has no readers. This keeps the queue clean:

- **Cost.** Each batch and image needs a puzzle (SHA-256, harder with use) that is signed
  for one network and counts once. Requests must come from the page itself.
- **Limits** per network (/24 or /48) and for everyone per hour, and for what waits.
- **Form.** Fixed fields, no links or markup in texts, and only changes that change
  something. Images are decoded and encoded anew.
- **Check.** Values with a source at Wikipedia (as it was a week ago), ISFDB or the BnF are
  looked up there, and the queue shows whether the page says so. No other address is ever
  fetched.
- **No Tor.** Neither over the onion address nor from exits: Cloudflare's country `T1` and
  the Tor Project's list, without which nobody can send anything. The proxy in front must
  set `X-Visitor-Address` itself and drop the one of visitors.

With `PURGE_ZONE` and the systemd credential `purge-token` (a Cloudflare token that may only
purge) Cloudflare forgets changed pages. The files hold no addresses, just a name for a
network that changes every day. To undo a batch, or all of such a sender:

```sh
shelf-site undo <data> <batch or sender>
```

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
