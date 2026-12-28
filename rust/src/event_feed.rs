//! Independent event message feed and local SQLite history (`EventFeed`).
//!
//! Backed by Windows' native `winsqlite3.dll` via [`crate::sqlite`].
//! Guarantees:
//! - Persists event ID, threat category, administrative territory, source, received time,
//!   source-reported time, status, reliability, and read state in SQLite.
//! - Prevents duplicate events by both explicit `event_id` and normalized content `dedup_key`.
//! - Strictly forbids recording interception (`EventStatus::Intercepted`) unless the source
//!   explicitly confirms it with `Official` or `Confirmed` reliability.
//! - Supports sorting (newest first), filtering by oblast/category/unread/ended/source,
//!   completion lifecycle, and relative timestamp formatting (`"2 хв тому"` / `"2m ago"`).

use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::Path;

use crate::api::{parse_changed_timestamp, AlertSnapshot, SimpleDateTime};
use crate::map_renderer::katottg_for_widget_id;
use crate::provider::TerritoryAlertState;
use crate::regions::{region_by_id, REGIONS};
use crate::sqlite::{SqliteConnection, SqliteStatement, StepResult};
use crate::theme_sync::Rgba;
use crate::threat_categories::ThreatCategoryId;

// ============================================================================
// Core types: status, reliability, errors, filter, records
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventStatus {
    Active,
    Ended,
    Intercepted,
}

impl EventStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Ended => "ended",
            Self::Intercepted => "intercepted",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ended" => Self::Ended,
            "intercepted" => Self::Intercepted,
            _ => Self::Active,
        }
    }

    pub const fn display_label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Active, false) => "Активна",
            (Self::Active, true) => "Active",
            (Self::Ended, false) => "Завершена",
            (Self::Ended, true) => "Ended",
            (Self::Intercepted, false) => "Збито",
            (Self::Intercepted, true) => "Intercepted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventReliability {
    Official,
    Confirmed,
    Unconfirmed,
    Conflicting,
}

impl EventReliability {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Confirmed => "confirmed",
            Self::Unconfirmed => "unconfirmed",
            Self::Conflicting => "conflicting",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "official" => Self::Official,
            "confirmed" => Self::Confirmed,
            "conflicting" => Self::Conflicting,
            _ => Self::Unconfirmed,
        }
    }

    pub const fn display_label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Official, false) => "Офіційно",
            (Self::Official, true) => "Official",
            (Self::Confirmed, false) => "Підтверджено",
            (Self::Confirmed, true) => "Confirmed",
            (Self::Unconfirmed, false) => "Непідтверджено",
            (Self::Unconfirmed, true) => "Unconfirmed",
            (Self::Conflicting, false) => "Розходження",
            (Self::Conflicting, true) => "Conflicting",
        }
    }

    pub fn color(self, is_light: bool) -> Rgba {
        match (self, is_light) {
            (Self::Official, false) => Rgba::hex(0x56c288, 1.0),
            (Self::Official, true) => Rgba::hex(0x137333, 1.0),
            (Self::Confirmed, false) => Rgba::hex(0x38bdf8, 1.0),
            (Self::Confirmed, true) => Rgba::hex(0x0369a1, 1.0),
            (Self::Unconfirmed, false) => Rgba::hex(0xf2c14e, 1.0),
            (Self::Unconfirmed, true) => Rgba::hex(0x8a5a00, 1.0),
            (Self::Conflicting, false) => Rgba::hex(0xf472b6, 1.0),
            (Self::Conflicting, true) => Rgba::hex(0xbe185d, 1.0),
        }
    }

    pub fn allows_interception(self) -> bool {
        matches!(self, Self::Official | Self::Confirmed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    UnconfirmedInterception { reason: String },
    Database { message: String },
    InvalidEvent { reason: String },
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnconfirmedInterception { reason } => write!(f, "Unconfirmed interception rejected: {reason}"),
            Self::Database { message } => write!(f, "SQLite error: {message}"),
            Self::InvalidEvent { reason } => write!(f, "Invalid feed event: {reason}"),
        }
    }
}

impl std::error::Error for FeedError {}

#[derive(Debug, Clone)]
pub enum IngestOutcome {
    Inserted(FeedEvent),
    Duplicate { existing_event_id: String },
}

#[derive(Debug, Clone)]
pub struct NewFeedEvent {
    pub event_id: Option<String>,
    pub category: ThreatCategoryId,
    pub territory_id: String,
    pub oblast_widget_id: Option<String>,
    pub territory_name_uk: String,
    pub territory_name_en: String,
    pub source: String,
    pub received_at: SimpleDateTime,
    pub reported_at: Option<SimpleDateTime>,
    pub status: EventStatus,
    pub reliability: EventReliability,
    pub summary_uk: String,
    pub summary_en: String,
    pub interception_confirmed: bool,
    pub interception_confirmed_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedEvent {
    pub event_id: String,
    pub dedup_key: String,
    pub category: ThreatCategoryId,
    pub territory_id: String,
    pub oblast_widget_id: Option<String>,
    pub territory_name_uk: String,
    pub territory_name_en: String,
    pub source: String,
    pub received_at: SimpleDateTime,
    pub received_at_epoch: i64,
    pub reported_at: Option<SimpleDateTime>,
    pub reported_at_epoch: Option<i64>,
    pub status: EventStatus,
    pub reliability: EventReliability,
    pub is_read: bool,
    pub summary_uk: String,
    pub summary_en: String,
    pub ended_at: Option<SimpleDateTime>,
    pub interception_confirmed_by: Option<String>,
    pub seq: i64,
}

impl FeedEvent {
    pub fn territory_name(&self, en: bool) -> &str {
        if en && !self.territory_name_en.is_empty() {
            &self.territory_name_en
        } else {
            &self.territory_name_uk
        }
    }

