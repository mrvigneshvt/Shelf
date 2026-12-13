use super::GRACE;
use reqwest::{Client, Response, Url, redirect};
use serde_json::Value;
use std::time::Duration;

const USER_AGENT: &str = "Shelf (https://github.com/tn3w/Shelf)";
const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BYTES: usize = 4 << 20;
const NEAR: usize = 1;
/// Sites whose editors are known and that no visitor can change at once.
const SITES: [(&str, &str); 2] =
    [("www.isfdb.org", "/cgi-bin/"), ("catalogue.bnf.fr", "/ark:/")];

pub enum Source {
    /// Host and title of an article.
    Wikipedia(String, String),
    Site(Url),
}

/// The text of a source in lower case words.
pub struct Page {
    title: String,
    text: String,
}

impl Source {
    pub fn parse(address: &str) -> Option<Source> {
        let url = Url::parse(address).ok()?;
        let is_plain = url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && address.len() <= 400;
        if !is_plain {
            return None;
        }
        let host = url.host_str()?;
        if let Some(language) = host.strip_suffix(".wikipedia.org") {
            let is_language = (2..=12).contains(&language.len())
                && language.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                && !["test", "www"].contains(&language);
            let title = url.path().strip_prefix("/wiki/")?;
            let title = percent_decoded(title)?;
            let is_article = is_language && !title.is_empty() && url.query().is_none();
            return is_article.then(|| Source::Wikipedia(host.to_string(), title));
        }
        let (_, path) = SITES.iter().find(|(known, _)| *known == host)?;
        url.path().starts_with(path).then_some(Source::Site(url))
    }
}

fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digits = [rest.next()?, rest.next()?];
        let digits = std::str::from_utf8(&digits).ok()?;
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

pub struct Reader(Client);

impl Reader {
    pub fn new() -> Reader {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(TIMEOUT)
            .https_only(true)
            .redirect(redirect::Policy::none())
            .build();
        Reader(client.expect("client is valid"))
    }

    pub async fn read(&self, source: &Source) -> Option<Page> {
        match source {
            Source::Wikipedia(host, title) => self.article(host, title).await,
            Source::Site(url) => {
                let html = text(self.0.get(url.clone()).send().await.ok()?).await?;
                let title = html.split_once("<title>")?.1.split_once("</title>")?.0;
                Some(Page::new(title, &html))
            }
        }
    }

    /// An article as it was a week ago, so that nobody changes it to prove an edit.
    async fn article(&self, host: &str, title: &str) -> Option<Page> {
        let before = crate::shelf::now().checked_sub(GRACE.as_secs())?.to_string();
        let wanted = [
            ("action", "query"),
            ("prop", "revisions"),
            ("titles", title),
            ("redirects", "1"),
            ("rvlimit", "1"),
            ("rvprop", "ids"),
            ("rvstart", &before),
        ];
        let found = self.ask(host, &wanted).await?;
        let page = &found["query"]["pages"][0];
        if page["ns"] != 0 {
            return None;
        }
        let revision = page["revisions"][0]["revid"].as_u64()?.to_string();
        let parsed = [("action", "parse"), ("oldid", &revision), ("prop", "text")];
        let parsed = self.ask(host, &parsed).await?;
        Some(Page::new(page["title"].as_str()?, parsed["parse"]["text"].as_str()?))
    }

    async fn ask(&self, host: &str, parameters: &[(&str, &str)]) -> Option<Value> {
        let mut url = Url::parse(&format!("https://{host}/w/api.php")).ok()?;
        url.query_pairs_mut()
            .extend_pairs(parameters)
            .extend_pairs([("format", "json"), ("formatversion", "2")]);
        let answer = text(self.0.get(url).send().await.ok()?).await?;
        serde_json::from_str(&answer).ok()
    }

    pub async fn lines(&self, address: &str) -> Option<Vec<String>> {
        let answer = text(self.0.get(address).send().await.ok()?).await?;
        Some(answer.lines().map(str::to_string).collect())
    }

    pub async fn purge(&self, zone: &str, token: &str, addresses: &[String]) -> bool {
        let url =
            format!("https://api.cloudflare.com/client/v4/zones/{zone}/purge_cache");
        let body = serde_json::json!({ "files": addresses });
        let request = self.0.post(url).bearer_auth(token).json(&body);
        request.send().await.is_ok_and(|answer| answer.status().is_success())
    }
}

async fn text(mut response: Response) -> Option<String> {
    if !response.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BYTES {
            return None;
        }
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

impl Page {
    pub fn new(title: &str, html: &str) -> Page {
        let padded = |html: &str| format!(" {} ", normalized(&visible(html)));
        Page { title: padded(title), text: padded(html) }
    }

    pub fn states(&self, value: &str) -> bool {
        holds(&self.text, value)
    }

    pub fn is_titled(&self, value: &str) -> bool {
        holds(&self.title, value)
    }

    /// Whether the value stands next to one of `others`.
    pub fn states_near(&self, value: &str, others: &[&str]) -> bool {
        let words: Vec<&str> = self.text.split_whitespace().collect();
        let mut places = (0..words.len()).filter(|&at| words[at] == value);
        places.any(|at| {
            let around =
                &words[at.saturating_sub(NEAR)..(at + NEAR + 1).min(words.len())];
            around.iter().any(|word| others.contains(word))
        })
    }
}

/// Scripts written without spaces have no whole words to look for.
pub fn has_compact_script(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(character, '\u{e00}'..='\u{eff}' | '\u{3040}'..='\u{30ff}'
            | '\u{3400}'..='\u{9fff}')
    })
}

