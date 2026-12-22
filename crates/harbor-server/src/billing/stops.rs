//! Places where a test can stop the program dead, as a power cut would: the work is dropped
//! there and then, and nothing after it runs. Outside a test these do nothing.

use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::Notify;

struct Stop {
    left: AtomicUsize,
    reached: Notify,
}

tokio::task_local! {
    static STOP: std::sync::Arc<Stop>;
}

/// A place the program could die.
pub async fn here() {
    let Ok(stop) = STOP.try_with(Clone::clone) else { return };
    if stop.left.fetch_sub(1, Ordering::SeqCst) == 1 {
        stop.reached.notify_one();
        std::future::pending::<()>().await;
    }
}

/// Runs the work until it has passed `after` of these places, and drops it at that one.
/// None when it died, and its answer when it finished first.
pub async fn run<T>(after: usize, work: impl Future<Output = T>) -> Option<T> {
    let stop = std::sync::Arc::new(Stop { left: AtomicUsize::new(after), reached: Notify::new() });
    tokio::select! {
        done = STOP.scope(stop.clone(), work) => Some(done),
        () = stop.reached.notified() => None,
    }
}
