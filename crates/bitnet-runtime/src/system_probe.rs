//! Read-only OS calls may outlive the desktop. Do not put them in Tokio's
//! blocking pool, which the runtime waits for during shutdown.
use bitnet_core::{AppError, ErrorCode, ServiceStatus};
use std::{
    sync::{mpsc, Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::watch;

const DEADLINE: Duration = if cfg!(windows) {
    Duration::from_secs(1)
} else {
    // launchctl may need two consecutive bounded invocations.
    Duration::from_secs(7)
};
type Job = Box<dyn FnOnce() + Send>;

struct Workers(mpsc::SyncSender<Job>);

impl Workers {
    fn new(count: usize, capacity: usize) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Job>(capacity);
        let rx = Arc::new(Mutex::new(rx));
        for index in 0..count {
            let queue = rx.clone();
            let result = thread::Builder::new()
                .name(format!("bitnet-probe-{index}"))
                .spawn(move || loop {
                    // Drop the queue lock before a potentially blocking call.
                    let next = queue.lock().unwrap().recv();
                    let Ok(job) = next else { return };
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                });
            if let Err(error) = result {
                tracing::warn!(?error, "OS probe worker unavailable");
            }
        }
        Self(tx)
    }

    fn submit(
        &self,
        kind: &'static str,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<(), AppError> {
        self.0
            .try_send(Box::new(move || {
                let started = Instant::now();
                tracing::trace!(kind, "OS probe started");
                job();
                tracing::trace!(
                    kind,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "OS probe returned"
                );
            }))
            .map_err(|_| busy(kind))
    }

    async fn call<T: Send + 'static>(
        &self,
        kind: &'static str,
        timeout: Duration,
        work: impl FnOnce() -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.submit(kind, move || {
            if !tx.is_closed() {
                // A late result (including an authenticated pipe) is dropped.
                let _ = tx.send(work());
            }
        })?;
        tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| busy(kind))?
            .map_err(|_| busy(kind))?
    }
}

fn busy(kind: &'static str) -> AppError {
    tracing::warn!(kind, "OS probe busy or timed out");
    AppError::new(ErrorCode::Busy, "本地系统查询超时或繁忙，请稍后重试")
}

#[cfg(windows)]
pub(crate) async fn open_pipe(
    work: impl FnOnce() -> Result<std::fs::File, AppError> + Send + 'static,
) -> Result<std::fs::File, AppError> {
    static PIPES: OnceLock<Workers> = OnceLock::new();
    PIPES
        .get_or_init(|| Workers::new(4, 16))
        .call("pipe_open_and_verify", DEADLINE, work)
        .await
}

fn service_workers() -> &'static Workers {
    // Keep status probes independent from outstanding pipe connections.
    static STATUS: OnceLock<Workers> = OnceLock::new();
    STATUS.get_or_init(|| Workers::new(1, 2))
}

fn unknown() -> ServiceStatus {
    tracing::warn!("Service status unavailable");
    ServiceStatus {
        installed: true,
        detail: Some("Service query timed out or was interrupted".into()),
        ..Default::default()
    }
}

pub(crate) async fn service_query<T: Send + 'static>(
    query: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    service_workers()
        .call("service_query", DEADLINE, query)
        .await
}

/// Decisions about launching another controller or completing a handoff
/// require a new read, even if another observation is currently in flight.
pub(crate) async fn fresh_status() -> ServiceStatus {
    service_query(|| Ok(bitnet_platform::service::status()))
        .await
        .unwrap_or_else(|_| unknown())
}

pub(crate) fn blocking_status() -> ServiceStatus {
    let (send, receive) = mpsc::sync_channel(1);
    if service_workers()
        .submit("service_status", move || {
            let _ = send.send(bitnet_platform::service::status());
        })
        .is_err()
    {
        return unknown();
    }
    receive.recv_timeout(DEADLINE).unwrap_or_else(|_| unknown())
}

type Sample = watch::Receiver<Option<ServiceStatus>>;