    pub fn summary(&self, en: bool) -> &str {
        if en && !self.summary_en.is_empty() {
            &self.summary_en
        } else {
            &self.summary_uk
        }
    }

    pub fn primary_timestamp(&self) -> SimpleDateTime {
        self.reported_at.unwrap_or(self.received_at)
    }
}

#[derive(Debug, Clone)]
pub struct EventFilter {
    pub oblast_widget_id: Option<String>,
    pub category: Option<ThreatCategoryId>,
    pub only_unread: bool,
    pub include_ended: bool,
    pub source: Option<String>,
    pub limit: Option<usize>,
}

impl Default for EventFilter {
    fn default() -> Self {
        Self {
            oblast_widget_id: None,
            category: None,
            only_unread: false,
            include_ended: true,
            source: None,
            limit: None,
        }
    }
}

// ============================================================================
// Relative time formatting ("2 хв тому" / "2m ago")
// ============================================================================

pub fn format_relative_time(event_dt: SimpleDateTime, now: SimpleDateTime, en: bool) -> String {
    let delta_sec = now.to_epoch_seconds() - event_dt.to_epoch_seconds();
    if delta_sec < 60 {
        return if en { "just now" } else { "щойно" }.to_string();
    }
    let minutes = delta_sec / 60;
    if minutes < 60 {
        return if en {
            format!("{minutes}m ago")
        } else {
            format!("{minutes} хв тому")
        };
    }
    let hours = minutes / 60;
    let rem_min = minutes % 60;
    if hours < 24 {
        if en {
            return if rem_min > 0 {
                format!("{hours}h {rem_min}m ago")
            } else {
                format!("{hours}h ago")
            };
        }
        return if rem_min > 0 {
            format!("{hours} год {rem_min} хв тому")
        } else {
            format!("{hours} год тому")
        };
    }
    let days = hours / 24;
    if en {
        format!("{days}d ago")
    } else {
        format!("{days} дн тому")
    }
}

// ============================================================================
// Deduplication & validation helpers
// ============================================================================

fn normalize_summary_for_dedup(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn compute_dedup_key(ev: &NewFeedEvent) -> String {
    let ts_epoch = ev.reported_at.unwrap_or(ev.received_at).to_epoch_seconds();
    let minute_bucket = ts_epoch.div_euclid(60);
    let mut h = DefaultHasher::new();
    ev.source.trim().to_ascii_lowercase().hash(&mut h);
    ev.territory_id.trim().to_ascii_lowercase().hash(&mut h);
    ev.category.id().hash(&mut h);
    ev.status.as_str().hash(&mut h);
    minute_bucket.hash(&mut h);
    normalize_summary_for_dedup(&ev.summary_uk).hash(&mut h);
    format!("dk_{:016x}_{}", h.finish(), minute_bucket)
}

fn validate_interception(
    confirmed: bool,
    confirmed_by: Option<&str>,
    reliability: EventReliability,
) -> Result<String, FeedError> {
    if !confirmed {
        return Err(FeedError::UnconfirmedInterception {
            reason: "interception_confirmed must be true".to_string(),
        });
    }
    let conf_src = confirmed_by
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| FeedError::UnconfirmedInterception {
            reason: "interception_confirmed_by source must be non-empty".to_string(),
        })?;
    if !reliability.allows_interception() {
        return Err(FeedError::UnconfirmedInterception {
            reason: format!(
                "reliability '{}' is insufficient for interception confirmation",
                reliability.as_str()
            ),
        });
    }
    Ok(conf_src.to_string())
}

fn parse_dt_or_default(raw: &str, fallback: SimpleDateTime) -> SimpleDateTime {
    parse_changed_timestamp(raw).unwrap_or(fallback)
}

// ============================================================================
// SQLite-backed EventFeed
// ============================================================================

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS events (
    event_id TEXT PRIMARY KEY,
    dedup_key TEXT NOT NULL UNIQUE,
    category TEXT NOT NULL,
    territory_id TEXT NOT NULL,
    oblast_widget_id TEXT,
    territory_name_uk TEXT NOT NULL,
    territory_name_en TEXT NOT NULL,
    source TEXT NOT NULL,
    received_at TEXT NOT NULL,
    received_at_epoch INTEGER NOT NULL,
    reported_at TEXT,
    reported_at_epoch INTEGER,
    status TEXT NOT NULL,
    reliability TEXT NOT NULL,
    is_read INTEGER NOT NULL DEFAULT 0,
    summary_uk TEXT NOT NULL,
    summary_en TEXT NOT NULL,
    ended_at TEXT,
    interception_confirmed_by TEXT,
    seq INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_filter_sort
    ON events (oblast_widget_id, category, received_at_epoch DESC);
CREATE INDEX IF NOT EXISTS idx_events_read
    ON events (is_read);
"#;

pub struct EventFeed {
    conn: SqliteConnection,
    next_seq: i64,
}

impl EventFeed {
    fn from_conn(conn: SqliteConnection) -> Result<Self, FeedError> {
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|message| FeedError::Database { message })?;
        let mut stmt = conn
            .prepare("SELECT COALESCE(MAX(seq), 0) FROM events")
            .map_err(|message| FeedError::Database { message })?;
        let max_seq = match stmt.step().map_err(|message| FeedError::Database { message })? {
            StepResult::Row => stmt.column_i64(0),
            StepResult::Done => 0,
        };
        drop(stmt);
        Ok(Self {
            conn,
            next_seq: max_seq + 1,
        })
    }

    pub fn open(path: &Path) -> Result<Self, FeedError> {
        let conn = SqliteConnection::open(path).map_err(|message| FeedError::Database { message })?;
        Self::from_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self, FeedError> {
        let conn = SqliteConnection::open_in_memory().map_err(|message| FeedError::Database { message })?;
        Self::from_conn(conn)
    }

    pub fn sqlite_version(&self) -> String {
        self.conn.lib_version()
    }

    fn find_existing_id(&self, event_id: Option<&str>, dedup_key: &str) -> Result<Option<String>, FeedError> {
        if let Some(eid) = event_id {
            let mut st = self
                .conn
                .prepare("SELECT event_id FROM events WHERE event_id = ?1 LIMIT 1")
                .map_err(|message| FeedError::Database { message })?;
            st.bind_text(1, eid).map_err(|message| FeedError::Database { message })?;
            if st.step().map_err(|message| FeedError::Database { message })? == StepResult::Row {
                return Ok(Some(st.column_text(0)));
            }
        }
        let mut st = self
            .conn
            .prepare("SELECT event_id FROM events WHERE dedup_key = ?1 LIMIT 1")
            .map_err(|message| FeedError::Database { message })?;
        st.bind_text(1, dedup_key).map_err(|message| FeedError::Database { message })?;
        if st.step().map_err(|message| FeedError::Database { message })? == StepResult::Row {
            return Ok(Some(st.column_text(0)));
        }
        Ok(None)
    }

    pub fn ingest(&mut self, ev: NewFeedEvent) -> Result<IngestOutcome, FeedError> {
        if ev.territory_id.trim().is_empty() {
            return Err(FeedError::InvalidEvent {
                reason: "territory_id must be non-empty".to_string(),
            });
        }
        if ev.source.trim().is_empty() {
            return Err(FeedError::InvalidEvent {
                reason: "source must be non-empty".to_string(),
            });
        }

        let confirmed_by = if ev.status == EventStatus::Intercepted {
            Some(validate_interception(
                ev.interception_confirmed,
                ev.interception_confirmed_by.as_deref(),
                ev.reliability,
            )?)
        } else {
            ev.interception_confirmed_by
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        };

        let dedup_key = compute_dedup_key(&ev);
        let explicit_id = ev
            .event_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(existing_event_id) = self.find_existing_id(explicit_id, &dedup_key)? {
            return Ok(IngestOutcome::Duplicate { existing_event_id });
        }

        let seq = self.next_seq;
        let event_id = explicit_id
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("ev_{}_{}", ev.received_at.to_epoch_seconds(), seq));
        let received_iso = ev.received_at.format_iso();
        let received_epoch = ev.received_at.to_epoch_seconds();
        let reported_iso = ev.reported_at.map(|d| d.format_iso());
        let reported_epoch = ev.reported_at.map(|d| d.to_epoch_seconds());

        let mut stmt = self
            .conn
            .prepare(
                "INSERT INTO events (
                    event_id, dedup_key, category, territory_id, oblast_widget_id,
                    territory_name_uk, territory_name_en, source,
                    received_at, received_at_epoch, reported_at, reported_at_epoch,
                    status, reliability, is_read, summary_uk, summary_en,
                    ended_at, interception_confirmed_by, seq
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, ?15, ?16, NULL, ?17, ?18)",
            )
            .map_err(|message| FeedError::Database { message })?;

        let db_err = |message| FeedError::Database { message };
        stmt.bind_text(1, &event_id).map_err(db_err)?;
        stmt.bind_text(2, &dedup_key).map_err(db_err)?;
        stmt.bind_text(3, ev.category.id()).map_err(db_err)?;
        stmt.bind_text(4, ev.territory_id.trim()).map_err(db_err)?;
        stmt.bind_opt_text(5, ev.oblast_widget_id.as_deref()).map_err(db_err)?;
        stmt.bind_text(6, &ev.territory_name_uk).map_err(db_err)?;
        stmt.bind_text(7, &ev.territory_name_en).map_err(db_err)?;
        stmt.bind_text(8, ev.source.trim()).map_err(db_err)?;
        stmt.bind_text(9, &received_iso).map_err(db_err)?;
        stmt.bind_i64(10, received_epoch).map_err(db_err)?;
        stmt.bind_opt_text(11, reported_iso.as_deref()).map_err(db_err)?;
        stmt.bind_opt_i64(12, reported_epoch).map_err(db_err)?;
        stmt.bind_text(13, ev.status.as_str()).map_err(db_err)?;
        stmt.bind_text(14, ev.reliability.as_str()).map_err(db_err)?;
        stmt.bind_text(15, &ev.summary_uk).map_err(db_err)?;
        stmt.bind_text(16, &ev.summary_en).map_err(db_err)?;
        stmt.bind_opt_text(17, confirmed_by.as_deref()).map_err(db_err)?;
        stmt.bind_i64(18, seq).map_err(db_err)?;
        stmt.step().map_err(db_err)?;
        drop(stmt);

        self.next_seq = seq + 1;

        Ok(IngestOutcome::Inserted(FeedEvent {
            event_id,
            dedup_key,
            category: ev.category,
            territory_id: ev.territory_id.trim().to_string(),
            oblast_widget_id: ev.oblast_widget_id,
            territory_name_uk: ev.territory_name_uk,
            territory_name_en: ev.territory_name_en,
            source: ev.source.trim().to_string(),
            received_at: ev.received_at,
            received_at_epoch: received_epoch,
            reported_at: ev.reported_at,
            reported_at_epoch: reported_epoch,
            status: ev.status,
            reliability: ev.reliability,
            is_read: false,
            summary_uk: ev.summary_uk,
            summary_en: ev.summary_en,
            ended_at: None,
            interception_confirmed_by: confirmed_by,
            seq,
        }))
    }

