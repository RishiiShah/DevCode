use crate::agent::CancelToken;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt(_: libc::c_int) {
    // AtomicBool stores are lock-free on the supported macOS/Linux targets.
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Scoped SIGINT bridge for plain CLI turns. Signal handler never locks or allocates.
pub struct InterruptGuard {
    previous: libc::sighandler_t,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl InterruptGuard {
    pub fn install(cancel: CancelToken) -> std::io::Result<Self> {
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "SIGINT bridge already active",
            ));
        }
        INTERRUPTED.store(false, Ordering::SeqCst);
        // SAFETY: handler has the C signal ABI and performs only a lock-free atomic store;
        // the single-owner guard restores the previous handler before releasing ownership.
        let previous =
            unsafe { libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t) };
        #[allow(clippy::unnecessary_cast)] // SIG_ERR is c_int on Windows, sighandler_t on unix.
        let failed = previous == libc::SIG_ERR as libc::sighandler_t;
        if failed {
            INSTALLED.store(false, Ordering::SeqCst);
            return Err(std::io::Error::last_os_error());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let worker = std::thread::Builder::new()
            .name("devcode-sigint".into())
            .spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    if INTERRUPTED.swap(false, Ordering::SeqCst) {
                        cancel.cancel();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                // SAFETY: installation succeeded above, so previous is a valid handler.
                unsafe {
                    libc::signal(libc::SIGINT, previous);
                }
                INSTALLED.store(false, Ordering::SeqCst);
                return Err(error);
            }
        };
        Ok(Self {
            previous,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // SAFETY: previous is the handler returned by the successful installation above.
        unsafe {
            libc::signal(libc::SIGINT, self.previous);
        }
        INSTALLED.store(false, Ordering::SeqCst);
    }
}
