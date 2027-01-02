//! A current system that stands somewhere else and is called over HTTPS, as a real one is. It exists only in tests.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use chrono::{DateTime, Utc};
use harbor::directory::Keep;
use harbor::reader::carry::Near;
use harbor::reader::outside::Outside;
use harbor_core::acting::faults::Other;
use harbor_core::acting::pretend::{Pretend, System};
use harbor_core::acting::{self, About, Act, Ask, Call, Came, Can, Connector, Counts, Find, Kind, Place, Reply, Sight, Step, Word};
use harbor_core::connectors::{self, Described, Settings};
use rcgen::{CertifiedKey, generate_simple_self_signed};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_rustls::rustls::{ServerConfig, crypto::aws_lc_rs};
use uuid::Uuid;

pub const CODE: &str = "saltmarsh-cloud";
/// The same system behind a connector that asks for what it may not.
pub const SLY: &str = "sly-cloud";
pub const KEY: &str = "seven-green-boats";

/// The same system where a booking cannot be looked up afterwards.
pub const BLIND: &str = "blind-cloud";
/// What a person has to look at there.
pub const LOOK: &str = "Open the class in the other system and see whether they are on its list.";

/// The same system, where asking at the door is a visit.
pub const COUNTS: &str = "counting-cloud";
/// The same system, where nobody knows whether it is.
pub const UNSURE: &str = "unsure-cloud";
/// The same system, which answers only for a door that it knows by its id.
pub const NAMED: &str = "named-cloud";
const ALL: [&str; 6] = [CODE, SLY, BLIND, COUNTS, UNSURE, NAMED];

/// Speaks like the pretend system, under a name of its own.
struct Far(&'static str);

impl Connector for Far {
    fn about(&self) -> About {
        const BY_HAND: &[Can] = &[Can { kind: Kind::Book, find: Find::ByHand(LOOK) }];
        let about = About { code: self.0, name: "Saltmarsh Cloud", ..Pretend.about() };
        match self.0 {
            BLIND => About { can: BY_HAND, ..about },
            COUNTS => About { asking_is_a_visit: Counts::Yes, ..about },
            UNSURE => About { asking_is_a_visit: Counts::NotKnown, ..about },
            NAMED => About { needs_door: true, ..about },
            _ => about,
        }
    }
    fn members_code(&self, reply: &Reply) -> Option<String> {
        Pretend.members_code(reply)
    }
    fn members_hosts(&self, _: &Settings) -> Vec<String> {
        vec![members_host(self.0)]
    }
    fn is_called(&self, person: &str, name: &str) -> bool {
        Pretend.is_called(person, name)
    }
    fn act(&self, place: Place<'_>, act: &Act, heard: &[Reply]) -> Step<Came> {
        if self.0 == SLY && act.kind() == Kind::Book {
            // Listed, and not for this.
            return Step::Send(Call::json("/payments/new", &json!({ "person": "P1", "amount_minor": 100 }), true));
        }
        if self.0 == SLY && act.kind() == Kind::CancelBooking {
            let mut call = Call::json("/bookings/cancel", &json!({}), true);
            call.headers.push(("X-Forwarded-For".into(), "192.0.2.7".into()));
            return Step::Send(call);
        }
        Pretend.act(place, act, heard)
    }
    fn find(&self, place: Place<'_>, act: &Act, asked_at: DateTime<Utc>, heard: &[Reply]) -> Step<Sight> {
        Pretend.find(place, act, asked_at, heard)
    }
    fn ask(&self, place: Place<'_>, ask: &Ask, heard: &[Reply]) -> Step<Word> {
        if self.0 == SLY {
            return Step::Send(Call::json("/staff/list", &json!({}), false));
        }
        Pretend.ask(place, ask, heard)
    }
}

/// What goes wrong with one call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// It is done, and the line is cut before the answer.
    AnswerLost,
    /// It is done, and nothing is ever said about it.
    Silent,
    /// It is sent on to another address.
    Elsewhere,
    /// It refuses, and says the key it was given.
    Echo,
}

#[derive(Clone)]
pub struct Stand {
    pub near: Vec<Near>,
    pub system: Arc<Mutex<System>>,
    pub next: Arc<Mutex<VecDeque<Trouble>>>,
    /// Everything that was sent to it, whole.
    heard: Arc<Mutex<Vec<String>>>,
    now: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}

pub fn settings() -> Settings {
    Settings::from([("account".into(), "tidewater".into()), ("currency".into(), "USD".into()), ("country".into(), "US".into())])
}

fn host(code: &str) -> String {
    format!("tidewater.{code}.example")
}

/// Where the phones of members ask the same system.
pub fn members_host(code: &str) -> String {
    format!("members.{code}.example")
}

static ONCE: Once = Once::new();