    pub fn complete_event(&mut self, event_id: &str, ended_at: SimpleDateTime) -> Result<bool, FeedError> {
        let ended_iso = ended_at.format_iso();
        let mut stmt = self
            .conn
            .prepare("UPDATE events SET status = 'ended', ended_at = ?1 WHERE event_id = ?2 AND status = 'active'")
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(1, &ended_iso)
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(2, event_id)
            .map_err(|message| FeedError::Database { message })?;
        stmt.step().map_err(|message| FeedError::Database { message })?;
        Ok(self.conn.changes() > 0)
    }

    pub fn complete_active_for_territory(
        &mut self,
        territory_id: &str,
        ended_at: SimpleDateTime,
    ) -> Result<usize, FeedError> {
        let ended_iso = ended_at.format_iso();
        let mut stmt = self
            .conn
            .prepare("UPDATE events SET status = 'ended', ended_at = ?1 WHERE territory_id = ?2 AND status = 'active'")
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(1, &ended_iso)
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(2, territory_id)
            .map_err(|message| FeedError::Database { message })?;
        stmt.step().map_err(|message| FeedError::Database { message })?;
        Ok(self.conn.changes())
    }

    pub fn report_interception(
        &mut self,
        event_id: &str,
        confirmed_by: &str,
        reliability: EventReliability,
        at: SimpleDateTime,
    ) -> Result<bool, FeedError> {
        let conf_src = validate_interception(true, Some(confirmed_by), reliability)?;
        let at_iso = at.format_iso();
        let mut stmt = self
            .conn
            .prepare(
                "UPDATE events SET status = 'intercepted', reliability = ?1, interception_confirmed_by = ?2, ended_at = ?3
                 WHERE event_id = ?4",
            )
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(1, reliability.as_str())
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(2, &conf_src)
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(3, &at_iso)
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(4, event_id)
            .map_err(|message| FeedError::Database { message })?;
        stmt.step().map_err(|message| FeedError::Database { message })?;
        Ok(self.conn.changes() > 0)
    }

