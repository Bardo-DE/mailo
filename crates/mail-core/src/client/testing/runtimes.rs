//! The runtimes a test hands a client: the program's one runtime is `mail_os::process`'s, which a
//! test of the window never reaches, so a test makes its own here. The client starts none.

use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::sync::oneshot;

static SHARED: OnceLock<Runtime> = OnceLock::new();

/// A runtime for a client that fetches or reaches on real time, shared by every test of the
/// process, as the program's is.
pub fn shared_runtime() -> Handle {
    SHARED
        .get_or_init(|| {
            Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("test-runtime")
                .enable_all()
                .build()
                .expect("a tokio runtime for a test")
        })
        .handle()
        .clone()
}

/// A runtime on tokio's paused time, driven on a thread of the test's own until this is dropped.
/// Its time moves only as [`crate::client::Client::advance`] moves it.
#[derive(Debug)]
pub struct PausedRuntime {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// A paused current-thread runtime, driven on a thread of its own, and what stops it: for
/// [`crate::client::ClientConfig::paused`].
pub fn paused_runtime() -> (Handle, PausedRuntime) {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("a paused tokio runtime for a test");
    let handle = runtime.handle().clone();
    let (stop, stopped) = oneshot::channel::<()>();
    let (hold, held) = oneshot::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("test-paused-runtime".to_owned())
        .spawn(move || {
            // Tokio moves a paused runtime's time by itself whenever it is idle and no blocking
            // task is in flight: this one lives as long as `hold` does, so only `advance` moves it.
            runtime.spawn_blocking(move || {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "its only error is `hold` dropped, which is the end it waits for"
                )]
                let _ = held.blocking_recv();
            });
            runtime.block_on(async {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "its only error is the guard gone, which is the same as being told"
                )]
                let _ = stopped.await;
            });
            drop(hold);
            runtime.shutdown_timeout(Duration::from_millis(500));
        })
        .expect("the system starts a thread");
    (
        handle,
        PausedRuntime {
            stop: Some(stop),
            thread: Some(thread),
        },
    )
}

impl Drop for PausedRuntime {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the thread has ended already when it panicked; there is nothing left to tell"
            )]
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a thread that panicked has said so"
            )]
            let _ = thread.join();
        }
    }
}
