//! How long somebody waits for a payment provider, and what becomes of a question after that.
//!
//! A provider can take minutes to answer. Whoever pressed a button hears after some seconds how it stands, and the question
//! is asked to its end without them. A server that is stopped waits a while for the questions that are still open.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::app::App;
use crate::error::{Error, Result};

/// With what comes before and after it, a person has an answer within ten seconds.
const A_PERSON_WAITS: Duration = Duration::from_secs(8);

/// Longer than a provider is given for one answer.
pub const ENDS_WITHIN: Duration = Duration::from_secs(50);

tokio::task_local! {
    static UNTIL: Instant;
    /// Set for a question that is being asked, and for what follows from its answer.
    static ASKS: ();
}

/// What this program is asking providers at the moment.
#[derive(Clone)]
pub struct Asking {
    /// How long a request waits for a provider.
    at_most: Duration,
    open: Arc<watch::Sender<usize>>,
    ended: Arc<AtomicBool>,
}

impl Default for Asking {
    fn default() -> Self {
        Self::answers_within(A_PERSON_WAITS)
    }
}

/// One question that is being asked, until this is dropped.
pub struct Open(Arc<watch::Sender<usize>>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

impl Asking {
    /// With another time that a request waits for a provider.
    pub fn answers_within(at_most: Duration) -> Self {
        Self { at_most, open: Arc::new(watch::Sender::new(0)), ended: Arc::default() }
    }

    /// Counts a question that is about to be asked. Once the server is stopping, only what follows from an open one is.
    pub fn begin(&self) -> Result<Open> {
        self.open.send_modify(|n| *n += 1);
        let open = Open(self.open.clone());
        if self.ended.load(Ordering::SeqCst) && ASKS.try_with(|()| ()).is_err() {
            return Err(Error::because(503, "busy", "Harbor is being restarted. Try again in a moment."));
        }
        Ok(open)
    }

    pub fn open(&self) -> usize {
        *self.open.borrow()
    }

    /// Lets no new question begin and waits for the ones that are open. Gives back how many were still open at the end.
    pub async fn end(&self, within: Duration) -> usize {
        self.ended.store(true, Ordering::SeqCst);
        let mut open = self.open.subscribe();
        tokio::time::timeout(within, open.wait_for(|n| *n == 0)).await.ok();
        self.open()
    }
}

/// Asks, with everything that follows from the answer.
pub(crate) async fn asks<T>(work: impl Future<Output = T>) -> T {
    ASKS.scope((), work).await
}

/// Until when the request that is being answered may wait for a provider. None for work that nobody waits for.
pub(crate) fn until() -> Option<Instant> {
    UNTIL.try_with(|until| *until).ok()
}

/// Waits for what is being done, as long as this request may. None when it has to answer before.
pub(crate) async fn wait_for<T>(work: impl Future<Output = T>) -> Option<T> {
    match until() {
        Some(until) => tokio::time::timeout_at(until, work).await.ok(),
        None => Some(work.await),
    }
}

/// Stands before every route.
pub async fn in_time(State(app): State<App>, request: Request, next: Next) -> Response {
    UNTIL.scope(Instant::now() + app.asking.at_most, next.run(request)).await
}
