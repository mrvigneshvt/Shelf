use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS queue (
    kind TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL, priority INTEGER NOT NULL,
    done INTEGER, attempts INTEGER NOT NULL DEFAULT 0, claimed INTEGER,
    PRIMARY KEY (kind, id));
CREATE TABLE IF NOT EXISTS facts (
    kind TEXT NOT NULL, id TEXT NOT NULL, field TEXT NOT NULL, value TEXT NOT NULL,
    detail TEXT NOT NULL, year INTEGER, language TEXT NOT NULL, hosts INTEGER NOT NULL,
    evidence TEXT NOT NULL, created INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS facts_target ON facts (kind, id);
CREATE TABLE IF NOT EXISTS runs (
    kind TEXT NOT NULL, id TEXT NOT NULL, started INTEGER NOT NULL, sources INTEGER
     NOT NULL,
    proposed INTEGER NOT NULL, kept INTEGER NOT NULL, cost REAL NOT NULL, note TEXT
     NOT NULL);
CREATE TABLE IF NOT EXISTS labels (
    kind TEXT NOT NULL, label TEXT NOT NULL, field TEXT NOT NULL, value TEXT NOT NULL,
    PRIMARY KEY (kind, label));
CREATE TABLE IF NOT EXISTS pages (
    url TEXT PRIMARY KEY, text TEXT NOT NULL, fetched INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS listed (
    award TEXT NOT NULL, title TEXT NOT NULL, author TEXT NOT NULL,
    result TEXT NOT NULL, year INTEGER, url TEXT NOT NULL, kind TEXT, id TEXT,
    PRIMARY KEY (award, title, author, result, year));
CREATE TABLE IF NOT EXISTS prices (
    work TEXT NOT NULL, store TEXT NOT NULL, isbn TEXT NOT NULL, amount TEXT NOT NULL,
    currency TEXT NOT NULL, url TEXT NOT NULL, fetched INTEGER NOT NULL,
    PRIMARY KEY (work, store));
CREATE TABLE IF NOT EXISTS priced (work TEXT PRIMARY KEY, checked INTEGER NOT NULL);
";

const CLEANUP: &str = "
DELETE FROM facts WHERE field = 'author';
DELETE FROM facts WHERE field != 'missing_work' AND evidence LIKE '%wikidata.org%';
DELETE FROM facts WHERE rowid NOT IN (
    SELECT min(rowid) FROM facts
    GROUP BY kind, id, field, language, lower(trim(value)), detail);
DELETE FROM facts WHERE field = 'translator' AND evidence LIKE '%fantlab.ru%'
    AND detail NOT IN ('ru', 'uk', 'be', 'bg');
";

const RUNEBERG_FIX: &str = "runeberg_occupations_fixed";
const RUNEBERG_RESET: &str = "
UPDATE queue SET done = NULL, attempts = 0, claimed = NULL
    WHERE kind = 'author' AND id IN (SELECT id FROM facts
        WHERE kind = 'author' AND evidence LIKE '%runeberg.org/authors/%');
DELETE FROM facts WHERE field = 'occupation' AND evidence LIKE '%runeberg.org/authors/%';
DELETE FROM pages WHERE url LIKE '%runeberg.org/authors/%';
";

const LABELS_FIX: &str = "rule_labels_remapped";
const LABELS_RESET: &str = "
UPDATE queue SET done = NULL, attempts = 0, claimed = NULL
    WHERE EXISTS (SELECT 1 FROM facts f WHERE f.kind = queue.kind AND f.id = queue.id
        AND f.field IN ('tag', 'theme', 'tone', 'content_note'));
DELETE FROM labels;
";

const RERUN_AFTER: i64 = 90 * 86400;

pub struct Listing {
    pub award: String,
    pub title: String,
    pub author: String,
    pub result: String,
    pub year: Option<i64>,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Fact {
    pub field: String,
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub language: String,
    pub confirmed: bool,
    #[serde(skip)]
    pub evidence: String,
}

#[derive(Serialize)]
pub struct Target {
    pub kind: String,
    pub id: String,
    pub label: String,
}

pub struct Run {
    pub sources: usize,
    pub proposed: usize,
    pub kept: usize,
    pub cost: f64,
    pub note: String,
}

pub struct Db(Mutex<Connection>);

const LISTED: &str = "done IS NOT NULL AND version > 1 AND EXISTS (
    SELECT 1 FROM facts f WHERE f.kind = queue.kind AND f.id = queue.id)";

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64)
}

