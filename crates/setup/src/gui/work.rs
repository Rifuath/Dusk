//! A queue for slow work (decoding pictures, scanning folders, asking fontconfig…) so the
//! window never freezes. Tasks run one at a time, in order, on a worker thread; each returns
//! a small closure that the UI thread applies to the app when it's done.
//!
//! While anything is queued a ticker sends `Msg::Tick` so loading spinners keep turning;
//! when the queue is empty the ticker sleeps (no idle wake-ups).

use super::{App, Msg};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

/// What a finished task does to the app (runs on the UI thread).
pub type Done = Box<dyn FnOnce(&mut App) + Send>;
type Task = Box<dyn FnOnce() -> Done + Send>;

#[derive(Clone)]
pub struct Queue {
    tx: Sender<Task>,
    busy: Arc<AtomicUsize>,
    ticker: std::thread::Thread,
}

impl Queue {
    pub fn new(out: Sender<Msg>) -> Queue {
        let (tx, rx) = channel::<Task>();
        let busy = Arc::new(AtomicUsize::new(0));
        let ticker = {
            let (busy, out) = (busy.clone(), out.clone());
            std::thread::spawn(move || loop {
                if busy.load(Ordering::SeqCst) == 0 {
                    std::thread::park();
                    continue;
                }
                std::thread::sleep(Duration::from_millis(90));
                if out.send(Msg::Tick).is_err() {
                    break;
                }
            })
            .thread()
            .clone()
        };
        {
            let busy = busy.clone();
            std::thread::spawn(move || {
                for task in rx {
                    let done = task();
                    busy.fetch_sub(1, Ordering::SeqCst);
                    if out.send(Msg::Done(done)).is_err() {
                        break;
                    }
                }
            });
        }
        Queue { tx, busy, ticker }
    }

    /// Queue `task`; what it returns is applied to the app once it has run.
    pub fn push(&self, task: impl FnOnce() -> Done + Send + 'static) {
        self.busy.fetch_add(1, Ordering::SeqCst);
        if self.tx.send(Box::new(task)).is_err() {
            self.busy.fetch_sub(1, Ordering::SeqCst);
        }
        self.ticker.unpark();
    }
}
