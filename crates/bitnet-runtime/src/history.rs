use bitnet_core::{
    now_ms, now_secs, AppError, Command, ErrorCode, HistoryEvent, ReplyData, Statistics,
};
use rusqlite::{params, Connection};
use std::path::Path;

pub struct History {
    db: Connection,
}
impl History {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        let db = Connection::open(path).map_err(db_error)?;
        db.busy_timeout(std::time::Duration::from_secs(2))
            .map_err(db_error)?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA journal_size_limit=1048576; CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY, at INTEGER NOT NULL, kind TEXT NOT NULL, message TEXT NOT NULL, account TEXT, duration_ms INTEGER); CREATE INDEX IF NOT EXISTS events_at ON events(at);").map_err(db_error)?;
        let has_details = {
            let mut query = db.prepare("PRAGMA table_info(events)").map_err(db_error)?;
            let names = query
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(db_error)?;
            names
                .collect::<Result<Vec<_>, _>>()
                .map_err(db_error)?
                .iter()
                .any(|name| name == "details")
        };
        if !has_details {
            db.execute_batch("ALTER TABLE events ADD COLUMN details TEXT;")
                .map_err(db_error)?;
        }
        Ok(Self { db })
    }
    pub(crate) fn open_reader(path: &Path) -> Result<Self, AppError> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_error)?;
        db.busy_timeout(std::time::Duration::from_secs(2))
            .map_err(db_error)?;
        Ok(Self { db })
    }

    pub(crate) fn read_events(&self, command: &Command) -> Result<ReplyData, AppError> {
        let mut rows = match *command {
            Command::History { limit } => self.recent(limit)?,
            Command::HistorySince { after_id } => self.since(after_id)?,
            Command::HistoryBefore { limit, before_id } => self.recent_before(limit, before_id)?,
            _ => return Err(AppError::new(ErrorCode::InvalidInput, "无效的事件查询")),
        };
        // A run of detailed probe failures can exceed one frame even for
        // ordinary page sizes. Keep whole rows, in the cursor's direction.
        // Reserve space for the reply envelope and a JSON-escaped 128-byte id.
        let mut remaining = crate::ipc::MAX_FRAME - 1024;
        let mut encoded = Vec::new();
        let mut count = 0;
        for row in &rows {
            encoded.clear();
            serde_json::to_writer(&mut encoded, row)
                .map_err(|_| AppError::new(ErrorCode::Internal, "事件编码失败"))?;
            let Some(left) = remaining.checked_sub(encoded.len() + 1) else {
                if count == 0 {
                    return Err(AppError::new(
                        ErrorCode::InvalidInput,
                        "单条事件超出传输限制",
                    ));
                }
                break;
            };
            remaining = left;
            count += 1;
        }
        rows.truncate(count);
        Ok(ReplyData::History(rows))
    }

    pub fn record(
        &self,
        kind: &str,
        message: &str,
        account: Option<&str>,
        duration_ms: Option<u64>,
    ) -> Result<(), AppError> {
        self.record_at(now_secs(), kind, message, account, duration_ms)
    }
    fn record_at(
        &self,
        at: u64,
        kind: &str,
        message: &str,
        account: Option<&str>,
        duration_ms: Option<u64>,
    ) -> Result<(), AppError> {
        self.db
            .execute(
                "INSERT INTO events(at,kind,message,account,duration_ms) VALUES(?1,?2,?3,?4,?5)",
                params![at, kind, message, account, duration_ms],
            )
            .map_err(db_error)?;
        Ok(())
    }
    pub fn record_details(
        &self,
        kind: &str,
        message: &str,
        account: Option<&str>,
        duration_ms: Option<u64>,
        details: &serde_json::Value,
    ) -> Result<(), AppError> {
        self.db.execute("INSERT INTO events(at,kind,message,account,duration_ms,details) VALUES(?1,?2,?3,?4,?5,?6)",params![now_secs(),kind,message,account,duration_ms,details.to_string()]).map_err(db_error)?;
        Ok(())
    }
    pub fn prune(&self, days: u32) -> Result<(), AppError> {
        let before = now_secs().saturating_sub(u64::from(days) * 86400);
        self.db.execute("DELETE FROM events WHERE at<?1 OR id < (SELECT COALESCE(MAX(id),0)-20000 FROM events)",[before]).map_err(db_error)?;
        Ok(())
    }
    pub fn last_insert_id(&self) -> i64 {
        self.db.last_insert_rowid()
    }

    pub fn since(&self, after: i64) -> Result<Vec<HistoryEvent>, AppError> {
        self.query("SELECT id,at,kind,message,account,duration_ms,details FROM events WHERE id > ?2 ORDER BY id ASC LIMIT ?1", 30, after)
    }
    pub fn recent(&self, limit: u32) -> Result<Vec<HistoryEvent>, AppError> {
        self.recent_before(limit, i64::MAX)
    }
    pub fn recent_before(&self, limit: u32, before_id: i64) -> Result<Vec<HistoryEvent>, AppError> {
        self.query("SELECT id,at,kind,message,account,duration_ms,details FROM events WHERE id < ?2 ORDER BY id DESC LIMIT ?1",limit,before_id)
    }
    fn query(&self, sql: &str, limit: u32, before_id: i64) -> Result<Vec<HistoryEvent>, AppError> {
        let mut statement = self.db.prepare(sql).map_err(db_error)?;
        let rows = statement
            .query_map(params![limit.clamp(1, 1000), before_id], |r| {
                Ok(HistoryEvent {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    kind: r.get(2)?,
                    message: r.get(3)?,
                    account: r.get(4)?,
                    duration_ms: r.get(5)?,
                    details: r
                        .get::<_, Option<String>>(6)?
                        .and_then(|text| serde_json::from_str(&text).ok()),
                })
            })
            .map_err(db_error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
    }
    pub fn statistics(&self) -> Result<Statistics, AppError> {
        self.statistics_with_window(None)
    }

    pub(crate) fn statistics_with_window(
        &self,
        window: Option<(std::time::Instant, std::time::Instant)>,
    ) -> Result<Statistics, AppError> {
        let now = now_ms() as u64;
        let live = window.map(|(start, last)| {
            let duration = last.duration_since(start).as_millis() as u64;
            let end = now.saturating_sub(last.elapsed().as_millis() as u64);
            (duration, end)
        });
        self.statistics_at(now, live)
    }

    fn statistics_at(&self, now: u64, live: Option<(u64, u64)>) -> Result<Statistics, AppError> {
        let cutoff = now.saturating_sub(86_400_000);
        let (live_duration, live_end) = live.unzip();
        // Count events at their recorded time. Clip confirmed segments to the
        // window, using the write time as a fallback for older recordings.
        // The active segment has a NULL event time so it adds no extra event.
        let sql = "
            WITH samples AS (
                SELECT at, kind, duration_ms,
                    CASE WHEN kind = 'online_segment' THEN COALESCE(
                        CASE WHEN json_valid(details)
                             THEN json_extract(details, '$.confirmed_at_ms') END,
                        at * 1000
                    ) END AS end_ms
                FROM events
                UNION ALL
                SELECT NULL, 'online_segment', ?3, ?4 WHERE ?3 IS NOT NULL
            ), spans AS (
                SELECT at, kind, duration_ms,
                    at BETWEEN ?1 / 1000 AND ?2 / 1000 AS recent,
                    CASE WHEN end_ms IS NOT NULL THEN
                        MAX(0, MIN(end_ms, ?2) - MAX(end_ms - duration_ms, ?1))
                    END AS recent_ms
                FROM samples
            )
            SELECT COUNT(at),
                COUNT(*) FILTER (WHERE kind = 'login_success'),
                COUNT(*) FILTER (WHERE kind = 'login_failure'),
                COUNT(*) FILTER (WHERE kind = 'reconnect'),
                MAX(at) FILTER (WHERE kind = 'login_success'),
                AVG(duration_ms) FILTER (WHERE kind = 'reconnect'),
                COALESCE(SUM(duration_ms) FILTER (WHERE kind = 'online_segment'), 0),
                COALESCE(MAX(duration_ms) FILTER (WHERE kind = 'online_segment'), 0),
                COUNT(*) FILTER (WHERE kind = 'session_lost'),
                COUNT(*) FILTER (WHERE kind = 'health_degraded'),
                COUNT(*) FILTER (WHERE recent),
                COUNT(*) FILTER (WHERE recent AND kind = 'login_success'),
                COUNT(*) FILTER (WHERE recent AND kind = 'login_failure'),
                COUNT(*) FILTER (WHERE recent AND kind = 'reconnect'),
                MAX(at) FILTER (WHERE recent AND kind = 'login_success'),
                AVG(duration_ms) FILTER (WHERE recent AND kind = 'reconnect'),
                COALESCE(SUM(recent_ms), 0),
                COALESCE(MAX(recent_ms), 0),
                COUNT(*) FILTER (WHERE recent AND kind = 'session_lost'),
                COUNT(*) FILTER (WHERE recent AND kind = 'health_degraded')
            FROM spans";
        self.db
            .query_row(sql, params![cutoff, now, live_duration, live_end], |r| {
                Ok(Statistics {
                    events: r.get(0)?,
                    login_successes: r.get(1)?,
                    login_failures: r.get(2)?,
                    reconnects: r.get(3)?,
                    last_success_at: r.get(4)?,
                    average_recovery_ms: r.get::<_, Option<f64>>(5)?.map(|ms| ms as u64),
                    observed_online_seconds: r.get::<_, u64>(6)? / 1000,
                    longest_observed_online_seconds: r.get::<_, u64>(7)? / 1000,
                    session_interruptions: r.get(8)?,
                    health_anomalies: r.get(9)?,
                    today_events: r.get(10)?,
                    today_login_successes: r.get(11)?,
                    today_login_failures: r.get(12)?,
                    today_reconnects: r.get(13)?,
                    today_last_success_at: r.get(14)?,
                    today_average_recovery_ms: r.get::<_, Option<f64>>(15)?.map(|ms| ms as u64),
                    today_observed_online_seconds: r.get::<_, u64>(16)? / 1000,
                    today_longest_observed_online_seconds: r.get::<_, u64>(17)? / 1000,
                    today_session_interruptions: r.get(18)?,
                    today_health_anomalies: r.get(19)?,
                })
            })
            .map_err(db_error)
    }
}
fn db_error(_: rusqlite::Error) -> AppError {
    AppError::new(ErrorCode::Unavailable, "历史数据库不可用，原数据已保留")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_preserves_timestamps_after_2038() {
        let history = History::open(Path::new(":memory:")).unwrap();
        let future = (i32::MAX as u64) + 3600;
        history
            .record_at(future, "login_success", "fixture", None, Some(future))
            .unwrap();
        let event = &history.recent(1).unwrap()[0];
        assert_eq!(event.at, future);
        assert_eq!(event.duration_ms, Some(future));
        assert_eq!(history.statistics().unwrap().last_success_at, Some(future));
    }

    #[cfg(all(target_os = "linux", target_pointer_width = "32"))]
    #[test]
    fn sparse_file_io_preserves_offsets_beyond_four_gibibytes() {
        use std::{
            fs::File,
            io::{Read, Seek, SeekFrom, Write},
            os::fd::FromRawFd,
        };
        // Anonymous sparse backing avoids allocating four GiB or modifying the host FS.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_memfd_create,
                c"bitnet-32bit-offset".as_ptr(),
                libc::MFD_CLOEXEC,
            )
        };
        assert!(fd >= 0, "could not create a sparse file fixture");
        let mut file = unsafe { File::from_raw_fd(fd as libc::c_int) };
        let location = u64::from(u32::MAX) + 4096;
        assert_eq!(file.seek(SeekFrom::Start(location)).unwrap(), location);
        file.write_all(b"v").unwrap();
        assert_eq!(file.metadata().unwrap().len(), location + 1);
        file.seek(SeekFrom::Start(location)).unwrap();
        let mut value = [0];
        file.read_exact(&mut value).unwrap();
        assert_eq!(&value, b"v");
    }

    #[test]
    fn history_since_delivers_bursts_without_gaps() {
        let h = History::open(Path::new(":memory:")).unwrap();
        for _ in 0..65 {
            h.record("network_change", "changed", None, None).unwrap();
        }
        let mut cursor = 0;
        for expected in [30, 30, 5, 0] {
            let batch = h.since(cursor).unwrap();
            assert_eq!(batch.len(), expected);
            for event in batch {
                cursor += 1;
                assert_eq!(event.id, cursor);
            }
        }
        assert_eq!(cursor, h.last_insert_id());
    }

    #[test]
    fn long_probe_events_fit_frames_without_cursor_gaps() {
        use bitnet_core::{Reply, API_VERSION};
        let db = History::open(Path::new(":memory:")).unwrap();
        let evidence = serde_json::json!({"ipv6_probes": "x".repeat(9000)});
        for _ in 0..65 {
            db.record_details("health_degraded", "probe", None, None, &evidence)
                .unwrap();
        }
        for forward in [true, false] {
            let mut cursor = if forward { 0 } else { 66 };
            let mut ids = Vec::new();
            loop {
                let command = if forward {
                    Command::HistorySince { after_id: cursor }
                } else {
                    Command::HistoryBefore {
                        before_id: cursor,
                        limit: 40,
                    }
                };
                let reply = Reply {
                    api_version: API_VERSION,
                    request_id: "\0".repeat(128),
                    result: db.read_events(&command),
                };
                assert!(serde_json::to_vec(&reply).unwrap().len() <= crate::ipc::MAX_FRAME);
                let ReplyData::History(rows) = reply.result.unwrap() else {
                    panic!()
                };
                let Some(last) = rows.last() else { break };
                cursor = last.id;
                assert!(rows
                    .iter()
                    .all(|row| row.details.as_ref() == Some(&evidence)));
                ids.extend(rows.iter().map(|row| row.id));
                assert!(ids.len() <= 65);
            }
            if !forward {
                ids.reverse()
            }
            assert!(ids.into_iter().eq(1..=65));
        }
    }

    #[test]
    fn rolling_statistics_clip_confirmed_time_and_exclude_live_rows_from_event_counts() {
        let history = History::open(Path::new(":memory:")).unwrap();
        let now = 200_000;
        let start = now - 86_400;
        for (at, kind, ms) in [
            (start - 1, "login_success", None),
            (start, "login_success", None),
            (start + 5, "online_segment", Some(12_000)),
            (now - 1, "reconnect", Some(350)),
        ] {
            history.record_at(at, kind, "", None, ms).unwrap();
        }
        let stats = history
            .statistics_at(now * 1000, Some((3_000, now * 1000)))
            .unwrap();
        assert_eq!((stats.today_events, stats.events), (3, 4));
        assert_eq!((stats.today_login_successes, stats.login_successes), (1, 2));
        assert_eq!(stats.today_last_success_at, Some(start));
        assert_eq!(stats.today_average_recovery_ms, Some(350));
        assert_eq!(stats.today_observed_online_seconds, 8);
        assert_eq!(stats.today_longest_observed_online_seconds, 5);
        assert_eq!(stats.observed_online_seconds, 15);
    }

    #[test]
    fn counts_only_recorded_outcomes() {
        let history = History::open(Path::new(":memory:")).unwrap();
        history
            .record("login_success", "已认证", None, None)
            .unwrap();
        history
            .record("login_failure", "密码错误", None, None)
            .unwrap();
        let stats = history.statistics().unwrap();
        assert_eq!(stats.login_successes, 1);
        assert_eq!(stats.login_failures, 1);
        assert_eq!(history.recent(5).unwrap().len(), 2);
        let latest = &history.recent(1).unwrap()[0];
        let earlier = history.recent_before(5, latest.id).unwrap();
        assert_eq!(earlier.len(), 1);
        assert_eq!(earlier[0].kind, "login_success");
    }
}
