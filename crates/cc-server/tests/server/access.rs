//! With a key that is made for each run: no key lies in this repository.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize, PublicKeyComponents};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use axum::routing::get;
use axum::{Json, Router};
use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use cc_server::{Access, Door};
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::rig::{CLIP, Rig};

struct Key {
    pair: KeyPair,
    public: Value,
}

fn text(bytes: &[u8]) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

fn key() -> Key {
    let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let parts = PublicKeyComponents::<Vec<u8>>::from(pair.public_key());
    let public = json!({ "kty": "RSA", "use": "sig", "alg": "RS256", "kid": "one",
        "n": text(&parts.n), "e": text(&parts.e) });
    Key { pair, public }
}

static CLOUDFLARE: LazyLock<Key> = LazyLock::new(key);
static STRANGER: LazyLock<Key> = LazyLock::new(key);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

pub struct Team {
    base: String,
    asked: Arc<AtomicUsize>,
}

pub async fn team() -> Team {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let certs = move || async move {
        count.fetch_add(1, Ordering::Relaxed);
        Json(json!({ "keys": [CLOUDFLARE.public] }))
    };
    let router = Router::new().route("/cdn-cgi/access/certs", get(certs));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Team { base, asked }
}

fn claims(team: &Team) -> Value {
    json!({ "iss": team.base, "aud": ["our-app"], "email": "manager@example.org",
        "iat": now() - 10, "nbf": now() - 10, "exp": now() + 600 })
}

/// What Cloudflare sends along for a person who has logged in.
pub fn token_of(team: &Team, email: &str) -> String {
    let mut claims = claims(team);
    claims["email"] = json!(email);
    sign(&claims, &CLOUDFLARE, "one")
}

fn sign(claims: &Value, key: &Key, id: &str) -> String {
    let head = json!({ "alg": "RS256", "typ": "JWT", "kid": id }).to_string();
    let signed = format!("{}.{}", text(head.as_bytes()), text(claims.to_string().as_bytes()));
    let mut signature = vec![0; key.pair.public_modulus_len()];
    let random = SystemRandom::new();
    key.pair.sign(&RSA_PKCS1_SHA256, &random, signed.as_bytes(), &mut signature).unwrap();
    format!("{signed}.{}", text(&signature))
}

async fn ask(rig: &Rig, path: &str, token: Option<&str>) -> (StatusCode, String) {
    let mut request = rig.http.get(format!("{}{path}", rig.base));
    if let Some(token) = token {
        request = request.header("Cf-Access-Jwt-Assertion", token);
    }
    let answer = request.send().await.unwrap();
    (answer.status(), answer.text().await.unwrap())
}

pub async fn rig(team: &Team) -> Rig {
    Rig::with(Door::Access(Access::new(&team.base, "our-app".into()).unwrap()), true).await
}

#[tokio::test]
async fn without_a_token_there_is_only_the_version() {
    let rig = rig(&team().await).await;
    let video = format!("/api/clips/{CLIP}/video");
    let one = format!("/api/clips/{CLIP}");
    let numbers = format!("{one}/statistics");
    let comments = format!("{one}/comments");
    let new = ["/api/statistics", &*numbers, &*comments];
    let paths = ["/", "/index.html", "/api/clips", "/api/changes", "/nothing", &*one, &*video];
    for path in paths.into_iter().chain(new) {
        assert_eq!(ask(&rig, path, None).await.0, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(ask(&rig, "/api/status", None).await.0, StatusCode::OK);
    for what in ["tiktok/publish", "notes", "comments/reply", "comments/looked"] {
        let press = format!("{}/api/clips/{CLIP}/{what}", rig.base);
        let answer = rig.http.post(press).json(&json!({})).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{what}");
    }
    // What anybody can write in a request is no login.
    let named = rig.http.get(format!("{}/api/clips", rig.base));
    let named = named.header("Cf-Access-Authenticated-User-Email", "manager@example.org");
    assert_eq!(named.send().await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_name_comes_from_the_token() {
    let team = team().await;
    let rig = rig(&team).await;
    let token = sign(&claims(&team), &CLOUDFLARE, "one");
    for _ in 0..3 {
        let (status, body) = ask(&rig, "/api/clips", Some(&token)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains(r#""who":"manager@example.org""#), "{body}");
    }
    assert_eq!(ask(&rig, "/", Some(&token)).await, (StatusCode::OK, "the page".into()));
    assert_eq!(team.asked.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_token_that_is_not_quite_right_is_refused() {
    let team = team().await;
    let rig = rig(&team).await;
    let with = |name: &str, value: Value| {
        let mut claims = claims(&team);
        claims[name] = value;
        sign(&claims, &CLOUDFLARE, "one")
    };
    let good = with("iat", json!(now()));
    let (head, rest) = good.split_once('.').unwrap();
    let (_, signature) = rest.split_once('.').unwrap();
    let other = text(claims(&team).to_string().as_bytes());
    let unsigned = text(br#"{"alg":"none","kid":"one"}"#);
    for (what, token) in [
        ("of another team", with("iss", json!("https://other.example"))),
        ("for another application", with("aud", json!(["other-app"]))),
        ("over", with("exp", json!(now() - 600))),
        ("not yet", with("nbf", json!(now() + 600))),
        ("of a machine", with("email", json!(""))),
        ("signed by a stranger", sign(&claims(&team), &STRANGER, "one")),
        ("with an unknown key", sign(&claims(&team), &STRANGER, "two")),
        ("changed", format!("{head}.{other}x.{signature}")),
        ("not signed", format!("{unsigned}.{other}.")),
        ("no token", "abc".into()),
    ] {
        assert_eq!(ask(&rig, "/api/clips", Some(&token)).await.0, StatusCode::FORBIDDEN, "{what}");
    }
    // An unknown key does not let a stranger make us ask Cloudflare without end.
    assert_eq!(team.asked.load(Ordering::Relaxed), 1);
    assert_eq!(ask(&rig, "/api/clips", Some(&good)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn cloudflare_that_does_not_answer_is_not_asked_without_end() {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let broken = move || async move {
        count.fetch_add(1, Ordering::Relaxed);
        StatusCode::BAD_GATEWAY
    };
    let router = Router::new().route("/cdn-cgi/access/certs", get(broken));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let team = Team { base, asked };
    let rig = rig(&team).await;
    let token = sign(&claims(&team), &CLOUDFLARE, "one");
    for _ in 0..5 {
        assert_eq!(ask(&rig, "/api/clips", Some(&token)).await.0, StatusCode::FORBIDDEN);
    }
    assert_eq!(team.asked.load(Ordering::Relaxed), 1);
}