impl Db {
    pub fn open(path: &str) -> Db {
        let connection = Connection::open(path).expect("open database");
        connection
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
            .expect("pragmas");
        connection.execute_batch(SCHEMA).expect("schema");
        let _ = connection.execute(
            "ALTER TABLE queue ADD COLUMN version INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = connection.execute("ALTER TABLE queue ADD COLUMN item TEXT", []);
        connection
            .execute_batch("DELETE FROM queue WHERE kind = 'series'")
            .expect("drop series");
        connection.execute_batch(CLEANUP).expect("cleanup");
        let db = Db(Mutex::new(connection));
        crate::wikidata::schema(&db);
        db.forget_runeberg_occupations();
        db.remap_labels();
        db
    }

    pub(crate) fn forget_runeberg_occupations(&self) {
        if self.state(RUNEBERG_FIX) > 0 {
            return;
        }
        self.connection().execute_batch(RUNEBERG_RESET).expect("runeberg reset");
        self.set_state(RUNEBERG_FIX, now());
    }

    pub(crate) fn remap_labels(&self) {
        if self.state(LABELS_FIX) > 0 {
            return;
        }
        self.connection().execute_batch(LABELS_RESET).expect("labels reset");
        self.set_state(LABELS_FIX, now());
    }

    pub(crate) fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn enqueue(&self, kind: &str, id: &str, label: &str, priority: i64) {
        self.connection()
            .execute(
                "INSERT INTO queue (kind, id, label, priority) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT DO UPDATE SET priority = max(priority, excluded.priority)",
                params![kind, id, label, priority],
            )
            .expect("enqueue");
    }

    pub fn claim(&self) -> Option<Target> {
        self.connection()
            .query_row(
                "UPDATE queue SET attempts = attempts + 1, claimed = ?1 WHERE rowid = (
                     SELECT rowid FROM queue
                     WHERE (done IS NULL AND attempts < 3
                            OR done IS NOT NULL AND (version < ?2 OR done < ?1 - ?3))
                     AND (claimed IS NULL OR claimed < ?1 - 1800)
                     ORDER BY done IS NOT NULL, priority DESC, rowid LIMIT 1)
                 RETURNING kind, id, label",
                params![now(), crate::research::VERSION, RERUN_AFTER],
                |row| {
                    Ok(Target { kind: row.get(0)?, id: row.get(1)?, label: row.get(2)? })
                },
            )
            .optional()
            .expect("claim")
    }

