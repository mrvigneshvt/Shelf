use crate::browser::Browser;
use reqwest::{Client, Url};
use scraper::{Html, Selector};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";
const HOST_GAP: Duration = Duration::from_secs(3);
const MAX_QUEUE: Duration = Duration::from_secs(20);
const THIN_PAGE: usize = 600;
const MAX_BYTES: usize = 4 << 20;
pub struct Web {
    client: Client,
    hosts: Mutex<HashMap<String, Instant>>,
    robots: Mutex<HashMap<String, Robots>>,
    browser: Mutex<Option<Arc<Browser>>>,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Robots {
    pub disallowed: Vec<String>,
    pub delay: Duration,
}

pub fn host(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(|host| host.trim_start_matches("www.").into()))
        .unwrap_or_default()
}

pub fn fetchable(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else { return false };
    parsed.scheme() == "https"
        && parsed.port().is_none()
        && matches!(parsed.host(), Some(url::Host::Domain(name)) if name.contains('.'))
}

impl Default for Web {
    fn default() -> Web {
        Web::new()
    }
}

impl Web {
    pub fn new() -> Web {
        let client = Client::builder()
            .user_agent(AGENT)
            .http1_only()
            .default_headers(reqwest::header::HeaderMap::from_iter([(
                reqwest::header::ACCEPT_LANGUAGE,
                reqwest::header::HeaderValue::from_static("en-US,en;q=0.8"),
            )]))
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let safe = fetchable(attempt.url().as_str());
                if safe && attempt.previous().len() < 4 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()
            .expect("http client");
        Web {
            client,
            hosts: Mutex::default(),
            robots: Mutex::default(),
            browser: Mutex::default(),
        }
    }

    pub async fn json(&self, url: &str) -> Option<Value> {
        self.client.get(url).send().await.ok()?.error_for_status().ok()?.json().await.ok()
    }

    pub async fn links(&self, url: &str, pattern: &str, want: &str) -> Vec<String> {
        if !fetchable(url) || !self.polite(url).await {
            return Vec::new();
        }
        let (status, html) = self.get(url).await;
        let links = html
            .map(|html| matching_links(&html, url, pattern, want))
            .unwrap_or_default();
        if !links.is_empty() || matches!(status, 404 | 410) {
            return links;
        }
        match self.rendered(url).await {
            Some(html) => matching_links(&html, url, pattern, want),
            None => Vec::new(),
        }
    }

    pub async fn html(&self, url: &str) -> Option<String> {
        if !fetchable(url) || !self.allowed(url).await || !self.polite(url).await {
            return None;
        }
        let (status, body) = self.get(url).await;
        let blocked = matches!(status, 202 | 403 | 429 | 503);
        match body.filter(|body| body.len() > THIN_PAGE && !blocked) {
            Some(body) => Some(body),
            None if matches!(status, 404 | 410) => None,
            None => self.rendered(url).await.filter(|body| body.len() > THIN_PAGE),
        }
    }

    async fn robots(&self, url: &str) -> Robots {
        let Ok(parsed) = Url::parse(url) else { return Robots::default() };
        let origin = parsed.origin().ascii_serialization();
        if let Some(robots) = self.robots.lock().unwrap().get(&origin) {
            return robots.clone();
        }
        let text = self.get(&format!("{origin}/robots.txt")).await.1;
        let robots = text.map(|text| robots(&text)).unwrap_or_default();
        self.robots.lock().unwrap().insert(origin, robots.clone());
        robots
    }

    async fn allowed(&self, url: &str) -> bool {
        let Ok(parsed) = Url::parse(url) else { return false };
        let query = parsed.query().map(|query| format!("?{query}")).unwrap_or_default();
        let path = format!("{}{query}", parsed.path());
        let robots = self.robots(url).await;
        !robots.disallowed.iter().any(|rule| blocks(rule, &path))
    }

    pub async fn page(&self, url: &str) -> Option<String> {
        if !fetchable(url) || !self.allowed(url).await || !self.polite(url).await {
            return None;
        }
        self.get(url).await.1
    }

    async fn polite(&self, url: &str) -> bool {
        let delay = self.robots(url).await.delay.clamp(HOST_GAP, Duration::from_secs(30));
        self.wait_for_host(&host(url), delay).await
    }

    fn browser(&self) -> Option<Arc<Browser>> {
        let mut browser = self.browser.lock().unwrap();
        if let Some(running) = browser.as_ref().filter(|running| running.alive()) {
            return Some(running.clone());
        }
        let program =
            std::env::var("LAB_BROWSER").unwrap_or("chromium-headless-shell".into());
        let profile = std::env::var("LAB_PROFILE").unwrap_or("/tmp/lab-browser".into());
        let launched = Browser::launch(&program, &profile, AGENT)
            .inspect_err(|error| eprintln!("browser unavailable: {error}"))
            .ok()
            .map(Arc::new);
        browser.clone_from(&launched);
        launched
    }