    pub fn mark_read(&mut self, event_id: &str) -> Result<bool, FeedError> {
        let mut stmt = self
            .conn
            .prepare("UPDATE events SET is_read = 1 WHERE event_id = ?1")
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(1, event_id)
            .map_err(|message| FeedError::Database { message })?;
        stmt.step().map_err(|message| FeedError::Database { message })?;
        Ok(self.conn.changes() > 0)
    }

    pub fn mark_unread(&mut self, event_id: &str) -> Result<bool, FeedError> {
        let mut stmt = self
            .conn
            .prepare("UPDATE events SET is_read = 0 WHERE event_id = ?1")
            .map_err(|message| FeedError::Database { message })?;
        stmt.bind_text(1, event_id)
            .map_err(|message| FeedError::Database { message })?;
        stmt.step().map_err(|message| FeedError::Database { message })?;
        Ok(self.conn.changes() > 0)
    }

    pub fn mark_all_read(&mut self) -> Result<usize, FeedError> {
        let mut stmt = self
            .conn
            .prepare("UPDATE events SET is_read = 1 WHERE is_read = 0")
            .map_err(|message| FeedError::Database { message })?;
        stmt.step().map_err(|message| FeedError::Database { message })?;
        Ok(self.conn.changes())
    }

    pub fn total_count(&self) -> usize {
        let Ok(mut stmt) = self.conn.prepare("SELECT COUNT(*) FROM events") else {
            return 0;
        };
        if matches!(stmt.step(), Ok(StepResult::Row)) {
            stmt.column_i64(0).max(0) as usize
        } else {
            0
        }
    }

