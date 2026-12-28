//! Centralized multi-provider orchestration, freshness enforcement, automatic failover,
//! and conflict-preserving reconciliation.
//!
//! Guarantees:
//! - Stale responses are rejected via [`FreshnessPolicy`] and NEVER returned as current data.
//! - When the primary provider fails or returns stale data in [`ProviderSelectionMode::Auto`],
//!   [`ProviderManager`] fails over to the configured fallback (and then any other registered
//!   provider) while preserving the primary error for diagnostics.
//! - In [`ProviderSelectionMode::Manual`], only the explicitly selected provider is queried.
//! - When two or more fresh sources disagree on a territory's status, [`reconcile_responses`]
//!   marks that territory [`TerritoryAlertState::Uncertain`] and records a [`StatusConflict`]
//!   instead of silently hiding the disagreement.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::api::{parse_changed_timestamp, SimpleDateTime};
use crate::map_renderer::AdminLevel;
use crate::provider::{
    validate_provider_response, AlertProvider, FetchOptions, ProviderError, ProviderGranularity,
    ProviderResponse, ProviderSourceInfo, ResponseTiming, TerritoryAlertRecord,
    TerritoryAlertState,
};
use crate::threat_categories::ThreatCategoryId;

// ============================================================================
// Configuration & clock abstraction
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderSelectionMode {
    Auto,
    Manual,
}

impl ProviderSelectionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }

    pub fn from_key_or_default(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Self::Manual,
            _ => Self::Auto,
        }
    }

    pub fn display_label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Auto, false) => "Авто (з резервом)",
            (Self::Auto, true) => "Auto (with fallback)",
            (Self::Manual, false) => "Ручний",
            (Self::Manual, true) => "Manual",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreshnessPolicy {
    /// Maximum allowed age for `timing.source_updated_at` in seconds.
    /// Default is 6 hours because event-change APIs (e.g. NEPTUN) update `updatedAt`
    /// only when an alert changes, not on every heartbeat.
    pub max_source_age_sec: u64,
    /// Maximum allowed age for local `timing.fetched_at` in seconds.
    pub max_cache_age_sec: u64,
}

