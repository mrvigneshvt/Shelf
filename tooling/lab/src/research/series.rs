use super::*;

/// Introductions of a later volume, with its number, series, author and first volume.
const OPENINGS: [(&str, &str); 8] = [
    ("en", "Book {n} of the series “{series}” by {author}. It begins with “{first}”:"),
    ("de", "Band {n} der Reihe „{series}“ von {author}. Sie beginnt mit „{first}“:"),
    (
        "fr",
        "Tome {n} de la série « {series} » de {author}. Elle commence par « {first} » :",
    ),
    ("es", "Libro {n} de la serie «{series}» de {author}. Comienza con «{first}»:"),
    ("it", "Libro {n} della serie «{series}» di {author}. Inizia con «{first}»:"),
    ("nl", "Deel {n} van de serie ‘{series}’ van {author}. Die begint met ‘{first}’:"),
    ("pt", "Livro {n} da série “{series}” de {author}. Começa com “{first}”:"),
    ("pl", "Tom {n} serii „{series}” ({author}). Pierwsza część to „{first}”:"),
];

fn description<'a>(work: &'a Value, language: &str) -> Option<&'a str> {
    let description = &work["description"];
    (description["language"] == language).then(|| description["text"].as_str())?
}

/// Says where a volume stands in its series and what the first one is about, unless the
/// volume has a description of its own. `work`, `series` and `first` are answers of the
/// API in `language`.
pub fn series_summary(
    language: &str,
    work: &Value,
    series: &Value,
    first: &Value,
) -> Option<String> {
    let (_, opening) = OPENINGS.iter().find(|(known, _)| *known == language)?;
    let volume = work["series"]["position"].as_i64().filter(|&volume| volume > 1)?;
    let opening = opening
        .replace("{n}", &volume.to_string())
        .replace("{series}", series["name"].as_str()?)
        .replace("{author}", work["authors"][0]["name"].as_str()?)
        .replace("{first}", first["title"].as_str()?);
    let is_own = |text: &str| !text.starts_with(&opening);
    if description(work, language).is_some_and(is_own) {
        return None;
    }
    let premise = lead(description(first, language)?)?;
    Some(format!("{opening} {premise}"))
}

fn work_url(id: &str, language: &str) -> String {
    format!("{SHELF}/api/v1/works/{id}?language={language}")
}

/// Summaries of a later volume in the languages it is published in. Queues the other
/// volumes, which popularity alone would rarely reach.
pub(super) async fn series_summaries(
    db: &Db,
    web: &Web,
    context: &Context,
    target: &Target,
) -> Vec<Fact> {
    let Some(series) = context.catalogue["series"]["id"].as_i64() else {
        return Vec::new();
    };
    let published = context.catalogue["languages"].as_array().into_iter().flatten();
    let published: Vec<&str> =
        published.filter_map(|title| title["language"].as_str()).collect();
    let mut facts = Vec::new();
    for language in LANGUAGES.into_iter().filter(|code| published.contains(code)) {
        let url = format!("{SHELF}/api/v1/series/{series}?language={language}");
        let Some(series) = web.json(&url).await else { continue };
        let volumes = series["works"].as_array().cloned().unwrap_or_default();
        let priority = db.priority(&target.kind, &target.id) - 1;
        for volume in &volumes {
            if let (Some(id), Some(title)) =
                (volume["id"].as_i64(), volume["title"].as_str())
            {
                db.enqueue("work", &id.to_string(), title, priority);
            }
        }
        let first = volumes.iter().find(|volume| volume["position"] == 1);
        let Some(first) = first.and_then(|first| first["id"].as_i64()) else { continue };
        let first_url = work_url(&first.to_string(), language);
        let Some(work) = web.json(&work_url(&target.id, language)).await else {
            continue;
        };
        let Some(first) = web.json(&first_url).await else { continue };
        let Some(text) = series_summary(language, &work, &series, &first) else {
            continue;
        };
        facts.push(Fact {
            field: "summary".into(),
            value: text,
            detail: String::new(),
            year: None,
            language: language.into(),
            confirmed: true,
            evidence: json!([{"url": first_url, "quote": ""}]).to_string(),
        });
    }
    facts
}
