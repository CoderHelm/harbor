//! Harbor tells a provider that it has a notice before anybody can read it, so from then on it must not be lost.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::LazyLock;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use chrono::{TimeDelta, Utc};
use harbor::billing::payments::{Heard, tell};
use harbor::billing::provider::{Answer, Ask, Keys, What};
use harbor::files::Files;
use hmac::{KeyInit, Mac};
use serde_json::json;
use uuid::{NoContext, Timestamp, Uuid};

/// The accounts of one club all have the same id here.
const ACCOUNT: Uuid = Uuid::from_u128(7);
static RIGHT: LazyLock<String> = LazyLock::new(|| Uuid::now_v7().to_string());
static WRONG: LazyLock<String> = LazyLock::new(|| Uuid::now_v7().to_string());

fn files() -> Files {
    Files::Folder(tempfile::tempdir().unwrap().keep())
}

fn keys(notice_secret: &str) -> HashMap<String, Keys> {
    HashMap::from([("tidewater".to_string(), Keys { api_key: "sk_test_1".into(), notice_secret: notice_secret.into(), ..Keys::default() })])
}

/// A notice that Stripe signed and Harbor was given so long ago, in its place in the bucket.
async fn came(files: &Files, name: &str, ago: TimeDelta) -> String {
    let at = (Utc::now() - ago).timestamp();
    let body = json!({ "id": name, "type": "customer.created", "data": { "object": {} } }).to_string();
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(RIGHT.as_bytes()).unwrap();
    mac.update(format!("{at}.{body}").as_bytes());
    let headers = HashMap::from([("stripe-signature".to_string(), format!("t={at},v1={}", hex::encode(mac.finalize().into_bytes())))]);
    let ask = Ask {
        id: Uuid::new_v7(Timestamp::from_unix(NoContext, at.unsigned_abs(), 0)),
        provider_account: ACCOUNT,
        provider: "stripe".into(),
        key_name: "tidewater".into(),
        settings: json!({}),
        what: What::Notice { headers, body: BASE64_STANDARD.encode(body) },
    };
    let key = format!("payments/asks/{}.json", ask.id);
    files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
    key
}

/// The names of the notices that were read, as they wait to be written down.
async fn read(files: &Files) -> Vec<String> {
    let mut out = Vec::new();
    for answer in files.list("payments/answers").await.unwrap() {
        let h: Heard = serde_json::from_slice(&files.get(&answer).await.unwrap().unwrap()).unwrap();
        if let Answer::Notices(all) = h.said {
            out.extend(all.into_iter().map(|n| n.id));
        }
    }
    out.sort();
    out
}

async fn waiting(files: &Files) -> Vec<String> {
    files.list("payments/asks").await.unwrap()
}

#[tokio::test]
async fn a_notice_that_harbor_reads_late_is_no_older_for_it() {
    for ago in [TimeDelta::minutes(6), TimeDelta::hours(5), TimeDelta::days(14)] {
        let files = files();
        let key = came(&files, "evt_late", ago).await;
        tell(&files, &keys(&RIGHT), &key).await.unwrap();
        assert_eq!(read(&files).await, ["evt_late"], "{ago}");
    }
}

#[tokio::test]
async fn a_signature_that_was_old_when_it_came_is_still_refused() {
    let files = files();
    let key = came(&files, "evt_old", TimeDelta::minutes(6)).await;
    let mut ask: Ask = serde_json::from_slice(&files.get(&key).await.unwrap().unwrap()).unwrap();
    ask.id = Uuid::now_v7();
    let key = format!("payments/asks/{}.json", ask.id);
    files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
    tell(&files, &keys(&RIGHT), &key).await.unwrap();
    assert!(read(&files).await.is_empty());
}

#[tokio::test]
async fn notices_from_days_with_a_wrong_key_are_read_once_the_key_is_right() {
    for before in [keys(&WRONG), HashMap::new()] {
        let files = files();
        for (name, days) in [("evt_1", 3), ("evt_2", 2), ("evt_3", 1)] {
            let key = came(&files, name, TimeDelta::days(days)).await;
            tell(&files, &before, &key).await.unwrap();
        }
        assert!(read(&files).await.is_empty() && waiting(&files).await.is_empty());

        // Whatever is asked next finds out that there is another key.
        let next = came(&files, "evt_4", TimeDelta::zero()).await;
        tell(&files, &keys(&RIGHT), &next).await.unwrap();
        let back = waiting(&files).await;
        assert_eq!(back.len(), 3);
        // The function stopped right after it had put one back, so that one is there twice.
        let twice = files.get(&back[0]).await.unwrap().unwrap();
        for key in &back {
            tell(&files, &keys(&RIGHT), key).await.unwrap();
        }
        assert_eq!(read(&files).await, ["evt_1", "evt_2", "evt_3", "evt_4"]);
        files.put(&back[0], twice).await.unwrap();
        tell(&files, &keys(&RIGHT), &back[0]).await.unwrap();
        let mut all = read(&files).await;
        all.dedup();
        assert_eq!(all, ["evt_1", "evt_2", "evt_3", "evt_4"]);
        assert!(waiting(&files).await.is_empty() && files.list("notices/unread").await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn notices_from_before_the_name_of_the_keys_was_put_right_are_read() {
    let files = files();
    let key = came(&files, "evt_1", TimeDelta::days(1)).await;
    tell(&files, &HashMap::from([("tide".to_string(), keys(&RIGHT)["tidewater"].clone())]), &key).await.unwrap();
    assert!(waiting(&files).await.is_empty());
    // The club was looking for its keys under the wrong name.
    let ask = |account| Ask {
        id: Uuid::now_v7(),
        provider_account: account,
        provider: "stripe".into(),
        key_name: "tide".into(),
        settings: json!({}),
        what: What::Notice { headers: HashMap::new(), body: String::new() },
    };
    let right = HashMap::from([("tide".to_string(), keys(&RIGHT)["tidewater"].clone())]);
    for (account, comes) in [(Uuid::from_u128(8), 0), (ACCOUNT, 1)] {
        let ask = ask(account);
        let key = format!("payments/asks/{}.json", ask.id);
        files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        tell(&files, &right, &key).await.unwrap();
        assert_eq!(waiting(&files).await.len(), comes, "only an account's own notices follow it to another name");
    }
    tell(&files, &right, &waiting(&files).await[0]).await.unwrap();
    assert_eq!(read(&files).await, ["evt_1"]);
}

#[tokio::test]
async fn a_made_up_notice_is_not_read_again_and_again() {
    let files = files();
    let key = came(&files, "evt_1", TimeDelta::zero()).await;
    tell(&files, &keys(&WRONG), &key).await.unwrap();
    for n in 0..3 {
        let next = came(&files, &format!("evt_next_{n}"), TimeDelta::zero()).await;
        tell(&files, &keys(&WRONG), &next).await.unwrap();
        assert!(waiting(&files).await.is_empty());
    }
    assert_eq!(files.list("notices/unread").await.unwrap().len(), 4);
}

#[tokio::test]
async fn no_key_can_be_told_from_what_is_kept() {
    let files = files();
    let key = came(&files, "evt_1", TimeDelta::zero()).await;
    tell(&files, &keys(&WRONG), &key).await.unwrap();
    for file in files.list("notices").await.unwrap() {
        let text = String::from_utf8(files.get(&file).await.unwrap().unwrap()).unwrap();
        assert!(!format!("{file}{text}").contains(WRONG.as_str()) && !text.contains("sk_test_1"), "{file}");
    }
}
