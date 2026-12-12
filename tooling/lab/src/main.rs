use lab::campaign::{self, setting};
use lab::db::{Db, Target};
use lab::web::Web;

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["seed", count] => {
            let lab = campaign::lab().await;
            let added = campaign::seed(&lab, count.parse().expect("count")).await;
            println!("{added} works queued");
        }
        ["wikidata"] => {
            let db = Db::open(&setting("LAB_DB", "lab.db"));
            match lab::wikidata::load(&db).await {
                Ok(rows) => println!("{rows} Wikidata rows loaded"),
                Err(error) => eprintln!("{error}"),
            }
        }
        ["lists"] => {
            let db = Db::open(&setting("LAB_DB", "lab.db"));
            campaign::refresh_lists(&db, &Web::new()).await;
        }
        ["dedupe"] => {
            let db = Db::open(&setting("LAB_DB", "lab.db"));
            let (before, after) = lab::export::dedupe(&db);
            println!("{before} facts before, {after} after");
        }
        ["export", path] => {
            let db = Db::open(&setting("LAB_DB", "lab.db"));
            lab::export::write(&db, path).expect("export");
        }
        ["prices", id] => {
            let db = Db::open(&setting("LAB_DB", "lab.db"));
            let kept = lab::prices::collect(&db, &Web::new(), id).await;
            let mine = db.prices().into_iter().filter(|price| price.work == *id);
            for price in mine {
                println!("{}", lab::export::price_line(&price));
            }
            eprintln!("{kept} prices kept");
        }
        ["get", url] => {
            println!("{}", Web::new().rendered(url).await.unwrap_or_default())
        }
        ["run", kind, id] => {
            let lab = campaign::lab().await;
            let label = lab.db.label(kind, id).unwrap_or_else(|| id.to_string());
            let target = Target { kind: kind.to_string(), id: id.to_string(), label };
            campaign::run(&lab, target).await;
        }
        [] | ["serve"] => {
            campaign::campaign().await;
            std::future::pending::<()>().await;
        }
        _ => eprintln!(
            "usage: lab [serve] | lab wikidata | lab lists | lab seed <count> | \
             lab export <path> | lab run <work|author> <id> | lab prices <work id>"
        ),
    }
}