    pub fn unread_count(&self) -> usize {
        let Ok(mut stmt) = self.conn.prepare("SELECT COUNT(*) FROM events WHERE is_read = 0") else {
            return 0;
        };
        if matches!(stmt.step(), Ok(StepResult::Row)) {
            stmt.column_i64(0).max(0) as usize
        } else {
            0
        }
    }

    pub fn unread_count_filtered(&self, filter: &EventFilter) -> usize {
        let mut f = filter.clone();
        f.only_unread = true;
        f.limit = None;
        self.query(&f).len()
    }

    pub fn query(&self, filter: &EventFilter) -> Vec<FeedEvent> {
        let mut where_parts: Vec<String> = Vec::new();
        let mut text_binds: Vec<String> = Vec::new();

        if let Some(ref oid) = filter.oblast_widget_id {
            if !oid.trim().is_empty() {
                text_binds.push(oid.trim().to_string());
                where_parts.push(format!("oblast_widget_id = ?{}", text_binds.len()));
            }
        }
        if let Some(cat) = filter.category {
            text_binds.push(cat.id().to_string());
            where_parts.push(format!("category = ?{}", text_binds.len()));
        }
        if let Some(ref src) = filter.source {
            if !src.trim().is_empty() {
                text_binds.push(src.trim().to_string());
                where_parts.push(format!("source = ?{}", text_binds.len()));
            }
        }
        if filter.only_unread {
            where_parts.push("is_read = 0".to_string());
        }
        if !filter.include_ended {
            where_parts.push("status != 'ended'".to_string());
        }

        let where_sql = if where_parts.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", where_parts.join(" AND "))
        };
        let limit_sql = filter
            .limit
            .map(|n| format!("LIMIT {n}"))
            .unwrap_or_default();

        let sql = format!(
            "SELECT
                event_id, dedup_key, category, territory_id, oblast_widget_id,
                territory_name_uk, territory_name_en, source,
                received_at, received_at_epoch, reported_at, reported_at_epoch,
                status, reliability, is_read, summary_uk, summary_en,
                ended_at, interception_confirmed_by, seq
             FROM events
             {where_sql}
             ORDER BY COALESCE(reported_at_epoch, received_at_epoch) DESC,
                      received_at_epoch DESC,
                      seq DESC
             {limit_sql}"
        );

        let Ok(mut stmt) = self.conn.prepare(&sql) else {
            return Vec::new();
        };
        for (i, val) in text_binds.iter().enumerate() {
            if stmt.bind_text(i + 1, val).is_err() {
                return Vec::new();
            }
        }

        let mut out = Vec::new();
        while matches!(stmt.step(), Ok(StepResult::Row)) {
            out.push(row_to_event(&stmt));
        }
        out
    }

    /// Generates feed events for newly active alerts and completes active events when
    /// an oblast transitions back to `Clear`. Deduplication prevents duplicate rows.
    pub fn record_snapshot_diff(&mut self, prev: Option<&AlertSnapshot>, next: &AlertSnapshot) -> usize {
        let now = next.fetched_at.unwrap_or_else(SimpleDateTime::now_local);
        let source_label = if !next.active_source_label.is_empty() {
            next.active_source_label.clone()
        } else if !next.source.is_empty() {
            next.source.clone()
        } else {
            "TryvogaWidget".to_string()
        };

        let mut changed = 0usize;
        for info in REGIONS {
            let next_state = next.state_for_widget_id(info.id);
            let prev_state = prev.map(|p| p.state_for_widget_id(info.id));
            let kat = katottg_for_widget_id(info.id).unwrap_or(info.id);

            let became_active = next_state.is_active_threat()
                && !prev_state.map(|s| s.is_active_threat()).unwrap_or(false);
            if became_active {
                let category = next
                    .provider_response
                    .as_ref()
                    .and_then(|pr| pr.record_for_widget_id(info.id))
                    .and_then(|rec| rec.threat_category)
                    .unwrap_or(ThreatCategoryId::Unknown);
                let reported_at = next
                    .changed_at
                    .get(info.id)
                    .and_then(|s| parse_changed_timestamp(s))
                    .filter(|dt| dt.year > 1970);
                let has_conflict = next
                    .conflicts
                    .iter()
                    .any(|c| c.widget_id.as_deref() == Some(info.id));
                let reliability = if has_conflict {
                    EventReliability::Conflicting
                } else {
                    EventReliability::Official
                };
                let (sum_uk, sum_en) = match next_state {
                    TerritoryAlertState::Warning => (
                        "Жовтий рівень загрози".to_string(),
                        "Yellow alert level".to_string(),
                    ),
                    TerritoryAlertState::PartialAlert => (
                        "Часткова тривога в регіоні".to_string(),
                        "Partial alert in region".to_string(),
                    ),
                    _ => (
                        "Оголошено повітряну тривогу".to_string(),
                        "Air raid alert declared".to_string(),
                    ),
                };
                let ev = NewFeedEvent {
                    event_id: None,
                    category,
                    territory_id: kat.to_string(),
                    oblast_widget_id: Some(info.id.to_string()),
                    territory_name_uk: region_by_id(info.id).map(|r| r.name_uk).unwrap_or(info.id).to_string(),
                    territory_name_en: region_by_id(info.id).map(|r| r.name_en).unwrap_or(info.id).to_string(),
                    source: source_label.clone(),
                    received_at: now,
                    reported_at,
                    status: EventStatus::Active,
                    reliability,
                    summary_uk: sum_uk,
                    summary_en: sum_en,
                    interception_confirmed: false,
                    interception_confirmed_by: None,
                };
                if let Ok(IngestOutcome::Inserted(_)) = self.ingest(ev) {
                    changed += 1;
                }
            } else if next_state == TerritoryAlertState::Clear
                && prev_state.map(|s| s.is_active_threat()).unwrap_or(false)
            {
                if let Ok(n) = self.complete_active_for_territory(kat, now) {
                    changed += n;
                }
            }
        }
        changed
    }
}

