use crate::shelf::now;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{Mutex, MutexGuard, PoisonError},
};

const DAY: u64 = 86_400;
const HOUR: u64 = 3600;
const TOKEN_SECONDS: u64 = 900;
const EXITS_SECONDS: u64 = DAY;
/// About two million hashes: a second or two in a browser.
const BITS: u32 = 21;
const MAX_BITS: u32 = 26;
/// The puzzle doubles after every this many pages a network had read today.
const READS_PER_BIT: u32 = 5;
const READS_PER_NETWORK: u32 = 30;
const READS_PER_HOUR: u32 = 300;
const FACTS_PER_NETWORK: u32 = 100;
const FACTS_PER_TARGET: u32 = 20;
const FACTS_PER_HOUR: u32 = 500;
/// Cloudflare's mark for Tor, and for visitors it cannot place.
const REFUSED_COUNTRIES: [&str; 2] = ["T1", "XX"];

#[derive(Default)]
struct Counts {
    day: u64,
    hour: u64,
    /// Changes every day, so that editors cannot be followed for longer.
    salt: [u8; 32],
    reads: HashMap<String, u32>,
    facts: HashMap<String, u32>,
    targets: HashMap<String, u32>,
    hourly_reads: u32,
    hourly_facts: u32,
    used: HashMap<String, u64>,
}

#[derive(Default)]
struct Exits {
    read: u64,
    addresses: HashSet<IpAddr>,
}

