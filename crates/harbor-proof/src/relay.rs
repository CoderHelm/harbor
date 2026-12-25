//! Stands between Harbor and its database, counts the statements, and cuts the power at one of
//! them: before the database gets it, or after it was done and before Harbor hears so.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Result, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    Before(u64),
    After(u64),
    /// Once the next transaction is saved, and before Harbor hears so.
    AfterCommit,
}

/// How many places of some work the power is cut at. The nightly job asks for all of them.
pub fn places() -> u64 {
    std::env::var("PROOF_PLACES").ok().and_then(|p| p.parse().ok()).unwrap_or(12)
}

struct Shared {
    server: String,
    statements: AtomicU64,
    cut: Mutex<Option<Cut>>,
    /// What the power last went off at.
    fell: Mutex<String>,
    /// True once the power is off. Nothing passes until it is on again.
    off: watch::Sender<bool>,
}

pub struct Relay {
    pub address: SocketAddr,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// One message with its type. The first of a connection has none.
async fn message(from: &mut (impl AsyncRead + Unpin), first: bool) -> Result<(u8, Vec<u8>)> {
    let kind = if first { 0 } else { from.read_u8().await? };
    let length = from.read_u32().await?;
    ensure!((4..=1 << 30).contains(&length), "this is not the database's language");
    let mut bytes = if first { Vec::new() } else { vec![kind] };
    bytes.extend(length.to_be_bytes());
    let start = bytes.len();
    bytes.resize(start + length as usize - 4, 0);
    from.read_exact(&mut bytes[start..]).await?;
    Ok((kind, bytes))
}

/// Says what a side of a connection ends with, which its endless loop does not.
fn until_closed<F: Future<Output = Result<()>>>(side: F) -> F {
    side
}

impl Shared {
    fn cut(&self) -> Option<Cut> {
        *self.cut.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn falls(&self, at: Cut, statement: u64) {
        *self.fell.lock().unwrap_or_else(PoisonError::into_inner) = format!("{at:?}, which was statement {statement}");
    }

    async fn pass(self: Arc<Self>, harbor: TcpStream) -> Result<()> {
        let server = TcpStream::connect(&self.server).await?;
        harbor.set_nodelay(true)?;
        server.set_nodelay(true)?;
        let (mut from_harbor, mut to_harbor) = harbor.into_split();
        let (mut from_server, mut to_server) = server.into_split();
        // Set when this connection sent the statement whose answer is lost.
        let (lose, lost) = watch::channel(false);
        let asks = until_closed(async {
            let mut first = true;
            loop {
                let (kind, bytes) = message(&mut from_harbor, first).await?;
                first = false;
                // A plain query, or the execution of a prepared one.
                if matches!(kind, b'Q' | b'E') {
                    let saves = kind == b'Q' && bytes[5..].starts_with(b"COMMIT");
                    let n = self.statements.fetch_add(1, Ordering::SeqCst) + 1;
                    match self.cut() {
                        Some(cut @ Cut::Before(at)) if at == n => {
                            self.falls(cut, n);
                            self.off.send_replace(true);
                        }
                        Some(cut @ Cut::After(at)) if at == n => {
                            self.falls(cut, n);
                            lose.send_replace(true);
                        }
                        Some(cut @ Cut::AfterCommit) if saves => {
                            self.falls(cut, n);
                            lose.send_replace(true);
                        }
                        _ => {}
                    }
                }
                if *self.off.borrow() {
                    std::future::pending::<()>().await;
                }
                to_server.write_all(&bytes).await?;
            }
        });
        let answers = until_closed(async {
            loop {
                let (kind, bytes) = message(&mut from_server, false).await?;
                if *lost.borrow() {
                    // The database is ready again, so whatever it was is done.
                    if kind == b'Z' {
                        self.off.send_replace(true);
                    }
                    continue;
                }
                if *self.off.borrow() {
                    std::future::pending::<()>().await;
                }
                to_harbor.write_all(&bytes).await?;
            }
        });
        // The programs that were cut off are gone, and the database lets go of what they held.
        let mut power = self.off.subscribe();
        let over = until_closed(async {
            power.wait_for(|off| *off).await?;
            power.wait_for(|off| !*off).await?;
            Ok(())
        });
        tokio::select! { ended = asks => ended, ended = answers => ended, ended = over => ended }
    }
}

impl Relay {
    pub async fn open(server: String) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let shared = Arc::new(Shared { server, statements: AtomicU64::new(0), cut: Mutex::new(None), fell: Mutex::default(), off: watch::Sender::new(false) });
        let mine = shared.clone();
        let task = tokio::spawn(async move {
            while let Ok((harbor, _)) = listener.accept().await {
                // A connection ends when either side goes, which is no fault here.
                tokio::spawn(mine.clone().pass(harbor));
            }
        });
        Ok(Self { address, shared, task })
    }