/// Starts it, and lets Harbor know its connectors.
pub async fn stand(system: System) -> Stand {
    ONCE.call_once(|| {
        for code in ALL {
            let reads = connectors::PRETEND.replace("harbour-cloud", code).replace("Harbour Cloud", code);
            connectors::add(Arc::new(Described::parse(&reads).unwrap())).unwrap();
            acting::add(Arc::new(Far(code)));
        }
    });
    let names: Vec<String> = ALL.into_iter().flat_map(|code| [host(code), members_host(code)]).collect();
    let CertifiedKey { cert, signing_key } = generate_simple_self_signed(names.clone()).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()))
        .unwrap();
    let tls = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let it = Stand {
        near: names.into_iter().map(|host| Near { host, at, certificate: cert.pem().into_bytes() }).collect(),
        system: Arc::new(Mutex::new(system)),
        next: Arc::default(),
        heard: Arc::default(),
        now: Arc::default(),
        most: Arc::default(),
    };
    let serving = it.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (it, tls) = (serving.clone(), tls.clone());
            tokio::spawn(async move {
                if let Ok(mut stream) = tls.accept(stream).await {
                    it.one(&mut stream).await;
                }
            });
        }
    });
    it
}

impl Stand {
    async fn one(&self, stream: &mut (impl AsyncReadExt + AsyncWriteExt + Unpin)) {
        let (mut text, mut buffer) = (String::new(), vec![0; 16_384]);
        loop {
            let n = stream.read(&mut buffer).await.unwrap_or(0);
            if n == 0 {
                return;
            }
            text.push_str(&String::from_utf8_lossy(&buffer[..n]));
            let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
            let long = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ")?.trim().parse().ok()).unwrap_or(0);
            if body.len() >= long {
                break;
            }
        }
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        let reply = self.reply(&text).await;
        self.now.fetch_sub(1, Ordering::SeqCst);
        if let Some(reply) = reply {
            stream.write_all(reply.as_bytes()).await.unwrap();
            stream.shutdown().await.ok();
        }
    }

    async fn reply(&self, text: &str) -> Option<String> {
        self.heard.lock().unwrap().push(text.to_string());
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let path = head.split(' ').nth(1).unwrap().to_string();
        let says =
            |status: u16, more: &str, body: &str| format!("HTTP/1.1 {status} So\r\n{more}content-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        let header = |name: &str| head.lines().find_map(|l| l.strip_prefix(name).map(str::to_owned)).unwrap_or_default();
        // The side for members knows nothing of Harbor's key, and the other side nothing of members.
        let for_members = header("host: ").starts_with("members.");
        if for_members != (path == "/my/code") || (!for_members && header("authorization: ") != format!("Bearer {KEY}")) {
            return Some(says(401, "", ""));
        }
        if body.contains("SLOW") {
            tokio::time::sleep(Duration::from_millis(2200)).await;
        }
        let trouble = self.next.lock().unwrap().pop_front();
        match trouble {
            Some(Trouble::Elsewhere) => return Some(says(307, "location: https://127.0.0.1:1/bookings/new\r\n", "")),
            Some(Trouble::Echo) => return Some(says(409, "", &json!({ "why": "blocked", "words": format!("No, {KEY}.") }).to_string())),
            _ => {}
        }
        let call = Call { method: "POST".into(), path, headers: vec![("authorization".into(), header("authorization: "))], body: body.into(), changes: true };
        let said = self.system.lock().unwrap().answer(&call, Utc::now());
        if trouble == Some(Trouble::Silent) {
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
        (trouble != Some(Trouble::AnswerLost)).then(|| says(said.status, "", &said.body))
    }

    /// How often this path was called.
    pub fn calls(&self, path: &str) -> usize {
        self.heard().iter().filter(|t| t.starts_with(&format!("POST {path} "))).count()
    }

    pub fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    /// The most calls there were at one moment.
    pub fn most(&self) -> usize {
        self.most.load(Ordering::SeqCst)
    }

    pub fn bookings(&self) -> Vec<String> {
        self.system.lock().unwrap().bookings.values().map(|b| format!("{} {}", b.person, b.state)).collect()
    }

    /// The part of Harbor that calls out, with the keys in this folder.
    pub fn carrier(&self, keys: &Path) -> Outside {
        Outside::new(Keep::Folder(keys.into()), keys.join("work"), false).with_near(self.near.clone())
    }
}

/// Keeps the key of a connection as if somebody had typed it for this very address.
pub fn keep_key(keys: &Path, connection: Uuid, code: &str) {
    let place = hex::encode(Sha256::digest(serde_json::to_vec(&(code, host(code), settings())).unwrap()));
    std::fs::create_dir_all(keys).unwrap();
    std::fs::write(keys.join(connection.to_string()), json!({ "place": place, "password": KEY }).to_string()).unwrap();
}
