use std::sync::{Mutex, PoisonError};

/// How much of an answer is kept.
const LONGEST: usize = 600;

/// Where a secret stands after its name, in an address, a form or JSON.
const NAMES: [&str; 8] = [
    "access_token",
    "refresh_token",
    "client_secret",
    "client_key",
    "input_token",
    "upload_token",
    "upload_id",
    "code_verifier",
];

/// What must not get into the database, a log or the page. Everything a service says goes through
/// [`Secrets::clean`] before anybody sees it.
#[derive(Default)]
pub struct Secrets(Mutex<Vec<String>>);

impl Secrets {
    pub fn add(&self, secret: &str) {
        // A shorter one is none, and would take pieces out of ordinary words.
        if secret.len() >= 6 {
            let encoded: String = reqwest::Url::parse_with_params("http://x/", [("x", secret)])
                .ok()
                .and_then(|url| url.query().map(|query| query[2..].to_owned()))
                .unwrap_or_default();
            let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            all.extend([secret.replace('/', "\\/"), encoded, secret.to_owned()]);
            // A long one may have a short one in it.
            all.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        }
    }

    pub fn clean(&self, told: &str) -> String {
        let mut told = told.to_owned();
        for secret in self.0.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            if !secret.is_empty() {
                told = told.replace(secret, "***");
            }
        }
        for name in NAMES {
            told = without_value(&told, name);
        }
        // Cut only now: half a secret would not be known any more.
        without_queries(&told).chars().take(LONGEST).collect()
    }
}

fn ends(letter: char) -> bool {
    letter.is_whitespace() || matches!(letter, '"' | '\'' | '<' | '>' | '&' | ',' | '}' | '\\')
}

/// `name=secret` and `"name": "secret"`.
fn without_value(told: &str, name: &str) -> String {
    let mut clean = String::new();
    let mut rest = told;
    while let Some(at) = rest.find(name) {
        let (before, after) = rest.split_at(at + name.len());
        clean.push_str(before);
        let value = after.trim_start_matches(['"', '\\', ' ', ':', '=']);
        let between = &after[..after.len() - value.len()];
        clean.push_str(between);
        rest = value;
        if between.contains([':', '=']) {
            let end = value.find(ends).unwrap_or(value.len());
            if end > 0 {
                clean.push_str("***");
            }
            rest = &value[end..];
        }
    }
    clean + rest
}

/// What follows the `?` of an address may be a session.
fn without_queries(told: &str) -> String {
    let mut clean = String::new();
    let mut rest = told;
    while let Some(at) = rest.find("http") {
        let (before, address) = rest.split_at(at);
        clean.push_str(before);
        let end = address.find(|l: char| l.is_whitespace() || matches!(l, '"' | '\'' | '<' | '>'));
        let (address, after) = address.split_at(end.unwrap_or(address.len()));
        match address.split_once('?') {
            Some((place, _)) => {
                clean.push_str(place);
                clean.push_str("?***");
            }
            None => clean.push_str(address),
        }
        rest = after;
    }
    clean + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_taken_out_however_it_is_written() {
        let secrets = Secrets::default();
        secrets.add("1//ab+cd|ef");
        for told in [
            "1//ab+cd|ef",
            "a 1//ab+cd|ef b",
            r#"{"x":"1\/\/ab+cd|ef"}"#,
            "x=1%2F%2Fab%2Bcd%7Cef&y",
        ] {
            let clean = secrets.clean(told);
            assert!(clean.contains("***") && !clean.contains("cd"), "{clean}");
        }
    }

    #[test]
    fn a_secret_that_we_do_not_know_is_found_by_its_name() {
        let secrets = Secrets::default();
        let told = r#"{"refresh_token": "abc", "error": "x", "a": "client_secret=def&b=1"}"#;
        assert_eq!(
            secrets.clean(told),
            r#"{"refresh_token": "***", "error": "x", "a": "client_secret=***&b=1"}"#
        );
        assert_eq!(secrets.clean("no access_token here"), "no access_token here");
    }

    #[test]
    fn an_address_loses_its_query() {
        let clean =
            Secrets::default().clean(r#"{"u":"https://a.example/b?s=1&t=2","v":"http://c/d"}"#);
        assert_eq!(clean, r#"{"u":"https://a.example/b?***","v":"http://c/d"}"#);
    }

    #[test]
    fn a_secret_at_the_cut_does_not_stay_in_half() {
        let secrets = Secrets::default();
        secrets.add("SECRETSECRET");
        let clean = secrets.clean(&format!("{}SECRETSECRET", "x".repeat(LONGEST - 5)));
        assert!(!clean.contains("SEC") && clean.chars().count() <= LONGEST);
    }
}