    pub async fn rendered(&self, url: &str) -> Option<String> {
        let browser = self.browser()?;
        if !self.polite(url).await {
            return None;
        }
        browser.html(url).await
    }

    async fn get(&self, url: &str) -> (u16, Option<String>) {
        let Ok(response) = self.client.get(url).send().await else { return (0, None) };
        let status = response.status().as_u16();
        (status, read_html(response).await)
    }
}

async fn read_html(response: reqwest::Response) -> Option<String> {
    let response = response.error_for_status().ok()?;
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("text/html");
    if !["html", "text", "json"].iter().any(|kind| content_type.contains(kind)) {
        return None;
    }
    if response.content_length().is_some_and(|length| length as usize > MAX_BYTES) {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    Some(decode(&bytes[..bytes.len().min(MAX_BYTES)]))
}

pub fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(error) if error.valid_up_to() + 4 >= bytes.len() => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        Err(_) => bytes.iter().map(|&byte| byte as char).collect(),
    }
}

impl Web {
    async fn wait_for_host(&self, host: &str, gap: Duration) -> bool {
        let slot = {
            let mut hosts = self.hosts.lock().unwrap();
            let now = Instant::now();
            let slot = hosts.get(host).copied().unwrap_or(now).max(now);
            if slot - now > MAX_QUEUE {
                return false;
            }
            hosts.insert(host.into(), slot + gap);
            slot
        };
        tokio::time::sleep_until(slot.into()).await;
        true
    }
}

pub fn matching_links(html: &str, base: &str, pattern: &str, want: &str) -> Vec<String> {
    let Ok(base) = Url::parse(base) else { return Vec::new() };
    let document = Html::parse_document(html);
    let selector = Selector::parse("a[href]").expect("selector");
    let wanted = crate::research::normalize(want);
    let wanted_words: Vec<&str> =
        wanted.split(' ').filter(|word| word.len() > 2).collect();
    let mut seen = HashSet::new();
    let mut scored: Vec<(usize, usize, String)> = document
        .select(&selector)
        .filter_map(|link| {
            let mut url = base.join(link.value().attr("href")?).ok()?;
            url.set_fragment(None);
            if url.query().is_some_and(|query| query.contains('=')) {
                url.set_query(None);
            }
            let text = link.text().collect::<String>();
            Some((url, text))
        })
        .filter(|(url, _)| url.host_str() == base.host_str())
        .map(|(url, text)| (url.to_string(), text))
        .filter(|(url, _)| {
            let rest = url.split_once(pattern).map_or("", |(_, rest)| rest);
            rest.chars().any(|character| character.is_ascii_digit())
                || rest.trim_matches('/').len() > 3
        })
        .filter(|(url, _)| fetchable(url) && seen.insert(url.clone()))
        .enumerate()
        .map(|(position, (url, text))| {
            let haystack = crate::research::normalize(&format!("{text} {url}"));
            let found =
                wanted_words.iter().filter(|word| haystack.contains(*word)).count();
            let extra = crate::research::normalize(&text)
                .split(' ')
                .filter(|word| word.len() > 2 && !wanted_words.contains(word))
                .count();
            (found * 10 - extra.min(found * 10), position, url)
        })
        .collect();
    scored.sort_by(|first, second| second.0.cmp(&first.0).then(first.1.cmp(&second.1)));
    scored.into_iter().map(|(_, _, url)| url).collect()
}

pub fn robots(text: &str) -> Robots {
    let mut robots = Robots::default();
    let mut applies = false;
    let mut in_agents = false;
    for line in text.split(['\n', '\r']) {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once(':') else { continue };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        if key == "user-agent" {
            let matches = value == "*";
            applies = if in_agents { applies || matches } else { matches };
            in_agents = true;
            continue;
        }
        in_agents = false;
        if !applies {
            continue;
        }
        if key == "disallow" && !value.is_empty() {
            robots.disallowed.push(value.to_string());
        }
        if let ("crawl-delay", Ok(seconds)) = (key.as_str(), value.parse::<f64>()) {
            robots.delay = Duration::from_secs_f64(seconds.clamp(0.0, 60.0));
        }
    }
    robots
}

pub fn blocks(rule: &str, path: &str) -> bool {
    let (rule, anchored) =
        rule.strip_suffix('$').map_or((rule, false), |rule| (rule, true));
    let mut parts = rule.split('*');
    let Some(mut rest) = path.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    for part in parts {
        let Some(found) = rest.find(part) else { return false };
        rest = &rest[found + part.len()..];
    }
    !anchored || rest.is_empty()
}