fn row_to_event(stmt: &SqliteStatement<'_>) -> FeedEvent {
    let fallback_dt = SimpleDateTime::now_local();
    let rec_str = stmt.column_text(8);
    let rec_dt = parse_dt_or_default(&rec_str, fallback_dt);
    let rep_dt = stmt.column_opt_text(10).and_then(|s| parse_changed_timestamp(&s));
    let ended_dt = stmt.column_opt_text(17).and_then(|s| parse_changed_timestamp(&s));
    let cat_str = stmt.column_text(2);
    let category = ThreatCategoryId::from_canonical_id(&cat_str).unwrap_or(ThreatCategoryId::Unknown);

    FeedEvent {
        event_id: stmt.column_text(0),
        dedup_key: stmt.column_text(1),
        category,
        territory_id: stmt.column_text(3),
        oblast_widget_id: stmt.column_opt_text(4),
        territory_name_uk: stmt.column_text(5),
        territory_name_en: stmt.column_text(6),
        source: stmt.column_text(7),
        received_at: rec_dt,
        received_at_epoch: stmt.column_i64(9),
        reported_at: rep_dt,
        reported_at_epoch: stmt.column_opt_i64(11),
        status: EventStatus::from_db(&stmt.column_text(12)),
        reliability: EventReliability::from_db(&stmt.column_text(13)),
        is_read: stmt.column_i64(14) != 0,
        summary_uk: stmt.column_text(15),
        summary_en: stmt.column_text(16),
        ended_at: ended_dt,
        interception_confirmed_by: stmt.column_opt_text(18),
        seq: stmt.column_i64(19),
    }
}

