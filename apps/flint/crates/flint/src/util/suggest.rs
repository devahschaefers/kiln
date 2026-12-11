//! Recipient suggestions: everyone the user has written to or heard from,
//! plus the system address book, matched against what is being typed in a
//! To field and ranked by how much the user deals with each address.
//!
//! Ranking = how well the text matches (whole-name or address prefix best,
//! a word of the name next, the domain or the middle of a word least) plus
//! relevance: mail sent to the address counts most, mail received from it
//! a little (having written at all counts extra), recent mail more than old,
//! and being in the address book helps.
//! Automated senders (no-reply and the like) never written to sink.

use flint_contacts::SystemContact;
use flint_core::Correspondent;
use std::collections::{HashMap, HashSet};

/// Suggestions shown at once
pub const SHOWN: usize = 6;

const DAY_MS: f64 = 86_400_000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Lowercased
    pub address: String,
    /// The address book's name, else the newest name seen on mail; may be empty
    pub name: String,
    pub sent: u32,
    pub received: u32,
    pub last_ms: i64,
    pub in_contacts: bool,
    /// Relevance before matching (see the module docs)
    score: f64,
    /// `name` lowercased, and its words
    name_lc: String,
    name_words: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct RecipientIndex {
    items: Vec<Candidate>,
}

/// Addresses machines send from, which nobody means to write to
fn looks_automated(address: &str) -> bool {
    let local = address.split('@').next().unwrap_or_default();
    const MARKERS: [&str; 12] = [
        "noreply", "no-reply", "no_reply", "donotreply", "do-not-reply", "notification", "mailer-daemon", "bounce",
        "postmaster", "newsletter", "updates", "alerts",
    ];
    MARKERS.iter().any(|m| local.contains(m))
}

fn relevance(sent: u32, received: u32, last_ms: i64, in_contacts: bool, now_ms: i64) -> f64 {
    let age_days = ((now_ms - last_ms).max(0) as f64) / DAY_MS;
    let mut score = 4.0 * (1.0 + sent as f64).ln() + (1.0 + received as f64).ln();
    if sent > 0 {
        // Written to even once: a person, not a mailing
        score += 2.0;
    }
    if last_ms > 0 {
        // Two points for mail today, about one at two months, fading out over the year
        score += 2.0 * (-age_days / 90.0).exp();
    }
    if in_contacts {
        score += 1.5;
    }
    if sent == 0 && !in_contacts {
        // Only ever heard from: someone may write to them, but less likely
        score *= 0.6;
    }
    score
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// How well one typed token matches a candidate: 1.0 at best, 0 for no match
fn token_quality(token: &str, c: &Candidate) -> f64 {
    let (local, domain) = c.address.split_once('@').unwrap_or((c.address.as_str(), ""));
    if c.name_lc.starts_with(token) || c.address.starts_with(token) {
        return 1.0;
    }
    if c.name_words.iter().any(|w| w.starts_with(token)) {
        return 0.9;
    }
    if words(local).iter().any(|w| w.starts_with(token)) {
        return 0.8;
    }
    // One letter only matches where a word starts; anything more may match a domain or inside a word
    if token.chars().count() < 2 {
        return 0.0;
    }
    if domain.starts_with(token) {
        return 0.5;
    }
    if c.name_lc.contains(token) || c.address.contains(token) {
        return 0.3;
    }
    0.0
}

impl RecipientIndex {
    /// Merge mail correspondents with the address book (one entry per
    /// address; the address book's name wins)
    pub fn build(correspondents: &[Correspondent], contacts: &[SystemContact], now_ms: i64) -> RecipientIndex {
        let mut by_address: HashMap<String, Candidate> = HashMap::new();
        let blank = |address: String| Candidate {
            address,
            name: String::new(),
            sent: 0,
            received: 0,
            last_ms: 0,
            in_contacts: false,
            score: 0.0,
            name_lc: String::new(),
            name_words: Vec::new(),
        };
        for c in correspondents {
            let address = c.address.trim().to_lowercase();
            if address.is_empty() {
                continue;
            }
            let entry = by_address.entry(address.clone()).or_insert_with(|| blank(address));
            entry.sent += c.sent;
            entry.received += c.received;
            entry.last_ms = entry.last_ms.max(c.last_ms);
            if entry.name.is_empty() {
                entry.name = c.name.clone();
            }
        }
        for person in contacts {
            for email in &person.emails {
                let address = email.trim().to_lowercase();
                if !address.contains('@') {
                    continue;
                }
                let entry = by_address.entry(address.clone()).or_insert_with(|| blank(address));
                entry.in_contacts = true;
                if !person.name.trim().is_empty() {
                    entry.name = person.name.trim().to_string();
                }
            }
        }
        let mut items: Vec<Candidate> = by_address
            .into_values()
            .map(|mut c| {
                c.score = relevance(c.sent, c.received, c.last_ms, c.in_contacts, now_ms);
                if c.sent == 0 && !c.in_contacts && looks_automated(&c.address) {
                    c.score *= 0.2;
                }
                c.name_lc = c.name.to_lowercase();
                c.name_words = words(&c.name_lc);
                c
            })
            .collect();
        // A stable order for equal scores (and for `suggest`'s sort to start from)
        items.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.address.cmp(&b.address)));
        RecipientIndex { items }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }


    /// The best `limit` matches for `query`, leaving out `exclude`
    /// (lowercased addresses already on the message). Every word typed must
    /// match; an empty query matches nothing.
    pub fn suggest(&self, query: &str, exclude: &HashSet<String>, limit: usize) -> Vec<Candidate> {
        let query = query.trim().to_lowercase();
        let tokens: Vec<&str> = query.split_whitespace().collect();
        if tokens.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(f64, &Candidate)> = self
            .items
            .iter()
            .filter(|c| !exclude.contains(&c.address))
            .filter_map(|c| {
                let quality = tokens.iter().map(|t| token_quality(t, c)).fold(f64::INFINITY, f64::min);
                (quality > 0.0).then_some((6.0 * quality + c.score, c))
            })
            .collect();
        hits.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.address.cmp(&b.1.address)));
        hits.into_iter().take(limit).map(|(_, c)| c.clone()).collect()
    }
}

