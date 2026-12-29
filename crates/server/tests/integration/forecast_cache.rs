//! The served forecast: the file of the forecast source in the cache, the
//! responses with and without a usable file, a failed refresh, and the job
//! triggers. The prices and the users are the golden seed of the TypeScript
//! cases.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::Value;
use spot_price_server::clock::{Clock, FixedClock};
use spot_price_server::config::Secret;
use spot_price_server::forecast_cache::ForecastCache;
use spot_price_server::http::{AppState, router};
use spot_price_server::jobs::{self, JobContext};
use sqlx::PgPool;
use tower::ServiceExt as _;
use tracing::field::{Field, Visit};
use tracing::instrument::WithSubscriber as _;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

use crate::common::{
    FakeServer, fingrid, forecast_source, hours, json, minutes, nordpool, prediction_file, raw, ts,
    weather,
};

const NOW: &str = "2026-10-24T09:07:30Z";
const ALICE: &str = "sp_a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const BOB: &str = "sp_b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
/// The first hour of a file made on 24 October: 23 October 00:00 in
/// Helsinki. The forecast window of the seed starts 73 hours later, at
/// 2026-10-25T22:00Z.
const FIRST: &str = "2026-10-22T21:00:00Z";
const SEED: &str = include_str!("../golden/http/seed.sql");

/// The level, the message, and the `code` field of one event.
type Recorded = (Level, String, Option<String>);

/// The events of this service in the futures that run with this layer.
#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<Recorded>>>);

impl Events {
    fn take(&self) -> Vec<Recorded> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[derive(Default)]
struct EventFields {
    message: String,
    code: Option<String>,
}

impl Visit for EventFields {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "code" {
            self.code = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        }
    }
}

impl<S: Subscriber> Layer<S> for Events {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        if !event.metadata().target().starts_with("spot_price_server") {
            return;
        }
        let mut fields = EventFields::default();
        event.record(&mut fields);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields.message, fields.code));
    }
}

async fn seed(pool: &PgPool) {
    crate::common::load_golden_seed(pool, SEED, None).await;
}

fn app(pool: &PgPool, now: &str, cache: &ForecastCache) -> Router {
    let state = AppState::new(
        pool.clone(),
        Arc::new(FixedClock(ts(now))),
        &"http://localhost:3000".parse().unwrap(),
    );
    router(state.with_forecast(cache.clone()))
}