fn holds(text: &str, value: &str) -> bool {
    let wanted = normalized(value);
    if wanted.is_empty() {
        return false;
    }
    match has_compact_script(&wanted) {
        true => text.contains(&wanted),
        false => text.contains(&format!(" {wanted} ")),
    }
}

/// Accents of their own and the vowel signs of Indic scripts.
pub fn is_mark(character: char) -> bool {
    matches!(character, '\u{300}'..='\u{36f}' | '\u{900}'..='\u{dff}')
}

/// Words in lower case without punctuation. Marks of Indic scripts are part of words.
pub fn normalized(text: &str) -> String {
    let mut words = String::with_capacity(text.len());
    for character in text.chars().filter(|character| !"'’ʼ`".contains(*character)) {
        if character.is_alphanumeric() || is_mark(character) {
            words.extend(character.to_lowercase());
        } else if !words.ends_with(' ') {
            words.push(' ');
        }
    }
    words.trim().to_string()
}

/// The text of a page without tags, scripts and styles.
fn visible(html: &str) -> String {
    let mut text = String::with_capacity(html.len() / 2);
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        text.push_str(&rest[..start]);
        rest = &rest[start..];
        let skipped = ["script", "style"].into_iter().find(|name| {
            let tag = rest.get(1..=name.len());
            tag.is_some_and(|tag| tag.eq_ignore_ascii_case(name))
        });
        let end = match skipped {
            Some(name) => rest.find(&format!("</{name}")).map(|at| at + name.len() + 2),
            None if rest.starts_with("<!--") => rest.find("-->").map(|at| at + 2),
            None => rest.find('>'),
        };
        let Some(end) = end else { return unescaped(&text) };
        rest = &rest[end..];
        rest = rest.find('>').map_or("", |at| &rest[at + 1..]);
        text.push(' ');
    }
    text.push_str(rest);
    unescaped(&text)
}

fn unescaped(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        plain.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let entity = rest.find(';').filter(|&end| end <= 8).map(|end| &rest[..end]);
        let Some(entity) = entity else { continue };
        plain.push(character(entity).unwrap_or(' '));
        rest = &rest[entity.len() + 1..];
    }
    plain + rest
}

fn character(entity: &str) -> Option<char> {
    let number = entity.strip_prefix('#');
    let code = match number.map(|number| (number, number.strip_prefix(['x', 'X']))) {
        Some((_, Some(digits))) => u32::from_str_radix(digits, 16).ok()?,
        Some((digits, None)) => digits.parse().ok()?,
        None => return (entity == "amp").then_some('&'),
    };
    char::from_u32(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_articles_and_known_sites_are_sources() {
        for address in [
            "https://en.wikipedia.org/wiki/The_Harbour",
            "https://ja.wikipedia.org/wiki/%E6%B8%AF",
            "https://www.isfdb.org/cgi-bin/title.cgi?1",
            "https://catalogue.bnf.fr/ark:/12148/cb1",
        ] {
            assert!(Source::parse(address).is_some(), "{address}");
        }
        for address in [
            "http://en.wikipedia.org/wiki/The_Harbour",
            "https://en.wikipedia.org/w/index.php?title=X&oldid=1",
            "https://en.wikipedia.org/wiki/X?action=raw",
            "https://en.wikipedia.org.example.com/wiki/X",
            "https://evil@en.wikipedia.org/wiki/X",
            "https://en.wikipedia.org:8443/wiki/X",
            "https://a.b.wikipedia.org/wiki/X",
            "https://test.wikipedia.org/wiki/X",
            "https://www.isfdb.org/wiki/index.php/X",
            "https://example.com/",
            "https://127.0.0.1/",
            "",
        ] {
            assert!(Source::parse(address).is_none(), "{address}");
        }
    }

    #[test]
    fn hidden_text_proves_nothing() {
        let page = Page::new(
            "Harbour &amp; Sea",
            "<style>.a{}</style><!-- <b>Secret</b> Crew --><p title='Ghost Ship'>L&#39;&#xC9;toile\
             <script>var x = 'Pirate';</script> du&nbsp;Nord</p>",
        );
        assert!(page.states("L'Étoile du Nord"));
        assert!(page.is_titled("Harbour & Sea"));
        for hidden in ["Crew", "Ghost Ship", "Pirate", "a"] {
            assert!(!page.states(hidden), "{hidden}");
        }
    }

    #[test]
    fn scripts_without_spaces_are_found_inside_text() {
        let page = Page::new("港", "<p>主人公は葉村譲である。");
        assert!(page.states("葉村譲"));
        assert!(!page.states("明智"));
    }
}