/// The recipient being typed: the text after the last comma that is outside
/// quotes and angle brackets, trimmed, and where it starts in `text`
pub fn current_token(text: &str) -> (usize, &str) {
    let (mut in_quotes, mut in_angle) = (false, false);
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '<' if !in_quotes => in_angle = true,
            '>' if !in_quotes => in_angle = false,
            ',' | ';' if !in_quotes && !in_angle => start = i + ch.len_utf8(),
            _ => {}
        }
    }
    let rest = &text[start..];
    let lead = rest.len() - rest.trim_start().len();
    (start + lead, rest.trim())
}

/// `text` with the recipient being typed replaced by `formatted`, and a
/// ", " after it ready for the next one
pub fn accept_into(text: &str, formatted: &str) -> String {
    let (start, _) = current_token(text);
    let head = text[..start].trim_end();
    if head.is_empty() {
        format!("{formatted}, ")
    } else {
        format!("{head} {formatted}, ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn corr(address: &str, name: &str, sent: u32, received: u32, days_ago: i64) -> Correspondent {
        Correspondent {
            address: address.into(),
            name: name.into(),
            sent,
            received,
            last_ms: NOW - days_ago * 86_400_000,
        }
    }

    fn addrs(v: &[Candidate]) -> Vec<&str> {
        v.iter().map(|c| c.address.as_str()).collect()
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    #[test]
    fn people_written_to_outrank_people_only_heard_from() {
        let idx = RecipientIndex::build(
            &[
                corr("jane.news@shop.com", "Jane's Shop", 0, 40, 1),
                corr("jane@x.com", "Jane Doe", 12, 10, 3),
                corr("janet@y.com", "Janet", 1, 0, 200),
            ],
            &[],
            NOW,
        );
        assert_eq!(addrs(&idx.suggest("jan", &none(), 6)), vec!["jane@x.com", "janet@y.com", "jane.news@shop.com"]);
    }

    #[test]
    fn matches_names_by_word_and_addresses_by_prefix() {
        let idx = RecipientIndex::build(
            &[corr("p.raghavan@uni.edu", "Priya Raghavan", 3, 3, 10), corr("bob@raghavan.org", "", 0, 1, 10)],
            &[],
            NOW,
        );
        // Surname
        assert_eq!(addrs(&idx.suggest("ragh", &none(), 6))[0], "p.raghavan@uni.edu");
        // Address start
        assert_eq!(addrs(&idx.suggest("p.r", &none(), 6)), vec!["p.raghavan@uni.edu"]);
        // Every word must match
        assert_eq!(addrs(&idx.suggest("priya rag", &none(), 6)), vec!["p.raghavan@uni.edu"]);
        assert!(idx.suggest("priya zed", &none(), 6).is_empty());
        // The domain
        assert_eq!(addrs(&idx.suggest("uni", &none(), 6)), vec!["p.raghavan@uni.edu"]);
        // Case doesn't matter; nothing typed suggests nothing
        assert_eq!(idx.suggest("PRIYA", &none(), 6).len(), 1);
        assert!(idx.suggest("  ", &none(), 6).is_empty());
    }

    #[test]
    fn a_prefix_beats_the_middle_of_a_word_unless_the_gap_in_use_is_large() {
        let idx = RecipientIndex::build(&[corr("anna@x.com", "Anna", 0, 1, 30), corr("hannah@x.com", "Hannah", 0, 1, 30)], &[], NOW);
        assert_eq!(addrs(&idx.suggest("ann", &none(), 6)), vec!["anna@x.com", "hannah@x.com"]);
        // A single letter matches word starts only
        assert_eq!(addrs(&idx.suggest("h", &none(), 6)), vec!["hannah@x.com"]);
        assert_eq!(addrs(&idx.suggest("x", &none(), 6)), Vec::<&str>::new());
    }

    #[test]
    fn the_address_book_adds_people_and_names() {
        let contacts = vec![
            SystemContact { name: "Mom".into(), emails: vec!["Linda@Home.net".into(), "linda@work.com".into()] },
            SystemContact { name: "Zed Zimmer".into(), emails: vec!["zed@z.com".into()] },
        ];
        let idx = RecipientIndex::build(&[corr("linda@home.net", "Linda Smith", 5, 5, 2)], &contacts, NOW);
        assert_eq!(idx.len(), 3);
        let mom = idx.suggest("mom", &none(), 6);
        // Both of Mom's addresses, the one written to first, under the address book's name
        assert_eq!(addrs(&mom), vec!["linda@home.net", "linda@work.com"]);
        assert_eq!(mom[0].name, "Mom");
        assert!(mom[0].in_contacts);
        // Someone only in the address book is still found
        assert_eq!(addrs(&idx.suggest("zim", &none(), 6)), vec!["zed@z.com"]);
    }

    #[test]
    fn automated_senders_sink_and_recipients_already_added_are_left_out() {
        let idx = RecipientIndex::build(
            &[corr("noreply@github.com", "GitHub", 0, 300, 0), corr("gina@x.com", "Gina", 0, 2, 60)],
            &[],
            NOW,
        );
        assert_eq!(addrs(&idx.suggest("gi", &none(), 6)), vec!["gina@x.com", "noreply@github.com"]);
        let added: HashSet<String> = ["gina@x.com".to_string()].into();
        assert_eq!(addrs(&idx.suggest("gi", &added, 6)), vec!["noreply@github.com"]);
        assert_eq!(idx.suggest("gi", &none(), 1).len(), 1);
    }

    #[test]
    fn recent_mail_breaks_ties() {
        let idx = RecipientIndex::build(&[corr("sam.old@x.com", "Sam Old", 2, 0, 700), corr("sam.new@x.com", "Sam New", 2, 0, 1)], &[], NOW);
        assert_eq!(addrs(&idx.suggest("sam", &none(), 6)), vec!["sam.new@x.com", "sam.old@x.com"]);
    }

    #[test]
    fn the_token_is_whatever_follows_the_last_separator() {
        assert_eq!(current_token(""), (0, ""));
        assert_eq!(current_token("jo"), (0, "jo"));
        assert_eq!(current_token("a@b.com, jo"), (9, "jo"));
        assert_eq!(current_token("a@b.com;  jo "), (10, "jo"));
        // Commas inside quotes or brackets don't split
        assert_eq!(current_token("\"Doe, Jane\" <j@d.com>").1, "\"Doe, Jane\" <j@d.com>");
        assert_eq!(current_token("a@b.com, ").1, "");
    }

    #[test]
    fn accepting_replaces_the_token_and_readies_the_next() {
        assert_eq!(accept_into("jo", "Jo Lee <jo@x.com>"), "Jo Lee <jo@x.com>, ");
        assert_eq!(accept_into("a@b.com, jo", "Jo Lee <jo@x.com>"), "a@b.com, Jo Lee <jo@x.com>, ");
        assert_eq!(accept_into("a@b.com,jo", "jo@x.com"), "a@b.com, jo@x.com, ");
    }
}
