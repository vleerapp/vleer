use futures::executor::ThreadPool;
use futures::future::{Future, FutureExt, RemoteHandle};
use futures::task::{FutureObj, Spawn, SpawnError};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

#[derive(Clone)]
pub struct Executor {
    pool: ThreadPool,
}

impl Executor {
    pub fn new() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let pool = ThreadPool::builder()
            .pool_size((threads * 2).max(8))
            .name_prefix("vleer-bg-")
            .create()
            .expect("failed to start the background thread pool");
        Self { pool }
    }

    pub fn spawn<T, F>(&self, future: F) -> Task<T>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (remote, handle) = future.remote_handle();
        self.pool.spawn_ok(remote);
        Task(Some(handle))
    }

    pub fn timer(&self, duration: Duration) -> futures_timer::Delay {
        futures_timer::Delay::new(duration)
    }
}

gpui_global!(Executor);

impl Default for Executor {
    fn default() -> Self {
        Self::new()
    }
}

impl Spawn for Executor {
    fn spawn_obj(&self, future: FutureObj<'static, ()>) -> Result<(), SpawnError> {
        self.pool.spawn_obj(future)
    }
}

#[must_use = "dropping a Task cancels it; call detach() to let it run"]
pub struct Task<T>(Option<RemoteHandle<T>>);

impl<T> Task<T> {
    pub fn detach(mut self) {
        if let Some(handle) = self.0.take() {
            handle.forget();
        }
    }
}

impl<T: Send + 'static> Future for Task<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        match self.0.as_mut() {
            Some(handle) => handle.poll_unpin(cx),
            None => Poll::Pending,
        }
    }
}