pub struct Guard {
    key: [u8; 32],
    counts: Mutex<Counts>,
    exits: Mutex<Exits>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn random_bytes() -> [u8; 32] {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hash a browser looks for: its leading zero bits are the proof.
pub fn solution(token: &str, batch: &str, counter: u64) -> [u8; 32] {
    let work = hex(&Sha256::digest(format!("{token}{batch}")));
    Sha256::digest(format!("{work}:{counter}")).into()
}

fn zero_bits(hash: &[u8; 32]) -> u32 {
    let whole = hash.iter().take_while(|&&byte| byte == 0).count();
    whole as u32 * 8 + hash.get(whole).map_or(0, |byte| byte.leading_zeros())
}

impl Guard {
    pub fn new() -> Guard {
        Guard { key: random_bytes(), counts: Mutex::default(), exits: Mutex::default() }
    }

    pub fn know_exits(&self, lines: &[String]) {
        let addresses: HashSet<IpAddr> =
            lines.iter().filter_map(|line| line.trim().parse().ok()).collect();
        if !addresses.is_empty() {
            *locked(&self.exits) = Exits { read: now(), addresses };
        }
    }

    /// The network of a visitor, unless it is Tor or cannot be told.
    pub fn network(&self, address: &str, country: &str) -> Option<String> {
        if country.is_empty() || REFUSED_COUNTRIES.contains(&country) {
            return None;
        }
        let address: IpAddr = address.parse().ok()?;
        let address = address.to_canonical();
        let exits = locked(&self.exits);
        let is_current = exits.read + EXITS_SECONDS > now();
        if !is_current || exits.addresses.contains(&address) {
            return None;
        }
        Some(match address {
            IpAddr::V4(address) => {
                let [a, b, c, _] = address.octets();
                format!("{a}.{b}.{c}")
            }
            IpAddr::V6(address) => {
                let [a, b, c, ..] = address.segments();
                format!("{a:x}:{b:x}:{c:x}")
            }
        })
    }

    fn counts(&self) -> MutexGuard<'_, Counts> {
        let mut counts = locked(&self.counts);
        let now = now();
        if counts.day != now / DAY {
            let used = std::mem::take(&mut counts.used);
            let salt = random_bytes();
            *counts = Counts { day: now / DAY, salt, used, ..Counts::default() };
        }
        if counts.hour != now / HOUR {
            (counts.hour, counts.hourly_reads, counts.hourly_facts) = (now / HOUR, 0, 0);
            counts.used.retain(|_, expiry| *expiry > now);
        }
        counts
    }

    fn signature(&self, text: &str) -> Hmac<Sha256> {
        let mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("any length is a key");
        mac.chain_update(text)
    }

    /// A puzzle for one batch of one network.
    pub fn challenge(&self, network: &str) -> (String, u32) {
        let reads = self.counts().reads.get(network).copied().unwrap_or(0);
        let bits = (BITS + reads / READS_PER_BIT).min(MAX_BITS);
        let nonce = hex(&random_bytes()[..16]);
        let text = format!("{nonce}.{}.{bits}", now() + TOKEN_SECONDS);
        let signature = self.signature(&format!("{text}.{network}")).finalize();
        (format!("{text}.{}", hex(&signature.into_bytes())), bits)
    }

    /// Whether the token is ours, for this network, unused, current and solved.
    pub fn redeem(&self, network: &str, token: &str, hash: &[u8; 32]) -> bool {
        let parts: Vec<&str> = token.split('.').collect();
        let &[nonce, expiry, bits, signature] = parts.as_slice() else { return false };
        let text = format!("{nonce}.{expiry}.{bits}.{network}");
        let given = (0..signature.len() / 2).map(|at| {
            let digits = signature.get(at * 2..at * 2 + 2)?;
            u8::from_str_radix(digits, 16).ok()
        });
        let Some(given) = given.collect::<Option<Vec<u8>>>() else { return false };
        if self.signature(&text).verify_slice(&given).is_err() {
            return false;
        }
        let (Ok(expiry), Ok(bits)) = (expiry.parse::<u64>(), bits.parse::<u32>()) else {
            return false;
        };
        if expiry < now() || zero_bits(hash) < bits {
            return false;
        }
        self.counts().used.insert(nonce.to_string(), expiry).is_none()
    }

    pub fn may_read(&self, network: &str, pages: u32) -> bool {
        let mut counts = self.counts();
        let own = counts.reads.get(network).copied().unwrap_or(0) + pages;
        let all = counts.hourly_reads + pages;
        if own > READS_PER_NETWORK || all > READS_PER_HOUR {
            return false;
        }
        counts.hourly_reads = all;
        counts.reads.insert(network.to_string(), own);
        true
    }

    /// Counts one fact for each of `places`, or none if one has had enough.
    pub fn may_add(&self, network: &str, places: Vec<String>) -> bool {
        let mut counts = self.counts();
        let added = places.len() as u32;
        let own = counts.facts.get(network).copied().unwrap_or(0) + added;
        let all = counts.hourly_facts + added;
        let mut targets = counts.targets.clone();
        places.into_iter().for_each(|place| *targets.entry(place).or_default() += 1);
        let is_full = targets.values().any(|&count| count > FACTS_PER_TARGET);
        if own > FACTS_PER_NETWORK || all > FACTS_PER_HOUR || is_full {
            return false;
        }
        (counts.targets, counts.hourly_facts) = (targets, all);
        counts.facts.insert(network.to_string(), own);
        true
    }

    /// A name for a network that only lasts today and does not tell its address.
    pub fn editor(&self, network: &str) -> String {
        let salt = self.counts().salt;
        hex(&Sha256::new().chain_update(salt).chain_update(network).finalize()[..6])
    }
}

#[cfg(test)]
impl Guard {
    /// Solves a puzzle like the editor does.
    pub fn solve(token: &str, batch: &str, bits: u32) -> u64 {
        let solves = |&counter: &u64| zero_bits(&solution(token, batch, counter)) >= bits;
        (0..).find(solves).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> Guard {
        let guard = Guard::new();
        guard.know_exits(&["203.0.113.9".to_string()]);
        guard
    }

    #[test]
    fn tor_and_unknown_visitors_have_no_network() {
        let guard = guard();
        assert_eq!(guard.network("198.51.100.7", "DE").as_deref(), Some("198.51.100"));
        assert_eq!(
            guard.network("::ffff:198.51.100.7", "DE"),
            guard.network("198.51.100.8", "DE")
        );
        assert_eq!(guard.network("2001:db8:1:2::3", "DE").as_deref(), Some("2001:db8:1"));
        for (address, country) in [
            ("203.0.113.9", "DE"),
            ("::ffff:203.0.113.9", "DE"),
            ("198.51.100.7", "T1"),
            ("198.51.100.7", ""),
            ("", "DE"),
            ("198.51.100.7, 198.51.100.8", "DE"),
        ] {
            assert_eq!(guard.network(address, country), None, "{address} {country}");
        }
        assert_eq!(Guard::new().network("198.51.100.7", "DE"), None, "no list of exits");
    }

    #[test]
    fn puzzles_count_once_for_one_network_and_batch() {
        let guard = guard();
        let token = |network: &str| {
            let text = format!("00.{}.8", now() + 60);
            let signature = guard.signature(&format!("{text}.{network}")).finalize();
            format!("{text}.{}", hex(&signature.into_bytes()))
        };
        let token = token("a");
        let counter = Guard::solve(&token, "batch", 8);
        let hash = solution(&token, "batch", counter);
        assert!(!guard.redeem("b", &token, &hash), "another network");
        assert!(!guard.redeem("a", &token, &[255; 32]), "unsolved");
        assert!(!guard.redeem("a", &token.replace(".8.", ".0."), &hash), "made easier");
        assert!(!guard.redeem("a", "", &hash));
        assert!(guard.redeem("a", &token, &hash));
        assert!(!guard.redeem("a", &token, &hash), "used");
    }

    #[test]
    fn networks_pages_and_everyone_have_limits() {
        let guard = guard();
        assert_eq!(guard.challenge("a").1, BITS);
        assert!((0..READS_PER_NETWORK).all(|_| guard.may_read("a", 1)));
        assert!(!guard.may_read("a", 1) && guard.may_read("b", 1));
        assert_eq!(guard.challenge("a").1, MAX_BITS);

        let facts = |place: &str, count: u32| vec![place.to_string(); count as usize];
        assert!(guard.may_add("a", facts("work 1", FACTS_PER_TARGET)));
        assert!(!guard.may_add("b", facts("work 1", 1)), "the book has enough");
        assert!(guard.may_add("b", facts("work 2", 1)));
        let full = (3..7).all(|work| {
            guard.may_add("a", facts(&format!("work {work}"), FACTS_PER_TARGET))
        });
        assert!(full && !guard.may_add("a", facts("work 9", 1)));
    }
}