impl Default for FreshnessPolicy {
    fn default() -> Self {
        Self {
            max_source_age_sec: 6 * 3600,
            max_cache_age_sec: 120,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderManagerConfig {
    pub mode: ProviderSelectionMode,
    pub primary_id: String,
    pub fallback_id: Option<String>,
    pub freshness: FreshnessPolicy,
}

impl Default for ProviderManagerConfig {
    fn default() -> Self {
        Self {
            mode: ProviderSelectionMode::Auto,
            primary_id: "ubilling".to_string(),
            fallback_id: Some("neptun".to_string()),
            freshness: FreshnessPolicy::default(),
        }
    }
}

pub trait ManagerClock: Send + Sync {
    fn now_utc(&self) -> SimpleDateTime;
    fn now_local(&self) -> SimpleDateTime;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemManagerClock;

impl ManagerClock for SystemManagerClock {
    fn now_utc(&self) -> SimpleDateTime {
        SimpleDateTime::now_utc()
    }

    fn now_local(&self) -> SimpleDateTime {
        SimpleDateTime::now_local()
    }
}

// ============================================================================
// Health & conflict models
// ============================================================================

#[derive(Debug, Clone)]
pub struct ProviderHealth {
    pub id: String,
    pub display_name: String,
    pub available: bool,
    pub last_error: Option<ProviderError>,
    pub last_checked_at: Option<SimpleDateTime>,
    pub last_success_at: Option<SimpleDateTime>,
    pub last_latency_ms: Option<u64>,
    pub consecutive_failures: u32,
}

impl ProviderHealth {
    fn new(info: &ProviderSourceInfo) -> Self {
        Self {
            id: info.id.clone(),
            display_name: info.display_name.clone(),
            available: false,
            last_error: None,
            last_checked_at: None,
            last_success_at: None,
            last_latency_ms: None,
            consecutive_failures: 0,
        }
    }

    fn record_success(&mut self, checked_at: SimpleDateTime, latency_ms: u64) {
        self.available = true;
        self.last_error = None;
        self.last_checked_at = Some(checked_at);
        self.last_success_at = Some(checked_at);
        self.last_latency_ms = Some(latency_ms);
        self.consecutive_failures = 0;
    }

    fn record_failure(&mut self, checked_at: SimpleDateTime, err: ProviderError) {
        self.available = false;
        self.last_error = Some(err);
        self.last_checked_at = Some(checked_at);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusConflict {
    pub territory_id: String,
    pub widget_id: Option<String>,
    pub level: AdminLevel,
    /// `(source_label, observed_state)` pairs for every disagreeing source with data.
    pub observations: Vec<(String, TerritoryAlertState)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConflictResolutionReport {
    pub conflicts: Vec<StatusConflict>,
    pub sources_used: Vec<String>,
}

impl ConflictResolutionReport {
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }

    pub fn conflict_for_widget_id(&self, widget_id: &str) -> Option<&StatusConflict> {
        self.conflicts
            .iter()
            .find(|c| c.widget_id.as_deref() == Some(widget_id))
    }

    pub fn conflict_for_territory_id(&self, id: &str) -> Option<&StatusConflict> {
        self.conflicts.iter().find(|c| c.territory_id == id)
    }
}

#[derive(Debug, Clone)]
pub struct ManagedFetchResult {
    pub response: Option<ProviderResponse>,
    pub active_provider_id: Option<String>,
    pub active_source_label: String,
    pub used_fallback: bool,
    pub primary_error: Option<ProviderError>,
    pub errors: Vec<(String, ProviderError)>,
    pub last_success_at: Option<SimpleDateTime>,
    pub conflicts: ConflictResolutionReport,
    pub health: HashMap<String, ProviderHealth>,
}

impl ManagedFetchResult {
    pub fn has_data(&self) -> bool {
        self.response.is_some()
    }
}

// ============================================================================
// Conflict-preserving reconciliation
// ============================================================================

fn canonical_territory_key(rec: &TerritoryAlertRecord) -> String {
    if rec.level == AdminLevel::Oblast {
        if let Some(ref wid) = rec.widget_id {
            return format!("oblast:{wid}");
        }
    }
    format!("id:{}", rec.id)
}

fn granularity_rank(g: ProviderGranularity) -> u8 {
    match g {
        ProviderGranularity::Oblast => 1,
        ProviderGranularity::District => 2,
        ProviderGranularity::Hromada => 3,
    }
}

/// Combines multiple fresh [`ProviderResponse`]s without hiding disagreements.
///
/// Rules:
/// - `NoData` from one source is ignored when another source supplies a concrete status.
/// - If all sources with data agree, that status is preserved.
/// - If two or more sources with data disagree on a territory, the reconciled status is
///   [`TerritoryAlertState::Uncertain`] and a [`StatusConflict`] entry is emitted.
pub fn reconcile_responses(
    responses: &[&ProviderResponse],
) -> (ProviderResponse, ConflictResolutionReport) {
    assert!(
        !responses.is_empty(),
        "reconcile_responses requires at least one response"
    );

    if responses.len() == 1 {
        let single = responses[0].clone();
        let src_label = single
            .raw_source_label
            .clone()
            .unwrap_or_else(|| single.source.display_name.clone());
        return (
            single,
            ConflictResolutionReport {
                conflicts: Vec::new(),
                sources_used: vec![src_label],
            },
        );
    }

    let sources_used: Vec<String> = responses
        .iter()
        .map(|r| {
            r.raw_source_label
                .clone()
                .unwrap_or_else(|| r.source.display_name.clone())
        })
        .collect();

    // Group observations deterministically by canonical territory key.
    let mut grouped: BTreeMap<String, Vec<(usize, &TerritoryAlertRecord)>> = BTreeMap::new();
    for (src_idx, resp) in responses.iter().enumerate() {
        for rec in resp.records.values() {
            grouped
                .entry(canonical_territory_key(rec))
                .or_default()
                .push((src_idx, rec));
        }
    }

    let mut records = HashMap::with_capacity(grouped.len());
    let mut by_widget_id = HashMap::new();
    let mut conflicts = Vec::new();
    let mut unmapped_set: HashSet<String> = HashSet::new();
    for r in responses {
        for u in &r.unmapped_keys {
            unmapped_set.insert(u.clone());
        }
    }

    for (_key, obs) in grouped {
        // Choose canonical ID & metadata from the first record, preferring KATOTTG (`UA...`).
        let base = obs
            .iter()
            .map(|(_, r)| *r)
            .find(|r| r.id.starts_with("UA"))
            .unwrap_or(obs[0].1);

        let mut known_states: Vec<(String, TerritoryAlertState)> = Vec::new();
        let mut distinct_states: HashSet<TerritoryAlertState> = HashSet::new();
        let mut distinct_categories: HashSet<ThreatCategoryId> = HashSet::new();
        let mut changed_at = base.changed_at.clone();
        let mut alert_type = base.alert_type.clone();
        let mut raw_name = base.raw_name.clone();
        let widget_id = obs.iter().find_map(|(_, r)| r.widget_id.clone());

        for (src_idx, rec) in &obs {
            if changed_at.is_none() && rec.changed_at.is_some() {
                changed_at = rec.changed_at.clone();
            }
            if alert_type.is_none() && rec.alert_type.is_some() {
                alert_type = rec.alert_type.clone();
            }
            if raw_name.is_none() && rec.raw_name.is_some() {
                raw_name = rec.raw_name.clone();
            }
            if let Some(cat) = rec.threat_category {
                distinct_categories.insert(cat);
            }
            if rec.state != TerritoryAlertState::NoData {
                known_states.push((sources_used[*src_idx].clone(), rec.state));
                distinct_states.insert(rec.state);
            }
        }

        let final_state = if distinct_states.is_empty() {
            TerritoryAlertState::NoData
        } else if distinct_states.len() == 1 {
            *distinct_states.iter().next().unwrap()
        } else {
            conflicts.push(StatusConflict {
                territory_id: base.id.clone(),
                widget_id: widget_id.clone(),
                level: base.level,
                observations: known_states,
            });
            TerritoryAlertState::Uncertain
        };

        let final_threat_category = if distinct_categories.is_empty() {
            None
        } else if distinct_categories.len() == 1 {
            distinct_categories.into_iter().next()
        } else {
            // Preserve uncertainty when providers report conflicting categories
            Some(ThreatCategoryId::Unknown)
        };

        if let Some(ref wid) = widget_id {
            by_widget_id.insert(wid.clone(), base.id.clone());
        }

        let final_changed = if final_state == TerritoryAlertState::Uncertain {
            None
        } else {
            changed_at
        };

        records.insert(
            base.id.clone(),
            TerritoryAlertRecord {
                id: base.id.clone(),
                widget_id,
                level: base.level,
                state: final_state,
                changed_at: final_changed,
                alert_type: if final_state == TerritoryAlertState::Uncertain {
                    Some("conflict".to_string())
                } else {
                    alert_type
                },
                threat_category: final_threat_category,
                raw_name,
            },
        );
    }

    let max_granularity = responses
        .iter()
        .map(|r| r.source.max_granularity)
        .max_by_key(|g| granularity_rank(*g))
        .unwrap_or(ProviderGranularity::Oblast);
    let min_poll_interval_sec = responses
        .iter()
        .map(|r| r.source.min_poll_interval_sec)
        .max()
        .unwrap_or(15);
    let attribution = responses
        .iter()
        .map(|r| r.source.attribution.as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" | ");
    let mut unmapped_keys: Vec<String> = unmapped_set.into_iter().collect();
    unmapped_keys.sort();

    let combined_label = sources_used.join(" + ");
    let first = responses[0];
    let combined = ProviderResponse {
        source: ProviderSourceInfo {
            id: "reconciled".to_string(),
            display_name: combined_label,
            base_url: None,
            max_granularity,
            requires_auth: responses.iter().any(|r| r.source.requires_auth),
            min_poll_interval_sec,
            attribution,
        },
        timing: ResponseTiming {
            fetched_at: first.timing.fetched_at,
            source_updated_at: responses
                .iter()
                .find_map(|r| r.timing.source_updated_at.clone()),
            latency_ms: responses
                .iter()
                .map(|r| r.timing.latency_ms)
                .max()
                .unwrap_or(0),
        },
        records,
        by_widget_id,
        unmapped_keys,
        raw_source_label: None,
    };

    (
        combined,
        ConflictResolutionReport {
            conflicts,
            sources_used,
        },
    )
}

// ============================================================================
// ProviderManager
// ============================================================================

pub struct ProviderManager {
    config: ProviderManagerConfig,
    providers: Vec<(String, Arc<dyn AlertProvider>)>,
    health: HashMap<String, ProviderHealth>,
    clock: Arc<dyn ManagerClock>,
}

impl ProviderManager {
    pub fn new(config: ProviderManagerConfig) -> Self {
        Self::with_clock(config, Arc::new(SystemManagerClock))
    }

    pub fn with_clock(config: ProviderManagerConfig, clock: Arc<dyn ManagerClock>) -> Self {
        Self {
            config,
            providers: Vec::new(),
            health: HashMap::new(),
            clock,
        }
    }

    pub fn config(&self) -> &ProviderManagerConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: ProviderManagerConfig) {
        self.config = config;
    }

    pub fn register(&mut self, provider: Arc<dyn AlertProvider>) {
        let id = provider.source_info().id;
        self.register_with_id(id, provider);
    }

    pub fn register_with_id(&mut self, id: impl Into<String>, provider: Arc<dyn AlertProvider>) {
        let id = id.into();
        let info = provider.source_info();
        self.health
            .entry(id.clone())
            .or_insert_with(|| ProviderHealth::new(&info));
        if let Some(pos) = self.providers.iter().position(|(pid, _)| pid == &id) {
            self.providers[pos] = (id, provider);
        } else {
            self.providers.push((id, provider));
        }
    }

    fn get_provider(&self, id: &str) -> Option<Arc<dyn AlertProvider>> {
        if let Some((_, p)) = self.providers.iter().find(|(pid, _)| pid == id) {
            return Some(Arc::clone(p));
        }
        let prefix = format!("{id}:");
        self.providers
            .iter()
            .find(|(pid, _)| pid.starts_with(&prefix))
            .map(|(_, p)| Arc::clone(p))
    }

    pub fn health(&self, id: &str) -> Option<&ProviderHealth> {
        self.health.get(id)
    }

    pub fn all_health(&self) -> &HashMap<String, ProviderHealth> {
        &self.health
    }

    pub fn last_success_at(&self, id: &str) -> Option<SimpleDateTime> {
        self.health.get(id).and_then(|h| h.last_success_at)
    }

    pub fn overall_last_success_at(&self) -> Option<SimpleDateTime> {
        self.health
            .values()
            .filter_map(|h| h.last_success_at)
            .max_by_key(|dt| dt.to_epoch_seconds())
    }

    /// Validates both local fetch age and upstream `source_updated_at` against `FreshnessPolicy`.
    pub fn check_freshness(&self, resp: &ProviderResponse) -> Result<(), ProviderError> {
        let policy = self.config.freshness;

        if policy.max_cache_age_sec > 0 {
            let now_local = self.clock.now_local();
            let cache_age = (now_local.to_epoch_seconds() - resp.timing.fetched_at.to_epoch_seconds())
                .max(0) as u64;
            if cache_age > policy.max_cache_age_sec {
                return Err(ProviderError::StaleData {
                    age_sec: cache_age,
                    max_age_sec: policy.max_cache_age_sec,
                    message: format!(
                        "Cached response from '{}' is {cache_age}s old (limit {}s)",
                        resp.source.id, policy.max_cache_age_sec
                    ),
                });
            }
        }

        if policy.max_source_age_sec > 0 {
            if let Some(ref raw_ts) = resp.timing.source_updated_at {
                if let Some(dt) = parse_changed_timestamp(raw_ts) {
                    if dt.year <= 1970 {
                        return Err(ProviderError::StaleData {
                            age_sec: u64::MAX,
                            max_age_sec: policy.max_source_age_sec,
                            message: format!(
                                "Source '{}' returned placeholder epoch timestamp '{raw_ts}'",
                                resp.source.id
                            ),
                        });
                    }
                    let is_utc = raw_ts.trim().ends_with('Z');
                    let now_ref = if is_utc {
                        self.clock.now_utc()
                    } else {
                        self.clock.now_local()
                    };
                    let src_age = (now_ref.to_epoch_seconds() - dt.to_epoch_seconds()).max(0) as u64;
                    if src_age > policy.max_source_age_sec {
                        return Err(ProviderError::StaleData {
                            age_sec: src_age,
                            max_age_sec: policy.max_source_age_sec,
                            message: format!(
                                "Source '{}' data is {src_age}s old (limit {}s)",
                                resp.source.id, policy.max_source_age_sec
                            ),
                        });
                    }
                }
            }
        }

        Ok(())
    }

    /// Probes a single registered provider, validating schema and freshness, and updates its health.
    pub fn check_availability(
        &mut self,
        id: &str,
        options: FetchOptions,
    ) -> Result<ProviderResponse, ProviderError> {
        let checked_at = self.clock.now_local();
        let Some(provider) = self.get_provider(id) else {
            return Err(ProviderError::Network {
                message: format!("Provider '{id}' is not registered"),
            });
        };
        let info = provider.source_info();
        self.health
            .entry(id.to_string())
            .or_insert_with(|| ProviderHealth::new(&info));

        match provider
            .fetch_statuses(options)
            .and_then(|resp| {
                validate_provider_response(&resp)?;
                self.check_freshness(&resp)?;
                Ok(resp)
            }) {
            Ok(resp) => {
                let lat = resp.timing.latency_ms;
                let entry = self
                    .health
                    .entry(id.to_string())
                    .or_insert_with(|| ProviderHealth::new(&info));
                entry.record_success(checked_at, lat);
                Ok(resp)
            }
            Err(err) => {
                let entry = self
                    .health
                    .entry(id.to_string())
                    .or_insert_with(|| ProviderHealth::new(&info));
                entry.record_failure(checked_at, err.clone());
                Err(err)
            }
        }
    }

    fn candidate_ids(&self) -> Vec<String> {
        let mut order = Vec::new();
        let mut push_unique = |id: &str| {
            let trimmed = id.trim();
            if !trimmed.is_empty() && !order.iter().any(|existing: &String| existing == trimmed) {
                order.push(trimmed.to_string());
            }
        };

        push_unique(&self.config.primary_id);
        if self.config.mode == ProviderSelectionMode::Auto {
            if let Some(ref fb) = self.config.fallback_id {
                push_unique(fb);
            }
            for (pid, _) in &self.providers {
                push_unique(pid);
            }
        }
        order
    }

    /// Primary-with-failover fetch:
    /// - In `Auto` mode, tries primary, then fallback, then remaining registered providers.
    /// - In `Manual` mode, tries only `config.primary_id`.
    /// - Rejects stale responses so stale data is NEVER returned as current.
    pub fn fetch(&mut self, options: FetchOptions) -> ManagedFetchResult {
        let candidates = self.candidate_ids();
        let mut errors: Vec<(String, ProviderError)> = Vec::new();
        let mut primary_error: Option<ProviderError> = None;

        for cid in candidates {
            match self.check_availability(&cid, options) {
                Ok(resp) => {
                    let used_fallback = cid != self.config.primary_id;
                    let active_label = resp
                        .raw_source_label
                        .clone()
                        .unwrap_or_else(|| resp.source.display_name.clone());
                    let last_success = self
                        .last_success_at(&cid)
                        .or_else(|| self.overall_last_success_at());
                    return ManagedFetchResult {
                        response: Some(resp),
                        active_provider_id: Some(cid),
                        active_source_label: active_label.clone(),
                        used_fallback,
                        primary_error,
                        errors,
                        last_success_at: last_success,
                        conflicts: ConflictResolutionReport {
                            conflicts: Vec::new(),
                            sources_used: vec![active_label],
                        },
                        health: self.health.clone(),
                    };
                }
                Err(err) => {
                    if cid == self.config.primary_id {
                        primary_error = Some(err.clone());
                    }
                    errors.push((cid, err));
                }
            }
        }

        ManagedFetchResult {
            response: None,
            active_provider_id: None,
            active_source_label: String::new(),
            used_fallback: false,
            primary_error,
            errors,
            last_success_at: self.overall_last_success_at(),
            conflicts: ConflictResolutionReport::default(),
            health: self.health.clone(),
        }
    }

    /// Queries all eligible providers and reconciles their fresh responses,
    /// explicitly surfacing disagreements as [`TerritoryAlertState::Uncertain`].
    pub fn fetch_and_reconcile(&mut self, options: FetchOptions) -> ManagedFetchResult {
        let candidates = self.candidate_ids();
        let mut errors: Vec<(String, ProviderError)> = Vec::new();
        let mut primary_error: Option<ProviderError> = None;
        let mut ok_responses: Vec<(String, ProviderResponse)> = Vec::new();

        for cid in candidates {
            match self.check_availability(&cid, options) {
                Ok(resp) => ok_responses.push((cid, resp)),
                Err(err) => {
                    if cid == self.config.primary_id {
                        primary_error = Some(err.clone());
                    }
                    errors.push((cid, err));
                }
            }
        }

        if ok_responses.is_empty() {
            return ManagedFetchResult {
                response: None,
                active_provider_id: None,
                active_source_label: String::new(),
                used_fallback: false,
                primary_error,
                errors,
                last_success_at: self.overall_last_success_at(),
                conflicts: ConflictResolutionReport::default(),
                health: self.health.clone(),
            };
        }

        let refs: Vec<&ProviderResponse> = ok_responses.iter().map(|(_, r)| r).collect();
        let (reconciled, conflicts) = reconcile_responses(&refs);
        let first_id = ok_responses[0].0.clone();
        let used_fallback = first_id != self.config.primary_id;
        let active_provider_id = if ok_responses.len() == 1 {
            Some(first_id.clone())
        } else {
            Some("reconciled".to_string())
        };
        let active_source_label = reconciled
            .raw_source_label
            .clone()
            .unwrap_or_else(|| reconciled.source.display_name.clone());

        ManagedFetchResult {
            response: Some(reconciled),
            active_provider_id,
            active_source_label,
            used_fallback,
            primary_error,
            errors,
            last_success_at: self.overall_last_success_at(),
            conflicts,
            health: self.health.clone(),
        }
    }
}

// ============================================================================
// Offline unit tests (zero network usage)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::LocalJsonProvider;

    struct FixedClock {
        utc: SimpleDateTime,
        local: SimpleDateTime,
    }

    impl ManagerClock for FixedClock {
        fn now_utc(&self) -> SimpleDateTime {
            self.utc
        }
        fn now_local(&self) -> SimpleDateTime {
            self.local
        }
    }

    fn fixed_clock(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Arc<dyn ManagerClock> {
        let dt = SimpleDateTime {
            year: y,
            month: mo,
            day: d,
            hour: h,
            minute: mi,
            second: s,
        };
        Arc::new(FixedClock { utc: dt, local: dt })
    }

    struct DynamicProvider {
        info: ProviderSourceInfo,
        json: String,
        fetched_at: SimpleDateTime,
        fail_with: Option<ProviderError>,
    }

    impl DynamicProvider {
        fn ok(id: &str, name: &str, json: &str, fetched_at: SimpleDateTime) -> Arc<Self> {
            Arc::new(Self {
                info: ProviderSourceInfo {
                    id: id.to_string(),
                    display_name: name.to_string(),
                    base_url: None,
                    max_granularity: ProviderGranularity::Hromada,
                    requires_auth: false,
                    min_poll_interval_sec: 1,
                    attribution: name.to_string(),
                },
                json: json.to_string(),
                fetched_at,
                fail_with: None,
            })
        }
    }

    impl AlertProvider for DynamicProvider {
        fn source_info(&self) -> ProviderSourceInfo {
            self.info.clone()
        }

        fn fetch_statuses(&self, options: FetchOptions) -> Result<ProviderResponse, ProviderError> {
            if let Some(ref e) = self.fail_with {
                return Err(e.clone());
            }
            let mut resp = crate::provider::parse_and_validate_json_payload(
                &self.json,
                self.info.clone(),
                12,
                options,
            )?;
            resp.timing.fetched_at = self.fetched_at;
            Ok(resp)
        }
    }

    const NOW_DT: SimpleDateTime = SimpleDateTime {
        year: 2026,
        month: 12,
        day: 28,
        hour: 1,
        minute: 15,
        second: 0,
    };

    const FRESH_PRIMARY_JSON: &str = r#"{
        "updated_at": "2026-12-28 01:14:00",
        "source": "Primary API",
        "territories": [
            {"id": "UA56000000000066151", "level": "oblast", "widget_id": "rivne", "state": "clear"},
            {"id": "UA32000000000030281", "level": "oblast", "widget_id": "kyiv_oblast", "state": "alert"},
            {"id": "UA01000000000013043", "level": "oblast", "widget_id": "crimea", "state": "no_data"}
        ]
    }"#;

    const FRESH_FALLBACK_JSON: &str = r#"{
        "updated_at": "2026-12-28 01:14:30",
        "source": "Fallback API",
        "territories": [
            {"id": "UA56000000000066151", "level": "oblast", "widget_id": "rivne", "state": "alert"},
            {"id": "UA32000000000030281", "level": "oblast", "widget_id": "kyiv_oblast", "state": "alert"},
            {"id": "UA46000000000026241", "level": "oblast", "widget_id": "lviv", "state": "clear"}
        ]
    }"#;

    const STALE_SOURCE_JSON: &str = r#"{
        "updated_at": "2026-12-27 10:00:00",
        "source": "Stale Source",
        "territories": [
            {"id": "UA56000000000066151", "level": "oblast", "widget_id": "rivne", "state": "clear"}
        ]
    }"#;

    #[test]
    fn test_auto_failover_primary_down_switches_to_fresh_fallback() {
        let cfg = ProviderManagerConfig {
            mode: ProviderSelectionMode::Auto,
            primary_id: "primary".to_string(),
            fallback_id: Some("fallback".to_string()),
            freshness: FreshnessPolicy {
                max_source_age_sec: 300,
                max_cache_age_sec: 120,
            },
        };
        let mut mgr = ProviderManager::with_clock(cfg, fixed_clock(2026, 12, 28, 1, 15, 0));
        mgr.register(Arc::new(LocalJsonProvider::simulated_http_error("primary", 503)));
        mgr.register(DynamicProvider::ok(
            "fallback",
            "Fallback API",
            FRESH_FALLBACK_JSON,
            NOW_DT,
        ));

        let res = mgr.fetch(FetchOptions::default());
        assert!(res.has_data());
        assert!(res.used_fallback);
        assert_eq!(res.active_provider_id.as_deref(), Some("fallback"));
        assert_eq!(res.active_source_label, "Fallback API");
        assert!(matches!(
            res.primary_error,
            Some(ProviderError::HttpStatus { status_code: 503, .. })
        ));
        assert!(res.last_success_at.is_some());
        assert_eq!(res.health.get("primary").unwrap().available, false);
        assert_eq!(res.health.get("fallback").unwrap().available, true);
    }

    #[test]
    fn test_primary_stale_data_rejected_and_never_shown_as_current() {
        let cfg = ProviderManagerConfig {
            mode: ProviderSelectionMode::Auto,
            primary_id: "stale_src".to_string(),
            fallback_id: Some("stale_cache".to_string()),
            freshness: FreshnessPolicy {
                max_source_age_sec: 300,
                max_cache_age_sec: 60,
            },
        };
        let old_fetch = SimpleDateTime {
            year: 2026,
            month: 12,
            day: 28,
            hour: 1,
            minute: 10,
            second: 0,
        };
        let mut mgr = ProviderManager::with_clock(cfg, fixed_clock(2026, 12, 28, 1, 15, 0));
        mgr.register(DynamicProvider::ok(
            "stale_src",
            "Stale Source",
            STALE_SOURCE_JSON,
            NOW_DT,
        ));
        mgr.register(DynamicProvider::ok(
            "stale_cache",
            "Stale Cache",
            FRESH_PRIMARY_JSON,
            old_fetch,
        ));

        let res = mgr.fetch(FetchOptions::default());
        // BOTH providers are stale, so response MUST be None (never showing stale data as current)
        assert!(res.response.is_none());
        assert!(res.active_provider_id.is_none());
        assert!(matches!(res.primary_error, Some(ProviderError::StaleData { .. })));
        assert_eq!(res.errors.len(), 2);
        assert!(res.errors.iter().all(|(_, e)| e.is_stale()));
    }

    #[test]
    fn test_manual_mode_uses_only_selected_provider_and_reports_error() {
        let cfg = ProviderManagerConfig {
            mode: ProviderSelectionMode::Manual,
            primary_id: "primary".to_string(),
            fallback_id: Some("fallback".to_string()),
            freshness: FreshnessPolicy {
                max_source_age_sec: 300,
                max_cache_age_sec: 120,
            },
        };
        let mut mgr = ProviderManager::with_clock(cfg, fixed_clock(2026, 12, 28, 1, 15, 0));
        mgr.register(Arc::new(LocalJsonProvider::simulated_http_429("primary", Some(45))));
        mgr.register(DynamicProvider::ok(
            "fallback",
            "Fallback API",
            FRESH_FALLBACK_JSON,
            NOW_DT,
        ));

        let res = mgr.fetch(FetchOptions::default());
        assert!(res.response.is_none());
        assert!(!res.used_fallback);
        assert_eq!(res.errors.len(), 1);
        assert!(res.primary_error.unwrap().is_rate_limited());
        // Fallback was never probed in manual mode
        assert!(res.health.get("fallback").unwrap().last_checked_at.is_none());
    }

    #[test]
    fn test_availability_check_updates_provider_health() {
        let cfg = ProviderManagerConfig::default();
        let mut mgr = ProviderManager::with_clock(cfg, fixed_clock(2026, 12, 28, 1, 15, 0));
        mgr.register(DynamicProvider::ok(
            "ubilling",
            "Ubilling API",
            FRESH_PRIMARY_JSON,
            NOW_DT,
        ));
        mgr.register(Arc::new(LocalJsonProvider::simulated_timeout("neptun", 20_000)));

        let ok = mgr.check_availability("ubilling", FetchOptions::default());
        assert!(ok.is_ok());
        let h_ub = mgr.health("ubilling").unwrap();
        assert!(h_ub.available);
        assert_eq!(h_ub.consecutive_failures, 0);
        assert_eq!(h_ub.last_success_at, Some(NOW_DT));

        let err = mgr.check_availability("neptun", FetchOptions::default());
        assert!(matches!(err, Err(ProviderError::Timeout { .. })));
        let h_nep = mgr.health("neptun").unwrap();
        assert!(!h_nep.available);
        assert_eq!(h_nep.consecutive_failures, 1);
        assert!(h_nep.last_success_at.is_none());
    }

    #[test]
    fn test_conflicting_sources_preserve_uncertainty_without_hiding() {
        let r1 = DynamicProvider::ok("p1", "Primary API", FRESH_PRIMARY_JSON, NOW_DT)
            .fetch_default()
            .unwrap();
        let r2 = DynamicProvider::ok("p2", "Fallback API", FRESH_FALLBACK_JSON, NOW_DT)
            .fetch_default()
            .unwrap();

        let (combined, report) = reconcile_responses(&[&r1, &r2]);
        assert!(report.has_conflicts());
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(combined.source.id, "reconciled");

        // Rivne disagrees (clear vs alert) -> MUST be Uncertain, NEVER silently Clear or Alert
        assert_eq!(combined.state_for_widget_id("rivne"), TerritoryAlertState::Uncertain);
        let c = report.conflict_for_widget_id("rivne").unwrap();
        assert_eq!(c.observations.len(), 2);

        // Kyiv Oblast agrees (alert vs alert) -> Alert
        assert_eq!(combined.state_for_widget_id("kyiv_oblast"), TerritoryAlertState::Alert);
        // Lviv is present only in fallback -> Clear (not a conflict)
        assert_eq!(combined.state_for_widget_id("lviv"), TerritoryAlertState::Clear);
        // Crimea is NoData in primary and missing in fallback -> NoData
        assert_eq!(combined.state_for_widget_id("crimea"), TerritoryAlertState::NoData);
    }

    #[test]
    fn test_fetch_and_reconcile_surfaces_conflict_in_alert_snapshot() {
        let cfg = ProviderManagerConfig {
            mode: ProviderSelectionMode::Auto,
            primary_id: "p1".to_string(),
            fallback_id: Some("p2".to_string()),
            freshness: FreshnessPolicy {
                max_source_age_sec: 300,
                max_cache_age_sec: 120,
            },
        };
        let mut mgr = ProviderManager::with_clock(cfg, fixed_clock(2026, 12, 28, 1, 15, 0));
        mgr.register(DynamicProvider::ok("p1", "Primary API", FRESH_PRIMARY_JSON, NOW_DT));
        mgr.register(DynamicProvider::ok("p2", "Fallback API", FRESH_FALLBACK_JSON, NOW_DT));

        let res = mgr.fetch_and_reconcile(FetchOptions::default());
        assert!(res.conflicts.has_conflicts());
        let snap = crate::api::AlertSnapshot::from_managed_result(res);
        assert_eq!(snap.state_for_widget_id("rivne"), TerritoryAlertState::Uncertain);
        let st = crate::api::evaluate_region_status("rivne", Some(&snap), None);
        assert_eq!(st.level, crate::api::AlertLevel::Uncertain);
        assert_eq!(snap.conflicts.len(), 1);
    }

    #[test]
    fn test_logical_provider_keys_resolve_versioned_provider_ids() {
        let cfg = ProviderManagerConfig {
            mode: ProviderSelectionMode::Auto,
            primary_id: "neptun".to_string(),
            fallback_id: Some("ubilling".to_string()),
            freshness: FreshnessPolicy {
                max_source_age_sec: 300,
                max_cache_age_sec: 120,
            },
        };
        let mut mgr = ProviderManager::with_clock(cfg, fixed_clock(2026, 12, 28, 1, 15, 0));
        mgr.register_with_id(
            "neptun",
            DynamicProvider::ok("neptun:v1", "NEPTUN (neptun.in.ua)", FRESH_PRIMARY_JSON, NOW_DT),
        );
        let res = mgr.fetch(FetchOptions::default());
        assert!(res.has_data());
        assert!(!res.used_fallback);
        assert_eq!(res.active_provider_id.as_deref(), Some("neptun"));

        // Prefix fallback lookup when registered under versioned ID directly
        let mut mgr2 = ProviderManager::with_clock(
            ProviderManagerConfig {
                mode: ProviderSelectionMode::Manual,
                primary_id: "neptun".to_string(),
                fallback_id: None,
                freshness: FreshnessPolicy {
                    max_source_age_sec: 300,
                    max_cache_age_sec: 120,
                },
            },
            fixed_clock(2026, 12, 28, 1, 15, 0),
        );
        mgr2.register(DynamicProvider::ok(
            "neptun:v1",
            "NEPTUN (neptun.in.ua)",
            FRESH_PRIMARY_JSON,
            NOW_DT,
        ));
        let res2 = mgr2.fetch(FetchOptions::default());
        assert!(res2.has_data());
        assert_eq!(res2.active_provider_id.as_deref(), Some("neptun"));
    }
}