async fn forecast_at(app: &Router, key: &str, query: &str) -> String {
    let request = Request::get(format!("/api/v1/price/forecast{query}"))
        .header("authorization", format!("Bearer {key}"))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn forecast(app: &Router, key: &str) -> String {
    forecast_at(app, key, "").await
}

fn parsed(body: &str) -> Value {
    serde_json::from_str(body).unwrap()
}

/// The exact body without a usable file, for a request at `now`.
fn unavailable(now: &str) -> String {
    format!(
        r#"{{"forecast":true,"area":"FI","available":false,"degraded":true,"confidence":"low","reason":"Forecast source unavailable","generatedAt":"{now}","unit":"c/kWh","resolutionMinutes":15,"entries":[]}}"#
    )
}

/// A source that answers every request with `file`.
async fn source(file: String) -> FakeServer {
    FakeServer::start(move |_| raw(StatusCode::OK, file.clone())).await
}

/// A source that answers the first request with a valid file and the later
/// requests with `status` and `body`.
async fn source_that_fails_after_one_file(status: StatusCode, body: &'static str) -> FakeServer {
    let requests = AtomicUsize::new(0);
    FakeServer::start(move |_| match requests.fetch_add(1, Ordering::SeqCst) {
        0 => raw(StatusCode::OK, prediction_file(FIRST, 219)),
        _ => raw(status, body),
    })
    .await
}

/// Refreshes `cache` at `now` and returns the recorded events.
async fn refresh(
    cache: &ForecastCache,
    pool: &PgPool,
    server: &FakeServer,
    now: &str,
) -> Vec<Recorded> {
    let events = Events::default();
    cache
        .refresh(pool, &forecast_source(server), ts(now), "test")
        .with_subscriber(tracing_subscriber::registry().with(events.clone()))
        .await;
    events.take()
}

fn warning(message: &str, code: &str) -> Recorded {
    (Level::WARN, message.to_owned(), Some(code.to_owned()))
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn serves_the_cached_file_with_the_terms_and_the_time_zone_of_the_user(pool: PgPool) {
    seed(&pool).await;
    let server = source(prediction_file(FIRST, 219)).await;
    let cache = ForecastCache::default();
    let events = refresh(&cache, &pool, &server, NOW).await;
    assert!(events.iter().all(|(level, ..)| *level == Level::INFO));

    // The request is later than the fetch.
    let app = app(&pool, "2026-10-24T10:00:00Z", &cache);
    let alice = forecast(&app, ALICE).await;
    let head = r#"{"forecast":true,"area":"FI","available":true,"degraded":false,"confidence":"normal","generatedAt":"2026-10-24T09:07:30.000Z","unit":"c/kWh","resolutionMinutes":15,"entries":[{"#;
    assert!(alice.starts_with(head), "{}", &alice[..300]);
    let body = parsed(&alice);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 288);
    assert_eq!(entries[0]["start"], "2026-10-25T22:00:00.000Z");
    assert_eq!(entries[0]["localStart"], "2026-10-26T00:00:00+02:00");
    assert_eq!(entries[287]["end"], "2026-10-28T22:00:00.000Z");
    let spots: Vec<f64> = entries
        .iter()
        .map(|entry| entry["estimatedSpotCentsKwh"].as_f64().unwrap())
        .collect();
    assert_eq!(spots[..5], [74.0, 74.0, 74.0, 74.0, 75.0]);

    assert_ne!(forecast(&app, BOB).await, alice);
    // The handler never calls the source.
    assert_eq!(server.recorded().len(), 1);
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn answers_unavailable_without_a_usable_file(pool: PgPool) {
    seed(&pool).await;
    // No file.
    let empty = ForecastCache::default();
    let body = forecast(&app(&pool, NOW, &empty), ALICE).await;
    assert_eq!(body, unavailable("2026-10-24T09:07:30.000Z"));

    // A file is stale after the day that follows the day it was made.
    let server = source(prediction_file(FIRST, 219)).await;
    let cache = ForecastCache::default();
    refresh(&cache, &pool, &server, NOW).await;
    let body = forecast(&app(&pool, "2026-10-25T21:59:59Z", &cache), ALICE).await;
    assert_eq!(parsed(&body)["available"], true);
    let late = app(&pool, "2026-10-25T22:00:00Z", &cache);
    assert_eq!(
        forecast(&late, ALICE).await,
        unavailable("2026-10-25T22:00:00.000Z")
    );
    // Another area keeps its own reason.
    assert_eq!(
        parsed(&forecast_at(&late, ALICE, "?area=SE3").await)["reason"],
        "Forecast available for FI only"
    );

    // A file without the last hour of the window.
    let short = source(prediction_file(FIRST, 144)).await;
    let cache = ForecastCache::default();
    refresh(&cache, &pool, &short, NOW).await;
    let body = forecast(&app(&pool, NOW, &cache), ALICE).await;
    assert_eq!(body, unavailable("2026-10-24T09:07:30.000Z"));
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn a_refresh_warns_about_a_file_that_it_cannot_serve(pool: PgPool) {
    seed(&pool).await;
    let message = "the forecast is unavailable";
    let cache = ForecastCache::default();
    let stale = source(prediction_file("2026-10-21T21:00:00Z", 219)).await;
    let events = refresh(&cache, &pool, &stale, "2026-10-24T21:00:00Z").await;
    assert_eq!(
        events.last(),
        Some(&warning(message, "forecast_source_stale"))
    );
    let short = source(prediction_file(FIRST, 144)).await;
    let events = refresh(&cache, &pool, &short, NOW).await;
    assert_eq!(
        events.last(),
        Some(&warning(message, "forecast_source_uncovered"))
    );
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn a_failed_refresh_drops_the_previous_file(pool: PgPool) {
    seed(&pool).await;
    let later = "2026-10-24T10:05:00Z";
    for (status, body) in [(StatusCode::NOT_FOUND, ""), (StatusCode::OK, "[]")] {
        let server = source_that_fails_after_one_file(status, body).await;
        let cache = ForecastCache::default();
        refresh(&cache, &pool, &server, NOW).await;
        let app = app(&pool, later, &cache);
        assert_eq!(parsed(&forecast(&app, ALICE).await)["available"], true);

        let events = refresh(&cache, &pool, &server, later).await;
        assert_eq!(
            events,
            [warning(
                "the forecast source fetch failed; the forecast is unavailable",
                "forecast_source_fetch"
            )]
        );
        assert_eq!(server.recorded().len(), 2);
        assert_eq!(
            forecast(&app, ALICE).await,
            unavailable("2026-10-24T10:05:00.000Z"),
            "{status}"
        );
    }
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn the_window_starts_at_the_request_without_a_stored_price(pool: PgPool) {
    seed(&pool).await;
    sqlx::query("DELETE FROM prices WHERE area = 'FI'")
        .execute(&pool)
        .await
        .unwrap();
    let server = source(prediction_file(FIRST, 219)).await;
    let cache = ForecastCache::default();
    refresh(&cache, &pool, &server, "2026-10-24T09:05:00Z").await;

    let app = app(&pool, "2026-10-24T09:50:00Z", &cache);
    let body = parsed(&forecast(&app, ALICE).await);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 288);
    assert_eq!(entries[0]["start"], "2026-10-24T09:45:00.000Z");
    assert_eq!(entries[0]["estimatedSpotCentsKwh"], 37.0);
    assert_eq!(entries[1]["estimatedSpotCentsKwh"], 38.0);
    assert_eq!(entries[287]["end"], "2026-10-27T09:45:00.000Z");
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn a_failed_first_refresh_leaves_the_forecast_unavailable(pool: PgPool) {
    seed(&pool).await;
    let server = source("[]".to_owned()).await;
    let cache = ForecastCache::default();
    let events = refresh(&cache, &pool, &server, NOW).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].2.as_deref(), Some("forecast_source_fetch"));
    let body = forecast(&app(&pool, NOW, &cache), ALICE).await;
    assert_eq!(body, unavailable("2026-10-24T09:07:30.000Z"));
}

// --- Triggers ----------------------------------------------------------------

fn context(pool: &PgPool, server: &FakeServer) -> JobContext {
    let clock: Arc<dyn Clock> = Arc::new(FixedClock(ts(NOW)));
    JobContext {
        pool: pool.clone(),
        nordpool: nordpool(server),
        forecast_source: forecast_source(server),
        fingrid: fingrid(server),
        weather: weather(server),
        clock,
        forecast: ForecastCache::default(),
    }
}

/// The number of requests for the forecast source file.
fn source_requests(server: &FakeServer) -> usize {
    server
        .recorded()
        .iter()
        .filter(|request| request.path == "/deploy/prediction.json")
        .count()
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn the_forecast_source_job_fills_the_cache(pool: PgPool) {
    seed(&pool).await;
    let server = source(prediction_file(FIRST, 219)).await;
    let context = context(&pool, &server);
    let jobs = jobs::production_jobs(&context, None, None);
    (jobs.forecast_source)("test").await;
    assert_eq!(context.forecast.current().unwrap().fetched_at, ts(NOW));
}

/// A Nord Pool body with 96 FI quarters from `start`.
fn nordpool_body(start: &str) -> Value {
    let entries: Vec<Value> = (0..96)
        .map(|i| {
            let delivery_start = minutes(ts(start), 15 * i);
            serde_json::json!({
                "deliveryStart": delivery_start.to_string(),
                "deliveryEnd": minutes(delivery_start, 15).to_string(),
                "entryPerArea": {"FI": 30.0}
            })
        })
        .collect();
    serde_json::json!({"multiAreaEntries": entries})
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn a_price_run_that_stores_prices_moves_the_forecast_window(pool: PgPool) {
    seed(&pool).await;
    let body = nordpool_body("2026-10-25T00:00:00Z");
    let server = FakeServer::start(move |request| {
        if request.path == "/deploy/prediction.json" {
            raw(StatusCode::OK, prediction_file(FIRST, 219))
        } else {
            json(StatusCode::OK, &body)
        }
    })
    .await;
    let context = context(&pool, &server);
    jobs::price_fetch(&context, "test").await;
    assert_eq!(source_requests(&server), 1);
    // The run stores the FI prices up to 2026-10-26T00:00Z.
    let snapshot = context.forecast.current().unwrap();
    assert_eq!(snapshot.last_published, Some(ts("2026-10-25T23:45:00Z")));
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn another_job_run_does_not_fetch_the_forecast_source(pool: PgPool) {
    seed(&pool).await;
    // Nord Pool has nothing new; the run succeeds and stores no row.
    let server = FakeServer::start(|_| raw(StatusCode::OK, "")).await;
    jobs::price_fetch(&context(&pool, &server), "test").await;
    assert_eq!(source_requests(&server), 0);

    let server = FakeServer::start(|_| raw(StatusCode::INTERNAL_SERVER_ERROR, "")).await;
    jobs::price_fetch(&context(&pool, &server), "test").await;
    assert_eq!(source_requests(&server), 0);

    let start = ts("2026-10-24T09:00:00Z");
    let body = serde_json::json!({"data": [{
        "datasetId": 75,
        "startTime": start.to_string(),
        "endTime": hours(start, 1).to_string(),
        "value": 1000.0
    }]});
    let server = FakeServer::start(move |_| json(StatusCode::OK, &body)).await;
    let key = Secret::new("test-key".to_owned());
    jobs::fingrid_fetch(&context(&pool, &server), &key, "test").await;
    assert_eq!(server.recorded().len(), 2);
    assert_eq!(source_requests(&server), 0);
}

// --- Fingrid archive ---------------------------------------------------------

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn an_archive_failure_keeps_the_served_fingrid_run(pool: PgPool) {
    seed(&pool).await;
    let start = ts("2026-10-24T09:00:00Z");
    let body = serde_json::json!({"data": [
        {"datasetId": 245, "startTime": start.to_string(),
         "endTime": minutes(start, 15).to_string(), "value": 500.0},
        {"datasetId": 75, "startTime": start.to_string(),
         "endTime": minutes(start, 15).to_string(), "value": 1000.0}
    ]});
    let server = FakeServer::start(move |request| {
        if request.param("datasets").as_deref() == Some("166,248") {
            raw(StatusCode::INTERNAL_SERVER_ERROR, "")
        } else {
            json(StatusCode::OK, &body)
        }
    })
    .await;
    let context = context(&pool, &server);
    jobs::fingrid_fetch(&context, &Secret::new("test-key".to_owned()), "test").await;

    let datasets: Vec<_> = server
        .recorded()
        .iter()
        .map(|r| r.param("datasets").unwrap())
        .collect();
    assert_eq!(datasets, ["245,75,165,124", "166,248"]);
    assert_eq!(archived_rows(&pool).await, 0);
    let stored: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM fingrid_forecasts \
         WHERE dataset_id = 245 AND issued_at = '2026-10-24T09:00:00Z'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored, 1);
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn a_degraded_served_fingrid_run_still_archives(pool: PgPool) {
    seed(&pool).await;
    let start = ts("2026-10-24T12:00:00Z");
    let body = serde_json::json!({"data": [
        {"datasetId": 248, "startTime": start.to_string(),
         "endTime": minutes(start, 15).to_string(), "value": 300.0}
    ]});
    let server = FakeServer::start(move |request| {
        if request.param("datasets").as_deref() == Some("166,248") {
            json(StatusCode::OK, &body)
        } else {
            raw(StatusCode::UNAUTHORIZED, "{}")
        }
    })
    .await;
    let context = context(&pool, &server);
    jobs::fingrid_fetch(&context, &Secret::new("test-key".to_owned()), "test").await;

    assert_eq!(archived_rows(&pool).await, 1);
}

async fn archived_rows(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM fingrid_forecasts WHERE dataset_id IN (166, 248)")
        .fetch_one(pool)
        .await
        .unwrap()
}