    pub fn save(&self, kind: &str, id: &str, facts: &[Fact], run: &Run) {
        let mut connection = self.connection();
        let transaction = connection.transaction().expect("transaction");
        let created = now();
        transaction
            .execute("DELETE FROM facts WHERE kind = ?1 AND id = ?2", params![kind, id])
            .expect("clear facts");
        for fact in facts {
            transaction
                .execute(
                    "INSERT INTO facts VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        kind,
                        id,
                        fact.field,
                        fact.value,
                        fact.detail,
                        fact.year,
                        fact.language,
                        if fact.confirmed { 2 } else { 1 },
                        fact.evidence,
                        created
                    ],
                )
                .expect("insert fact");
        }
        transaction
            .execute(
                "INSERT INTO runs VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    kind,
                    id,
                    created,
                    run.sources as i64,
                    run.proposed as i64,
                    run.kept as i64,
                    run.cost,
                    run.note
                ],
            )
            .expect("insert run");
        transaction
            .execute(
                "UPDATE queue SET done = ?3, version = ?4, attempts = 0
                 WHERE kind = ?1 AND id = ?2",
                params![kind, id, created, crate::research::VERSION],
            )
            .expect("mark done");
        transaction.commit().expect("commit");
    }

    pub fn facts(&self, kind: &str, id: &str) -> Vec<Fact> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT field, value, detail, year, language, hosts, evidence FROM facts
                 WHERE kind = ?1 AND id = ?2 ORDER BY rowid",
            )
            .expect("prepare facts");
        statement
            .query_map(params![kind, id], |row| {
                Ok(Fact {
                    field: row.get(0)?,
                    value: row.get(1)?,
                    detail: row.get(2)?,
                    year: row.get(3)?,
                    language: row.get(4)?,
                    confirmed: row.get::<_, i64>(5)? > 1,
                    evidence: row.get(6)?,
                })
            })
            .expect("query facts")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn waiting(&self) -> i64 {
        self.connection()
            .query_row(
                "SELECT count(*) FROM queue WHERE done IS NULL AND attempts < 3
                 OR done IS NOT NULL AND (version < ?1 OR done < ?2 - ?3)",
                params![crate::research::VERSION, now(), RERUN_AFTER],
                |row| row.get(0),
            )
            .expect("waiting")
    }

    pub fn state(&self, key: &str) -> i64 {
        self.connection()
            .query_row("SELECT value FROM state WHERE key = ?1", [key], |row| row.get(0))
            .optional()
            .expect("state")
            .unwrap_or(0)
    }

    pub fn set_state(&self, key: &str, value: i64) {
        self.connection()
            .execute("INSERT OR REPLACE INTO state VALUES (?1, ?2)", params![key, value])
            .expect("set state");
    }

    pub fn link(&self, kind: &str, id: &str, item: Option<&str>) {
        self.connection()
            .execute(
                "UPDATE queue SET item = ?3 WHERE kind = ?1 AND id = ?2",
                params![kind, id, item],
            )
            .expect("link");
    }

    pub fn exported(&self) -> Vec<(Target, Option<String>)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT kind, id, label, item FROM queue WHERE version > 1
                 ORDER BY kind, id",
            )
            .expect("prepare exported");
        statement
            .query_map([], |row| {
                let target =
                    Target { kind: row.get(0)?, id: row.get(1)?, label: row.get(2)? };
                Ok((target, row.get(3)?))
            })
            .expect("query exported")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn list(&self, listing: &Listing) {
        self.connection()
            .execute(
                "INSERT OR IGNORE INTO listed (award, title, author, result, year, url)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    listing.award,
                    listing.title,
                    listing.author,
                    listing.result,
                    listing.year,
                    listing.url
                ],
            )
            .expect("list");
    }

    pub fn unmatched(&self) -> Vec<(String, String)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare("SELECT DISTINCT title, author FROM listed WHERE kind IS NULL")
            .expect("prepare unmatched");
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query unmatched")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn matched(&self, title: &str, author: &str, kind: &str, id: &str) {
        self.connection()
            .execute(
                "UPDATE listed SET kind = ?3, id = ?4 WHERE title = ?1 AND author = ?2",
                params![title, author, kind, id],
            )
            .expect("matched");
    }

    pub fn awards(&self) -> Vec<(String, String, Listing)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT kind, id, award, title, author, result, year, url FROM listed
                 WHERE id != '' ORDER BY kind, id, year",
            )
            .expect("prepare awards");
        statement
            .query_map([], |row| {
                let listing = Listing {
                    award: row.get(2)?,
                    title: row.get(3)?,
                    author: row.get(4)?,
                    result: row.get(5)?,
                    year: row.get(6)?,
                    url: row.get(7)?,
                };
                Ok((row.get(0)?, row.get(1)?, listing))
            })
            .expect("query awards")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn count_facts(&self) -> i64 {
        self.connection()
            .query_row("SELECT count(*) FROM facts", [], |row| row.get(0))
            .expect("count facts")
    }

    pub fn fact_rows(&self, kind: &str, id: &str) -> Vec<(i64, String, String)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare("SELECT rowid, field, value FROM facts WHERE kind = ?1 AND id = ?2")
            .expect("prepare fact rows");
        statement
            .query_map(params![kind, id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .expect("query fact rows")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn delete_fact(&self, rowid: i64) {
        self.connection()
            .execute("DELETE FROM facts WHERE rowid = ?1", [rowid])
            .expect("delete fact");
    }

    pub fn rename(&self, kind: &str, id: &str, label: &str) {
        self.connection()
            .execute(
                "UPDATE queue SET label = ?3 WHERE kind = ?1 AND id = ?2",
                params![kind, id, label],
            )
            .expect("rename");
    }

    pub fn priority(&self, kind: &str, id: &str) -> i64 {
        self.connection()
            .query_row(
                "SELECT priority FROM queue WHERE kind = ?1 AND id = ?2",
                params![kind, id],
                |row| row.get(0),
            )
            .optional()
            .expect("priority")
            .unwrap_or(0)
    }

    pub fn priority_floor(&self) -> i64 {
        self.connection()
            .query_row(
                "SELECT coalesce(min(priority) - 4, 1000000000) FROM queue WHERE
                 kind = 'work'",
                [],
                |row| row.get(0),
            )
            .expect("priority floor")
    }

    pub fn label(&self, kind: &str, id: &str) -> Option<String> {
        self.connection()
            .query_row(
                "SELECT label FROM queue WHERE kind = ?1 AND id = ?2",
                params![kind, id],
                |row| row.get(0),
            )
            .optional()
            .expect("label")
    }

    pub fn search(&self, query: &str) -> Vec<Target> {
        let pattern = format!("%{}%", query.replace(['%', '_'], ""));
        self.targets(
            &format!(
                "SELECT kind, id, label FROM queue WHERE {LISTED} AND label LIKE ?1
             ORDER BY length(label), label LIMIT 50"
            ),
            params![pattern],
        )
    }

    pub fn find(&self, kind: &str, label: &str) -> Option<String> {
        self.connection()
            .query_row(
                "SELECT id FROM queue WHERE kind = ?1
                 AND (label = ?2 COLLATE NOCASE OR label LIKE ?2 || ' — %')
                 ORDER BY done IS NULL, priority DESC LIMIT 1",
                params![kind, label],
                |row| row.get(0),
            )
            .optional()
            .expect("find")
    }

    pub fn random(&self) -> Option<Target> {
        self.targets(
            &format!(
                "SELECT kind, id, label FROM queue WHERE {LISTED}
                 ORDER BY random() LIMIT 1"
            ),
            [],
        )
        .pop()
    }

    pub fn changes(&self, limit: i64) -> Vec<(Target, i64, i64)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(&format!(
                "SELECT kind, id, label, done,
                        (SELECT count(*) FROM facts f WHERE f.kind = queue.kind
                         AND f.id = queue.id)
                 FROM queue WHERE {LISTED} ORDER BY done DESC LIMIT ?1"
            ))
            .expect("prepare changes");
        statement
            .query_map(params![limit], |row| {
                let target =
                    Target { kind: row.get(0)?, id: row.get(1)?, label: row.get(2)? };
                Ok((target, row.get(3)?, row.get(4)?))
            })
            .expect("query changes")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn series_members(&self, slug: &str) -> Vec<(Target, String, String)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT q.kind, q.id, q.label, f.value, f.detail FROM facts f
                 JOIN queue q ON q.kind = f.kind AND q.id = f.id WHERE f.field =
                  'series'",
            )
            .expect("prepare series");
        statement
            .query_map([], |row| {
                let target =
                    Target { kind: row.get(0)?, id: row.get(1)?, label: row.get(2)? };
                Ok((target, row.get::<_, String>(3)?, row.get::<_, String>(4)?))
            })
            .expect("query series")
            .filter_map(Result::ok)
            .filter(|(_, name, _)| crate::research::slug(name) == slug)
            .collect()
    }

    pub fn missing(&self) -> Vec<(Target, Fact)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT f.kind, f.id, q.label, f.value, f.detail, f.year, f.hosts
                 FROM facts f JOIN queue q ON q.kind = f.kind AND q.id = f.id
                 WHERE f.field = 'missing_work' ORDER BY f.value",
            )
            .expect("prepare missing");
        statement
            .query_map([], |row| {
                let target =
                    Target { kind: row.get(0)?, id: row.get(1)?, label: row.get(2)? };
                let fact = Fact {
                    field: "missing_work".into(),
                    value: row.get(3)?,
                    detail: row.get(4)?,
                    year: row.get(5)?,
                    language: String::new(),
                    confirmed: row.get::<_, i64>(6)? > 1,
                    evidence: String::new(),
                };
                Ok((target, fact))
            })
            .expect("query missing")
            .filter_map(Result::ok)
            .collect()
    }

    fn targets(&self, sql: &str, parameters: impl rusqlite::Params) -> Vec<Target> {
        let connection = self.connection();
        let mut statement = connection.prepare(sql).expect("prepare targets");
        statement
            .query_map(parameters, |row| {
                Ok(Target { kind: row.get(0)?, id: row.get(1)?, label: row.get(2)? })
            })
            .expect("query targets")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn counts(&self) -> (i64, i64, i64) {
        self.connection()
            .query_row(
                &format!(
                    "SELECT (SELECT count(*) FROM queue WHERE {LISTED}),
                        (SELECT count(*) FROM facts),
                        (SELECT count(*) FROM queue
                         WHERE (done IS NULL OR version < 5) AND attempts < 3)"
                ),
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("counts")
    }

    pub fn dump(&self) -> Vec<serde_json::Value> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT f.kind, f.id, f.field, f.value, f.detail, f.year, f.language,
                        f.hosts,
                        f.evidence
                 FROM facts f JOIN queue q ON q.kind = f.kind AND q.id = f.id
                 WHERE q.version > 1 ORDER BY f.kind, f.id, f.rowid",
            )
            .expect("prepare dump");
        statement
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "kind": row.get::<_, String>(0)?,
                    "id": row.get::<_, String>(1)?,
                    "field": row.get::<_, String>(2)?,
                    "value": row.get::<_, String>(3)?,
                    "detail": row.get::<_, String>(4)?,
                    "year": row.get::<_, Option<i64>>(5)?,
                    "language": row.get::<_, String>(6)?,
                    "confirmed": row.get::<_, i64>(7)? > 1,
                    "sources": serde_json::from_str::<Vec<serde_json::Value>>(
                        &row.get::<_, String>(8)?
                    )
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|item| item["url"].as_str().map(String::from))
                    .collect::<Vec<_>>(),
                }))
            })
            .expect("query dump")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn labels(
        &self,
    ) -> std::collections::HashMap<(String, String), (String, String)> {
        let connection = self.connection();
        let mut statement = connection
            .prepare("SELECT kind, label, field, value FROM labels")
            .expect("labels");
        statement
            .query_map([], |row| {
                Ok(((row.get(0)?, row.get(1)?), (row.get(2)?, row.get(3)?)))
            })
            .expect("query labels")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn store_label(&self, kind: &str, label: &str, field: &str, value: &str) {
        self.connection()
            .execute(
                "INSERT OR REPLACE INTO labels VALUES (?1, ?2, ?3, ?4)",
                params![kind, label, field, value],
            )
            .expect("store label");
    }

    pub fn page(&self, url: &str, max_age: i64) -> Option<String> {
        self.connection()
            .query_row(
                "SELECT text FROM pages WHERE url = ?1 AND fetched > ?2",
                params![url, now() - max_age],
                |row| row.get(0),
            )
            .optional()
            .expect("page")
    }

    pub fn store_page(&self, url: &str, text: &str) {
        self.connection()
            .execute(
                "INSERT OR REPLACE INTO pages VALUES (?1, ?2, ?3)",
                params![url, text, now()],
            )
            .expect("store page");
    }

    pub fn store_price(&self, price: &crate::prices::Price) {
        self.connection()
            .execute(
                "INSERT OR REPLACE INTO prices VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    price.work,
                    price.store,
                    price.isbn,
                    price.amount,
                    price.currency,
                    price.url,
                    price.fetched
                ],
            )
            .expect("store price");
    }

    pub fn prices(&self) -> Vec<crate::prices::Price> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT work, store, isbn, amount, currency, url, fetched FROM prices
                 ORDER BY work, store",
            )
            .expect("prepare prices");
        statement
            .query_map([], |row| {
                Ok(crate::prices::Price {
                    work: row.get(0)?,
                    store: row.get(1)?,
                    isbn: row.get(2)?,
                    amount: row.get(3)?,
                    currency: row.get(4)?,
                    url: row.get(5)?,
                    fetched: row.get(6)?,
                })
            })
            .expect("query prices")
            .filter_map(Result::ok)
            .collect()
    }

    pub fn mark_priced(&self, work: &str) {
        self.connection()
            .execute(
                "INSERT OR REPLACE INTO priced VALUES (?1, ?2)",
                params![work, now()],
            )
            .expect("mark priced");
    }

    pub fn unpriced(&self, recheck: i64) -> Option<String> {
        self.connection()
            .query_row(
                "SELECT q.id FROM queue q LEFT JOIN priced p ON p.work = q.id
                 WHERE q.kind = 'work' AND q.done IS NOT NULL
                 AND (p.checked IS NULL OR p.checked < ?1)
                 ORDER BY p.checked IS NOT NULL, q.priority DESC LIMIT 1",
                [now() - recheck],
                |row| row.get(0),
            )
            .optional()
            .expect("unpriced")
    }
}
