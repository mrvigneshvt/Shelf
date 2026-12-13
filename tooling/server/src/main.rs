use shelf_site::{Directories, router, undo_edits, write_requests, write_sitemap};
use std::{env, path::Path};
use tokio::net::TcpListener;

const USAGE: &str = "usage: shelf-site <catalogues> <data> <covers> [address]
       shelf-site sitemap <catalogue> <data>
       shelf-site requests <catalogue> <data> <output>
       shelf-site undo <data> <batch or editor>";

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["sitemap", catalogue, data] => {
            write_sitemap(Path::new(catalogue), Path::new(data))
                .expect("sitemap is written");
        }
        ["requests", catalogue, data, output] => {
            write_requests(Path::new(catalogue), Path::new(data), Path::new(output))
                .expect("requests are written");
        }
        ["undo", data, name] => {
            let undone = undo_edits(Path::new(data), name).expect("edits are written");
            println!("{undone} facts undone");
        }
        [catalogues, data, covers] => {
            serve(catalogues, data, covers, "127.0.0.1:8000").await;
        }
        [catalogues, data, covers, address] => {
            serve(catalogues, data, covers, address).await;
        }
        _ => eprintln!("{USAGE}"),
    }
}

async fn serve(catalogues: &str, data: &str, covers: &str, address: &str) {
    let listener = TcpListener::bind(address).await.expect("address is free");
    println!("http://{address}");

    let directories = Directories {
        catalogues: catalogues.into(),
        data: data.into(),
        covers: covers.into(),
    };
    let static_files = memory_serve::load!()
        .enable_clean_url(true)
        .fallback(Some("/404.html"))
        .into_router();
    let router = router(directories).merge(static_files);
    axum::serve(listener, router).await.expect("server runs");
}