// Join an outstanding measurement. Never reuse a completed sample for a
// handoff decision or use a status observation to authenticate an IPC peer.
fn measurement(
    current: &Mutex<Option<Sample>>,
    workers: &Workers,
    sample: impl FnOnce() -> ServiceStatus + Send + 'static,
) -> Result<Sample, AppError> {
    let mut current = current.lock().unwrap();
    if let Some(previous) = current.as_ref() {
        if matches!(previous.has_changed(), Ok(false)) {
            return Ok(previous.clone());
        }
    }
    let (send, receive) = watch::channel(None);
    let started = Instant::now();
    workers.submit("service_status", move || {
        if started.elapsed() < DEADLINE {
            let result = sample();
            // A second observer may have joined shortly before the first
            // one's deadline. An overdue result is stale for both.
            if started.elapsed() < DEADLINE {
                let _ = send.send(Some(result));
            }
        }
    })?;
    *current = Some(receive.clone());
    Ok(receive)
}

pub(crate) async fn service_status() -> ServiceStatus {
    static CURRENT: Mutex<Option<Sample>> = Mutex::new(None);
    let Ok(mut sample) = measurement(
        &CURRENT,
        service_workers(),
        bitnet_platform::service::status,
    ) else {
        return unknown();
    };
    if matches!(
        tokio::time::timeout(DEADLINE, sample.changed()).await,
        Ok(Ok(()))
    ) {
        return sample.borrow().clone().unwrap_or_else(unknown);
    }
    unknown()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn stalled_calls_do_not_hold_runtime_shutdown_or_execute_abandoned_work() {
        let workers = Workers::new(1, 1);
        let (release, blocked) = mpsc::channel();
        let (started, active) = mpsc::channel();
        workers
            .submit("blocked", move || {
                started.send(()).unwrap();
                let _ = blocked.recv_timeout(Duration::from_secs(5));
            })
            .unwrap();
        active.recv_timeout(Duration::from_secs(1)).unwrap();

        let ran = Arc::new(AtomicBool::new(false));
        let check = ran.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let result =
            runtime.block_on(workers.call("waiting", Duration::from_millis(30), move || {
                check.store(true, Ordering::Release);
                Ok(())
            }));
        assert_eq!(result.unwrap_err().code, ErrorCode::Busy);
        assert!(workers.submit("full", || {}).is_err());
        drop(runtime);
        // The only worker outlives the runtime. Its FIFO barrier below
        // completes only after the abandoned job has been drained.
        let (done, finished) = mpsc::channel();
        release.send(()).unwrap();
        workers
            .0
            .send(Box::new(move || done.send(()).unwrap()))
            .unwrap();
        finished.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(!ran.load(Ordering::Acquire));
    }

    #[test]
    fn an_active_blocking_operation_survives_runtime_drop_without_holding_it() {
        let pool = Workers::new(1, 1);
        let (release, blocked) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let (started, active) = tokio::sync::oneshot::channel();
        runtime.block_on(async {
            let pending = pool.call("pipe_open_and_verify", Duration::from_secs(3), move || {
                started.send(()).unwrap();
                let released = blocked.recv_timeout(Duration::from_secs(3)).is_ok();
                done.send(released).unwrap();
                Ok(())
            });
            tokio::select! {
                result = pending => panic!("blocked call returned early: {result:?}"),
                signal = active => signal.unwrap(),
            }
        });
        drop(runtime);
        release.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    #[tokio::test]
    async fn concurrent_observers_share_only_the_in_flight_measurement() {
        let pool = Workers::new(1, 1);
        let state = Mutex::new(None);
        let (send, receive) = mpsc::channel();
        let mut a = measurement(&state, &pool, move || {
            receive.recv_timeout(Duration::from_secs(2)).unwrap();
            ServiceStatus {
                installed: true,
                ..Default::default()
            }
        })
        .unwrap();
        let mut b = measurement(&state, &pool, || panic!("duplicate service query")).unwrap();
        send.send(()).unwrap();
        a.changed().await.unwrap();
        b.changed().await.unwrap();
        assert!(a.borrow().as_ref().unwrap().installed);
        assert!(b.borrow().as_ref().unwrap().installed);
        let mut fresh = measurement(&state, &pool, ServiceStatus::default).unwrap();
        fresh.changed().await.unwrap();
        assert!(!fresh.borrow().as_ref().unwrap().installed);
    }
}