    /// Statements so far, from every Harbor on this database.
    pub fn statements(&self) -> u64 {
        self.shared.statements.load(Ordering::SeqCst)
    }

    /// Cuts the power this many statements from now.
    pub fn cut(&self, cut: Option<Cut>) {
        let from = self.statements();
        let at = cut.map(|c| match c {
            Cut::Before(n) => Cut::Before(from + n),
            Cut::After(n) => Cut::After(from + n),
            Cut::AfterCommit => Cut::AfterCommit,
        });
        *self.shared.cut.lock().unwrap_or_else(PoisonError::into_inner) = at;
    }

    /// What it last cut off, what it is told to cut off, whether the power is off, and how many statements went through.
    pub fn stands(&self) -> String {
        let fell = self.shared.fell.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let last = if fell.is_empty() { "nothing" } else { &fell };
        format!("{last}. Told to cut: {:?}. The power is off: {}. Statements so far: {}", self.shared.cut(), *self.shared.off.borrow(), self.statements())
    }

    /// Whether the power went off within this time.
    pub async fn went_off(&self, within: Duration) -> bool {
        tokio::time::timeout(within, self.shared.off.subscribe().wait_for(|off| *off)).await.is_ok()
    }

    /// Lets statements through again, once the programs that were cut off are gone.
    pub fn on(&self) {
        self.cut(None);
        self.shared.off.send_replace(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(kind: u8, text: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend((text.len() as u32 + 4).to_be_bytes());
        out.extend(text);
        out
    }

    /// A database that says it is ready after each statement, and tells which ones it got.
    async fn database() -> (String, tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (got, all) = tokio::sync::mpsc::unbounded_channel();
        let address = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut c, _) = listener.accept().await.unwrap();
            message(&mut c, true).await.unwrap();
            while let Ok((_, bytes)) = message(&mut c, false).await {
                got.send(bytes[5..].to_vec()).unwrap();
                c.write_all(&said(b'Z', b"I")).await.unwrap();
            }
        });
        (address, all)
    }

    async fn harbor(relay: &Relay) -> TcpStream {
        let mut c = TcpStream::connect(relay.address).await.unwrap();
        c.write_all(&[0, 0, 0, 8, 0, 3, 0, 0]).await.unwrap();
        c
    }

    const SOON: Duration = Duration::from_millis(300);

    #[tokio::test]
    async fn the_power_goes_before_a_statement_arrives() {
        let (address, mut got) = database().await;
        let relay = Relay::open(address).await.unwrap();
        let mut c = harbor(&relay).await;
        relay.cut(Some(Cut::Before(2)));
        c.write_all(&said(b'Q', b"one")).await.unwrap();
        assert_eq!(message(&mut c, false).await.unwrap().0, b'Z');
        c.write_all(&said(b'Q', b"two")).await.unwrap();
        assert!(relay.went_off(Duration::from_secs(5)).await);
        assert_eq!(got.recv().await.unwrap(), b"one");
        assert!(tokio::time::timeout(SOON, got.recv()).await.is_err(), "the second one arrived");
        assert_eq!(relay.statements(), 2);
        drop(c);
        relay.on();
        let closed = tokio::time::timeout(Duration::from_secs(5), got.recv()).await;
        assert!(matches!(closed, Ok(None)), "the database still waits for a program that is gone");
    }

    #[tokio::test]
    async fn the_power_goes_after_a_statement_is_done_and_before_its_answer() {
        let (address, mut got) = database().await;
        let relay = Relay::open(address).await.unwrap();
        let mut c = harbor(&relay).await;
        relay.cut(Some(Cut::After(1)));
        c.write_all(&said(b'Q', b"COMMIT")).await.unwrap();
        assert!(relay.went_off(Duration::from_secs(5)).await);
        assert_eq!(got.recv().await.unwrap(), b"COMMIT");
        assert!(tokio::time::timeout(SOON, message(&mut c, false)).await.is_err(), "the answer arrived");
    }

    #[tokio::test]
    async fn the_power_goes_once_a_transaction_is_saved() {
        let (address, mut got) = database().await;
        let relay = Relay::open(address).await.unwrap();
        let mut c = harbor(&relay).await;
        relay.cut(Some(Cut::AfterCommit));
        c.write_all(&said(b'Q', b"BEGIN")).await.unwrap();
        assert_eq!(message(&mut c, false).await.unwrap().0, b'Z');
        c.write_all(&said(b'Q', b"COMMIT")).await.unwrap();
        assert!(relay.went_off(Duration::from_secs(5)).await);
        assert_eq!((got.recv().await.unwrap(), got.recv().await.unwrap()), (b"BEGIN".to_vec(), b"COMMIT".to_vec()));
        assert!(tokio::time::timeout(SOON, message(&mut c, false)).await.is_err(), "the answer arrived");
    }
}
