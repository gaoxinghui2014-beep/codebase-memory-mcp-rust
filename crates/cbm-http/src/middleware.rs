//! Token-bucket rate limiting (V1.3).
//!
//! Per-identity buckets keyed by `user:<id>` / `key:<prefix>` / `ip:<addr>`,
//! picked in that order from the request. Buckets live in a process-wide
//! `Mutex<HashMap>` (single-instance SQLite deployment; a Redis-backed limiter
//! is a V2.0 concern). Refill is continuous.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Json, Response};
use serde_json::json;
use tokio::sync::oneshot;

/// Bucket capacity = burst; refill rate = capacity per `REFILL_WINDOW`.
const REFILL_WINDOW: Duration = Duration::from_secs(60);

struct Bucket {
    tokens: f64,
    last: Instant,
}

struct Limiter {
    capacity: f64,
    buckets: Mutex<HashMap<String, Bucket>>,
}

impl Limiter {
    fn allow(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut map = self.buckets.lock().expect("rate limiter lock");
        let entry = map.entry(key.to_string()).or_insert(Bucket {
            tokens: self.capacity,
            last: now,
        });
        let elapsed = now.duration_since(entry.last).as_secs_f64();
        entry.last = now;
        entry.tokens = (entry.tokens + elapsed * (self.capacity / REFILL_WINDOW.as_secs_f64())).min(self.capacity);
        if entry.tokens >= 1.0 {
            entry.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

static LIMITER: OnceLock<Limiter> = OnceLock::new();

fn limiter() -> &'static Limiter {
    LIMITER.get_or_init(|| Limiter {
        capacity: 60.0, // 60 req/min default burst; tuned by env at startup
        buckets: Mutex::new(HashMap::new()),
    })
}

/// Configure the bucket capacity (RPM). Call once at startup from env.
pub fn configure_capacity(rpm: u64) {
    // Re-init is a no-op (OnceLock); the first call wins. Tests pass a config
    // before any request, so this is fine for single-binary deployments.
    let _ = LIMITER.set(Limiter {
        capacity: rpm.max(1) as f64,
        buckets: Mutex::new(HashMap::new()),
    });
}

/// Identify the rate-limit key for a request.
fn identify(headers: &axum::http::HeaderMap) -> String {
    // 1. login user token
    if let Some(t) = crate::tenant::bearer_token(headers) {
        return format!("user:{}", short_hash(&t));
    }
    // 2. access key
    if let Some(k) = headers.get("x-access-key").and_then(|v| v.to_str().ok()) {
        let prefix: String = k.chars().take(12).collect();
        return format!("key:{prefix}");
    }
    // 3. ip
    let ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .unwrap_or("anonymous");
    format!("ip:{ip}")
}

fn short_hash(s: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex_short(&h.finalize())
}

fn hex_short(bytes: &[u8]) -> String {
    bytes.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// The rate-limiting middleware. Run on the data/admin surface only.
pub async fn limit(headers: axum::http::HeaderMap, req: Request<Body>, next: Next) -> Response {
    if !limiter_enabled() {
        return next.run(req).await;
    }
    let key = identify(&headers);
    if !limiter().allow(&key) {
        increment_metric("rate_limit_rejected_total");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [
                ("retry-after", HeaderValue::from_static("5")),
            ],
            Json(json!({
                "error": "rate limit exceeded",
                "detail": "too many requests — slow down and retry shortly"
            })),
        )
            .into_response();
    }
    increment_metric("requests_total");
    next.run(req).await
}

fn limiter_enabled() -> bool {
    // Enabled unless CBM_RATE_LIMIT_ENABLED=false at startup.
    std::env::var("CBM_RATE_LIMIT_ENABLED")
        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off"))
        .unwrap_or(true)
}

// ── metrics (process-wide counters) ────────────────────────────────────────

#[derive(Default)]
struct Metrics {
    requests_total: std::sync::atomic::AtomicU64,
    rate_limit_rejected_total: std::sync::atomic::AtomicU64,
    audit_writes_total: std::sync::atomic::AtomicU64,
    index_jobs_total: std::sync::atomic::AtomicU64,
}

static METRICS: OnceLock<Metrics> = OnceLock::new();

fn metrics() -> &'static Metrics {
    METRICS.get_or_init(Metrics::default)
}

pub fn increment_metric(name: &str) {
    let m = metrics();
    match name {
        "requests_total" => {
            m.requests_total.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        "rate_limit_rejected_total" => {
            m.rate_limit_rejected_total.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        "audit_writes_total" => {
            m.audit_writes_total.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        "index_jobs_total" => {
            m.index_jobs_total.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        _ => {}
    }
}

/// Prometheus exposition format for `/metrics`.
pub fn metrics_text() -> String {
    let m = metrics();
    let fetch = |a: &std::sync::atomic::AtomicU64| a.load(std::sync::atomic::Ordering::Relaxed);
    let audit_writes = cbm_admin::audit::audit_writes_total();
    format!(
        "# HELP cbm_requests_total Total processed requests on the rate-limited surface.\n\
         # TYPE cbm_requests_total counter\n\
         cbm_requests_total {r}\n\
         # HELP cbm_rate_limit_rejected_total Requests rejected by the rate limiter (429).\n\
         # TYPE cbm_rate_limit_rejected_total counter\n\
         cbm_rate_limit_rejected_total {rl}\n\
         # HELP cbm_audit_writes_total Audit log rows appended since process start.\n\
         # TYPE cbm_audit_writes_total counter\n\
         cbm_audit_writes_total {aw}\n\
         # HELP cbm_index_jobs_total Indexing jobs started.\n\
         # TYPE cbm_index_jobs_total counter\n\
         cbm_index_jobs_total {ij}\n",
        r = fetch(&m.requests_total),
        rl = fetch(&m.rate_limit_rejected_total),
        aw = audit_writes,
        ij = fetch(&m.index_jobs_total)
    )
}

// Keep the oneshot import honest — used by future SSE/streaming limiter hooks.
#[allow(dead_code)]
fn _keep_oneshot() -> oneshot::Sender<()> {
    oneshot::channel().0
}

// State extractor stub so the layer compiles cleanly with a router that has no
// shared state on the rate-limited sub-router.
#[allow(dead_code)]
struct _NoState;
impl<S> From<State<S>> for _NoState {
    fn from(_: State<S>) -> Self {
        _NoState
    }
}
