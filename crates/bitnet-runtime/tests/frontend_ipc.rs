//! Real local transport, simulated peer. No authentication engine or system service.
use bitnet_core::{
    AppError, Command, ErrorCode, HistoryEvent, Reply, ReplyData, Scope, Snapshot, API_VERSION,
};
use bitnet_runtime::{
    client::{Client, Ipv6Observer},
    ipc::{self, Envelope},
};
use std::time::Duration;
use tokio::{
    sync::{mpsc, watch},
    time::{timeout, Instant},
};

fn answer(request: Envelope, result: Result<ReplyData, AppError>) {
    request
        .answer
        .send(Reply {
            api_version: API_VERSION,
            request_id: request.request.request_id,
            result,
        })
        .unwrap();
}

#[tokio::test]
async fn frontend_isolates_status_observation_and_paged_history() {
    // This integration test has its own process and a private pipe/socket.
    let dir = std::path::PathBuf::from("../../target/runtime-tests").join(format!(
        "ipc-{}-{}",
        std::process::id(),
        bitnet_core::now_ms()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("XDG_RUNTIME_DIR", &dir);
    }
    std::env::set_var("BITNET_DATA_DIR", dir.canonicalize().unwrap());
    std::env::set_var("BITNET_SIMULATE_ONLY", "1");
    let mut snapshot = Snapshot::new(Scope::User);
    snapshot.capabilities.push("simulation".into());
    let (publisher, state) = watch::channel(snapshot);
    let (tx, mut rx) = mpsc::channel(4);
    let listener = tokio::spawn(ipc::serve(Scope::User, tx, state));
    let client = Client::frontend(Scope::User);
    timeout(Duration::from_secs(4), async {
        while client.status().await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    let observer = Ipv6Observer::default();
    let active = tokio::spawn(observer.clone().observe(client.clone(), false));
    let held = timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(held.request.command, Command::ObserveIpv6 { .. }));
    observer.observe(client.clone(), false).await;
    assert!(rx.is_empty());
    publisher.send_modify(|s| s.sequence = 42);
    let live = timeout(Duration::from_secs(1), client.poll_status())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(live.sequence, 42);

    let pages = tokio::spawn(async move { client.command(Command::History { limit: 100 }).await });
    let first = timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        first.request.command,
        Command::History { limit: 40 }
    ));
    let busy_at = Instant::now();
    answer(first, Err(AppError::new(ErrorCode::Busy, "busy")));
    // The server splits the requested 40-row page at a byte boundary
    // and splits a final short request as well.
    for (top, requested, size) in [(100, 40, 26), (74, 40, 40), (34, 34, 20), (14, 14, 14)] {
        let request = timeout(Duration::from_secs(4), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(busy_at.elapsed() >= Duration::from_secs(1));
        match request.request.command {
            Command::History { limit } => assert_eq!((top, limit), (100, 40)),
            Command::HistoryBefore { before_id, limit } => {
                assert_eq!((before_id, limit), (top + 1, requested))
            }
            _ => panic!("unexpected command"),
        }
        let events = (0..size)
            .map(|n| HistoryEvent {
                id: top - i64::from(n),
                at: 1,
                kind: "health_degraded".into(),
                message: "fixture".into(),
                account: None,
                duration_ms: None,
                details: Some(serde_json::json!({"evidence":"x".repeat(2000)})),
            })
            .collect();
        answer(request, Ok(ReplyData::History(events)));
    }
    let ReplyData::History(rows) = pages.await.unwrap().unwrap() else {
        panic!("history expected")
    };
    assert!(rows.iter().map(|e| e.id).eq((1..=100).rev()));
    assert!(!active.is_finished());
    answer(
        held,
        Err(AppError::new(ErrorCode::Unavailable, "sampling failed")),
    );
    active.await.unwrap();
    assert!(rx.is_empty());
    listener.abort();
    let _ = listener.await;
    std::fs::remove_dir_all(dir).unwrap();
}
