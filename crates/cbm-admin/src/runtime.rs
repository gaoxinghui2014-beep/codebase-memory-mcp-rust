//! Synchronous ↔ async bridge for the admin store.
//!
//! The MCP tools (stdio/CLI) run on a plain synchronous main loop while
//! `db-compat-sdk` (sea-orm) is async. Rather than picking a runtime based on
//! the caller's context (which panics if you `block_on` inside a tokio worker
//! thread), we own a **dedicated executor thread** with its own
//! `current_thread` runtime and submit jobs over a channel.
//!
//! [`run_async`] is safe to call from:
//!   - the sync stdio/CLI main loop,
//!   - async axum handlers (the job runs on the executor thread, not ours).

use std::future::Future;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

type Job = Box<dyn FnOnce(&'static tokio::runtime::Runtime) + Send>;

struct Executor {
    tx: Mutex<Sender<Job>>,
}

static EXECUTOR: OnceLock<Executor> = OnceLock::new();

fn global() -> &'static Executor {
    EXECUTOR.get_or_init(Executor::start)
}

impl Executor {
    fn start() -> Self {
        let (tx, rx): (Sender<Job>, Receiver<Job>) = mpsc::channel();
        // The runtime outlives the process (leaked on purpose): jobs are
        // `&'static Runtime` so closures need no lifetime bookkeeping.
        let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build cbm-admin db executor runtime"),
        ));
        std::thread::Builder::new()
            .name("cbm-admin-db".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job(rt);
                }
            })
            .expect("spawn cbm-admin db executor thread");
        Executor {
            tx: Mutex::new(tx),
        }
    }

    fn submit(&self, job: Job) {
        let tx = self.tx.lock().expect("db executor channel lock");
        tx.send(job).expect("cbm-admin db executor died");
    }
}

/// Run an async future to completion on the dedicated executor thread,
/// returning its output. The future must not borrow non-owned data — pass
/// clones/Arcs in (the store layer already does).
///
/// # Panics
/// Panics if the executor thread has died (fatal) or the future panicked.
pub fn run_async<F, T>(f: F) -> T
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (res_tx, res_rx) = mpsc::channel::<T>();
    let job: Job = Box::new(move |rt| {
        let out = rt.block_on(f);
        let _ = res_tx.send(out);
    });
    global().submit(job);
    res_rx
        .recv()
        .expect("cbm-admin db executor failed while running a job")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_async_returns_value() {
        let v = run_async(async { 6 * 7 });
        assert_eq!(v, 42);
    }

    #[test]
    fn run_async_works_from_inside_tokio() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let v = rt.block_on(async {
            // Simulates an axum handler context calling the sync facade.
            run_async(async { "inside tokio".to_string() })
        });
        assert_eq!(v, "inside tokio");
    }
}
