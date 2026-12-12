use super::*;

fn isbn_body(library: &Library, key: u32) -> Option<Value> {
    let member = library.isbn(key)?;
    let isbn = isbn_of(key);
    Some(json!({
        "isbn10": isbn10(&isbn),
        "isbn": isbn,
        "work": library.unified_of(member.work),
        "language": library.code(member),
        "book": summary_of(library, member),
    }))
}

pub async fn isbn(State(app): Shared, Path(raw): Path<String>) -> Response {
    let Some(key) = isbn_key(&raw) else {
        return ApiError::invalid("not a valid ISBN").into_response();
    };
    let found = blocking(&app, move |library| {
        isbn_body(library, key).ok_or_else(|| ApiError::not_found("ISBN"))
    });
    reply(found.await)
}

pub async fn isbns(
    State(app): Shared,
    Query(params): Query<Params>,
) -> Result<Response, ApiError> {
    let inputs = list_of("isbns", params.isbns.as_deref())?;
    let found = blocking(&app, move |library| {
        let (mut results, mut missing, mut invalid) =
            (Vec::new(), Vec::new(), Vec::new());
        for input in inputs {
            match isbn_key(&input) {
                None => invalid.push(input),
                Some(key) => match isbn_body(library, key) {
                    Some(found) => results.push(found),
                    None => missing.push(input),
                },
            }
        }
        Ok(json!({ "results": results, "missing": missing, "invalid": invalid }))
    });
    Ok(reply(found.await))
}

pub async fn isbn_check(Path(raw): Path<String>) -> Response {
    let isbn = isbn_key(&raw).map(isbn_of);
    compact(json!({
        "input": raw,
        "valid": isbn.is_some(),
        "isbn10": isbn.as_deref().and_then(isbn10),
        "isbn13": isbn,
    }))
}