// ============================================================================
// Offline unit tests (including real file-backed SQLite persistence)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{AlertProvider, FetchOptions, LocalJsonProvider};

    fn dt(h: u32, m: u32, s: u32) -> SimpleDateTime {
        SimpleDateTime {
            year: 2026,
            month: 12,
            day: 28,
            hour: h,
            minute: m,
            second: s,
        }
    }

    fn make_ev(
        id: Option<&str>,
        cat: ThreatCategoryId,
        oblast: &str,
        source: &str,
        received: SimpleDateTime,
        reported: Option<SimpleDateTime>,
        summary: &str,
    ) -> NewFeedEvent {
        let info = region_by_id(oblast).unwrap();
        NewFeedEvent {
            event_id: id.map(|s| s.to_string()),
            category: cat,
            territory_id: katottg_for_widget_id(oblast).unwrap_or(oblast).to_string(),
            oblast_widget_id: Some(oblast.to_string()),
            territory_name_uk: info.name_uk.to_string(),
            territory_name_en: info.name_en.to_string(),
            source: source.to_string(),
            received_at: received,
            reported_at: reported,
            status: EventStatus::Active,
            reliability: EventReliability::Official,
            summary_uk: summary.to_string(),
            summary_en: summary.to_string(),
            interception_confirmed: false,
            interception_confirmed_by: None,
        }
    }

    #[test]
    fn test_event_feed_create_sort_and_relative_time() {
        let mut feed = EventFeed::open_in_memory().expect("in-memory sqlite");
        assert!(!feed.sqlite_version().is_empty());

        feed.ingest(make_ev(Some("e1"), ThreatCategoryId::Shahed, "kyiv_oblast", "Source A", dt(1, 10, 0), Some(dt(1, 8, 0)), "Шахед на заході"))
            .unwrap();
        feed.ingest(make_ev(Some("e2"), ThreatCategoryId::Ballistic, "kharkiv", "Source A", dt(1, 12, 0), Some(dt(1, 11, 0)), "Загроза балістики"))
            .unwrap();
        feed.ingest(make_ev(Some("e3"), ThreatCategoryId::CruiseMissile, "lviv", "Source B", dt(1, 13, 0), Some(dt(1, 9, 30)), "Крилата ракета"))
            .unwrap();

        let rows = feed.query(&EventFilter::default());
        assert_eq!(rows.len(), 3);
        // Sorted newest-first by reported_at_epoch (e2: 01:11, e3: 01:09:30, e1: 01:08)
        assert_eq!(rows[0].event_id, "e2");
        assert_eq!(rows[1].event_id, "e3");
        assert_eq!(rows[2].event_id, "e1");

        assert_eq!(format_relative_time(dt(1, 12, 30), dt(1, 13, 0), false), "щойно");
        assert_eq!(format_relative_time(dt(1, 11, 0), dt(1, 13, 0), false), "2 хв тому");
        assert_eq!(format_relative_time(dt(1, 11, 0), dt(1, 13, 0), true), "2m ago");
        assert_eq!(format_relative_time(dt(0, 13, 0), dt(1, 13, 0), false), "1 год тому");
        assert_eq!(format_relative_time(SimpleDateTime { year: 2026, month: 12, day: 26, hour: 1, minute: 13, second: 0 }, dt(1, 13, 0), false), "2 дн тому");
    }

    #[test]
    fn test_event_feed_deduplication_by_id_and_content() {
        let mut feed = EventFeed::open_in_memory().unwrap();
        let o1 = feed
            .ingest(make_ev(Some("id_1"), ThreatCategoryId::Shahed, "rivne", "Feed X", dt(1, 10, 5), Some(dt(1, 10, 2)), "Група БПЛА"))
            .unwrap();
        assert!(matches!(o1, IngestOutcome::Inserted(_)));

        // Same explicit event_id -> Duplicate
        let o2 = feed
            .ingest(make_ev(Some("id_1"), ThreatCategoryId::Kab, "lviv", "Feed Y", dt(1, 12, 0), None, "Інший текст"))
            .unwrap();
        assert!(matches!(o2, IngestOutcome::Duplicate { ref existing_event_id } if existing_event_id == "id_1"));

        // Different event_id, same normalized content within same minute -> Duplicate
        let o3 = feed
            .ingest(make_ev(Some("id_2"), ThreatCategoryId::Shahed, "rivne", "feed x", dt(1, 10, 40), Some(dt(1, 10, 55)), "  група   бпла "))
            .unwrap();
        assert!(matches!(o3, IngestOutcome::Duplicate { ref existing_event_id } if existing_event_id == "id_1"));
        assert_eq!(feed.total_count(), 1);
    }

    #[test]
    fn test_event_feed_unread_counter_and_read_state_persistence() {
        let path = std::env::temp_dir().join(format!("tryvoga_feed_test_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);

        {
            let mut feed = EventFeed::open(&path).expect("open file sqlite");
            feed.ingest(make_ev(Some("p1"), ThreatCategoryId::Shahed, "kyiv_oblast", "Official", dt(1, 10, 0), None, "Тест 1"))
                .unwrap();
            feed.ingest(make_ev(Some("p2"), ThreatCategoryId::Kab, "kharkiv", "Official", dt(1, 11, 0), None, "Тест 2"))
                .unwrap();
            assert_eq!(feed.unread_count(), 2);
            assert!(feed.mark_read("p1").unwrap());
            assert_eq!(feed.unread_count(), 1);
        }

        // Reopen from disk to prove real SQLite persistence
        {
            let mut feed = EventFeed::open(&path).expect("reopen file sqlite");
            assert_eq!(feed.total_count(), 2);
            assert_eq!(feed.unread_count(), 1);
            let rows = feed.query(&EventFilter::default());
            let p1 = rows.iter().find(|r| r.event_id == "p1").unwrap();
            let p2 = rows.iter().find(|r| r.event_id == "p2").unwrap();
            assert!(p1.is_read);
            assert!(!p2.is_read);

            assert!(feed.mark_unread("p1").unwrap());
            assert_eq!(feed.unread_count(), 2);
            assert_eq!(feed.mark_all_read().unwrap(), 2);
            assert_eq!(feed.unread_count(), 0);
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_event_feed_event_completion_and_interception_confirmation_rule() {
        let mut feed = EventFeed::open_in_memory().unwrap();

        // Unconfirmed interception MUST be rejected on ingest
        let mut bad_int = make_ev(Some("int_bad"), ThreatCategoryId::CruiseMissile, "lviv", "Channel", dt(1, 10, 0), None, "Збито?");
        bad_int.status = EventStatus::Intercepted;
        bad_int.reliability = EventReliability::Unconfirmed;
        bad_int.interception_confirmed = false;
        assert!(matches!(
            feed.ingest(bad_int),
            Err(FeedError::UnconfirmedInterception { .. })
        ));
        assert_eq!(feed.total_count(), 0);

        // Unconfirmed reliability even with boolean true MUST be rejected
        let mut bad_rel = make_ev(Some("int_bad2"), ThreatCategoryId::Shahed, "lviv", "Rumor", dt(1, 10, 0), None, "Ніби збито");
        bad_rel.status = EventStatus::Intercepted;
        bad_rel.reliability = EventReliability::Unconfirmed;
        bad_rel.interception_confirmed = true;
        bad_rel.interception_confirmed_by = Some("Rumor".to_string());
        assert!(matches!(
            feed.ingest(bad_rel),
            Err(FeedError::UnconfirmedInterception { .. })
        ));

        // Explicitly confirmed official interception succeeds
        let mut ok_int = make_ev(Some("int_ok"), ThreatCategoryId::Shahed, "kyiv_city", "ППО / Офіційно", dt(1, 10, 5), None, "Ціль збито");
        ok_int.status = EventStatus::Intercepted;
        ok_int.reliability = EventReliability::Official;
        ok_int.interception_confirmed = true;
        ok_int.interception_confirmed_by = Some("Повітряні Сили ЗСУ".to_string());
        assert!(matches!(feed.ingest(ok_int), Ok(IngestOutcome::Inserted(_))));

        // Active event completion lifecycle
        feed.ingest(make_ev(Some("act_1"), ThreatCategoryId::Ballistic, "dnipro", "NEPTUN", dt(1, 10, 0), None, "Тривога")).unwrap();
        assert!(feed.complete_event("act_1", dt(1, 15, 0)).unwrap());
        let ended = feed.query(&EventFilter::default());
        let ev = ended.iter().find(|r| r.event_id == "act_1").unwrap();
        assert_eq!(ev.status, EventStatus::Ended);
        assert_eq!(ev.ended_at, Some(dt(1, 15, 0)));

        // report_interception rejects unconfirmed reliability and accepts Confirmed
        assert!(matches!(
            feed.report_interception("act_1", "Source", EventReliability::Conflicting, dt(1, 16, 0)),
            Err(FeedError::UnconfirmedInterception { .. })
        ));
        assert!(feed.report_interception("act_1", "ППО", EventReliability::Confirmed, dt(1, 16, 0)).unwrap());
    }

    #[test]
    fn test_event_feed_filters_by_oblast_category_and_unread() {
        let mut feed = EventFeed::open_in_memory().unwrap();
        feed.ingest(make_ev(Some("f1"), ThreatCategoryId::Shahed, "rivne", "A", dt(1, 10, 0), None, "1")).unwrap();
        feed.ingest(make_ev(Some("f2"), ThreatCategoryId::Kab, "kharkiv", "B", dt(1, 11, 0), None, "2")).unwrap();
        feed.ingest(make_ev(Some("f3"), ThreatCategoryId::Shahed, "kharkiv", "A", dt(1, 12, 0), None, "3")).unwrap();
        feed.mark_read("f3").unwrap();
        feed.complete_event("f1", dt(1, 13, 0)).unwrap();

        let by_obl = feed.query(&EventFilter {
            oblast_widget_id: Some("kharkiv".to_string()),
            ..Default::default()
        });
        assert_eq!(by_obl.len(), 2);

        let by_cat = feed.query(&EventFilter {
            category: Some(ThreatCategoryId::Shahed),
            ..Default::default()
        });
        assert_eq!(by_cat.len(), 2);

        let active_unread = feed.query(&EventFilter {
            only_unread: true,
            include_ended: false,
            ..Default::default()
        });
        assert_eq!(active_unread.len(), 1);
        assert_eq!(active_unread[0].event_id, "f2");
        assert_eq!(
            feed.unread_count_filtered(&EventFilter {
                oblast_widget_id: Some("kharkiv".to_string()),
                ..Default::default()
            }),
            1
        );
    }

    #[test]
    fn test_event_feed_ingests_alert_snapshot_transitions_without_duplicates() {
        let json1 = r#"{
            "source": "Feed1",
            "territories": [
                {"id": "UA56000000000066151", "level": "oblast", "widget_id": "rivne", "state": "alert", "changed_at": "2026-12-28 01:05:00", "threat_category": "Shahed-136"},
                {"id": "UA46000000000026241", "level": "oblast", "widget_id": "lviv", "state": "clear"}
            ]
        }"#;
        let json2 = r#"{
            "source": "Feed1",
            "territories": [
                {"id": "UA56000000000066151", "level": "oblast", "widget_id": "rivne", "state": "clear"},
                {"id": "UA46000000000026241", "level": "oblast", "widget_id": "lviv", "state": "clear"}
            ]
        }"#;
        let r1 = LocalJsonProvider::from_json_str("f1", "Feed1", json1)
            .fetch_statuses(FetchOptions::default())
            .unwrap();
        let r2 = LocalJsonProvider::from_json_str("f1", "Feed1", json2)
            .fetch_statuses(FetchOptions::default())
            .unwrap();
        let s1 = AlertSnapshot::from_provider_response(r1);
        let s2 = AlertSnapshot::from_provider_response(r2);

        let mut feed = EventFeed::open_in_memory().unwrap();
        assert_eq!(feed.record_snapshot_diff(None, &s1), 1);
        // Same snapshot again -> zero new events
        assert_eq!(feed.record_snapshot_diff(Some(&s1), &s1), 0);
        assert_eq!(feed.total_count(), 1);
        // Transition to clear -> ends active event
        assert_eq!(feed.record_snapshot_diff(Some(&s1), &s2), 1);
        let rows = feed.query(&EventFilter::default());
        assert_eq!(rows[0].status, EventStatus::Ended);
        assert_eq!(rows[0].category, ThreatCategoryId::Shahed);
    }
}
