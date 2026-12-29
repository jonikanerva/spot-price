//! Replays the HTTP golden cases of the TypeScript service
//! (`tests/golden/http/`, see its README) through the Rust router.
//!
//! Each case gets the seed in a clean database, a fresh service state, and a
//! clock pinned to the case. Every step must match status, headers, cookies,
//! and body bytes, except the differences in [`INTENTIONAL`]. A listed
//! difference that no longer occurs also fails the test, so the list stays
//! exact. `GOLDEN_ONLY=<substring>` replays only the matching cases.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use spot_price_server::clock::Clock;
use spot_price_server::forecast_cache::ForecastCache;
use spot_price_server::http::{AppState, router};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt as _;

use crate::common::{FakeServer, forecast_source, prediction_file, raw};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/http");

/// The reason of each `settings-incl-vat` entry.
const SETTINGS_INCL_VAT: &str = "the margin, the transfer prices, and the tax of the settings include VAT and have InclVat in the field name (owner decision of 2026-11-18, docs/adr/0011); the TypeScript service read them without VAT";

const DEFAULT_TERMS_PRICE: &str = "the terms of a new account are prices with VAT: the defaults, and in the later steps of session-signup-full-flow the margin of step 9. The total has VAT on the spot price only; the TypeScript service added VAT to the same numbers again. The default tax is also the tax of 2026";

const DEFAULT_TAX: &str = "a new account has the electricity tax and the security of supply fee of 2026 with VAT, 2.9179 c/kWh; the TypeScript service had 2.82752";

const VAT_CHANGE_KEEPS_TERMS: &str = "a request without a money field keeps the stored price with VAT; the TypeScript service kept the price without VAT. The body shows the seeded price with the VAT of the seed";

const PRICE_OF_TERMS_WITH_VAT: &str = "the earlier requests of the case gave the terms as prices with VAT; the TypeScript service read the same numbers as prices without VAT";

/// The differences from the TypeScript service, by design. Each entry is
/// `(case, step, kind, reason)`; `kind` is the first word of the mismatch.
const INTENTIONAL: &[(&str, usize, &str, &str)] = &[
    (
        "openapi-and-docs",
        0,
        "contract-document",
        "the document differs from the TypeScript one by exactly the list INTENTIONAL of contract.rs: the external forecast source in the forecast route and generatedAt descriptions (owner decision of 2026-12-29, docs/adr/0012), the versioned contract terms (owner decision of 2026-11-17, docs/adr/0010), and the settings prices with VAT (owner decision of 2026-11-18, docs/adr/0011); serde_json writes object keys in sorted order",
    ),
    (
        "session-signup-full-flow",
        13,
        "better-auth-cookies",
        "sign-out clears only the session cookie; Better Auth also cleared its session_data and dont_remember cookies, which the Rust service never sets",
    ),
    (
        "session-login-existing-user",
        9,
        "better-auth-cookies",
        "sign-out clears only the session cookie; Better Auth also cleared its session_data and dont_remember cookies, which the Rust service never sets",
    ),
    (
        "session-login-existing-user",
        10,
        "better-auth-cookies",
        "sign-out clears only the session cookie; Better Auth also cleared its session_data and dont_remember cookies, which the Rust service never sets",
    ),
    (
        "production-cookie-flow",
        5,
        "better-auth-cookies",
        "sign-out clears only the session cookie; Better Auth also cleared its session_data and dont_remember cookies, which the Rust service never sets",
    ),
    (
        "session-csrf-headers",
        0,
        "status",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        0,
        "extra-header",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        0,
        "cookie",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        0,
        "body",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        2,
        "status",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        2,
        "extra-header",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        2,
        "cookie",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        2,
        "body",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        3,
        "status",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        3,
        "extra-header",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        3,
        "cookie",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        3,
        "body",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-csrf-headers",
        3,
        "volatile",
        "the owner's Origin check: a state change from another origin answers 403 {\"error\":\"Forbidden\"}; the login limiter counted the request, so its headers are on the answer",
    ),
    (
        "session-seeded-cookies",
        2,
        "body",
        "an expired session answers like no session; the TypeScript service accepted it because pg returned TIMESTAMPTZ as text",
    ),
    (
        "session-seeded-cookies",
        13,
        "status",
        "an expired session answers like no session; the TypeScript service accepted it because pg returned TIMESTAMPTZ as text",
    ),
    (
        "session-seeded-cookies",
        13,
        "body",
        "an expired session answers like no session; the TypeScript service accepted it because pg returned TIMESTAMPTZ as text",
    ),
    (
        "session-seeded-cookies",
        15,
        "status",
        "an expired session answers like no session; the TypeScript service accepted it because pg returned TIMESTAMPTZ as text",
    ),
    (
        "session-seeded-cookies",
        15,
        "body",
        "an expired session answers like no session; the TypeScript service accepted it because pg returned TIMESTAMPTZ as text",
    ),
    (
        "session-seeded-cookies",
        3,
        "cookie",
        "a session older than 1 day since its last renewal gets the expiry now + 7 days and the cookie again; the TypeScript service never renewed",
    ),
    (
        "session-seeded-cookies",
        3,
        "body",
        "a session older than 1 day since its last renewal gets the expiry now + 7 days and the cookie again; the TypeScript service never renewed",
    ),
    (
        "session-seeded-cookies",
        4,
        "body",
        "a session older than 1 day since its last renewal gets the expiry now + 7 days and the cookie again; the TypeScript service never renewed",
    ),
    (
        "session-chart",
        1,
        "cookie",
        "a session older than 1 day since its last renewal gets the expiry now + 7 days and the cookie again; the TypeScript service never renewed",
    ),
    (
        "session-signup-full-flow",
        8,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "session-signup-full-flow",
        9,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "session-signup-full-flow",
        10,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "session-login-existing-user",
        3,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "session-grace-defaults-created",
        1,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        0,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        1,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        2,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        3,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        4,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        5,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        6,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        7,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        8,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        10,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        11,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-valid",
        12,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-validation-errors",
        19,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-body-errors",
        6,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-body-errors",
        7,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-body-errors",
        8,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-body-errors",
        9,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-body-errors",
        10,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-body-errors",
        11,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    (
        "settings-put-body-errors",
        13,
        "settings-valid-from",
        SETTINGS_VALID_FROM,
    ),
    ("root-html", 0, "body", ROOT_HTML),
    ("root-html", 1, "body", ROOT_HTML),
    (
        "public-spot",
        2,
        "tomorrow-available",
        TOMORROW_COMPLETE_DAY,
    ),
    (
        "session-signup-full-flow",
        11,
        "tomorrow-available",
        TOMORROW_COMPLETE_DAY,
    ),
    (
        "price-dave-ee-partial-tomorrow",
        2,
        "tomorrow-unavailable",
        TOMORROW_ROUTE_COMPLETE_DAY,
    ),
    (
        "price-eve-fi-stockholm-zero-terms",
        2,
        "tomorrow-unavailable",
        TOMORROW_ROUTE_COMPLETE_DAY,
    ),
    ("forecast-success", 0, "forecast-source", FORECAST_SOURCE),
    ("forecast-success", 1, "forecast-source", FORECAST_SOURCE),
    (
        "forecast-success-stockholm-user",
        0,
        "forecast-source",
        FORECAST_SOURCE,
    ),
    (
        "forecast-success-stockholm-user",
        1,
        "forecast-source",
        FORECAST_SOURCE,
    ),
    (
        "forecast-one-day-history",
        0,
        "forecast-source",
        FORECAST_SOURCE,
    ),
    (
        "forecast-partial-fingrid-outage",
        0,
        "forecast-source",
        FORECAST_SOURCE,
    ),
    (
        "forecast-actuals-only",
        0,
        "forecast-source",
        FORECAST_SOURCE,
    ),
    (
        "forecast-sparse-fingrid",
        0,
        "forecast-source",
        FORECAST_SOURCE,
    ),
    (
        "forecast-no-fingrid-data",
        0,
        "forecast-no-own-model",
        FORECAST_NO_FINGRID_DATA,
    ),
    (
        "forecast-thin-history-fallback",
        0,
        "forecast-no-own-model",
        FORECAST_THIN_HISTORY,
    ),
    (
        "forecast-no-fi-prices",
        0,
        "forecast-no-own-model",
        FORECAST_NO_FI_PRICES,
    ),
    ("session-signup-full-flow", 4, "body", DEFAULT_TERMS_PRICE),
    ("session-signup-full-flow", 7, "body", DEFAULT_TERMS_PRICE),
    (
        "session-signup-full-flow",
        8,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("session-signup-full-flow", 8, "body", DEFAULT_TAX),
    (
        "session-signup-full-flow",
        9,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("session-signup-full-flow", 9, "body", DEFAULT_TAX),
    (
        "session-signup-full-flow",
        10,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("session-signup-full-flow", 10, "body", DEFAULT_TAX),
    ("session-signup-full-flow", 11, "body", DEFAULT_TERMS_PRICE),
    ("session-signup-full-flow", 12, "body", DEFAULT_TERMS_PRICE),
    ("session-signup-full-flow", 17, "body", DEFAULT_TERMS_PRICE),
    (
        "session-login-existing-user",
        3,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "session-grace-defaults-created",
        1,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("session-grace-defaults-created", 1, "body", DEFAULT_TAX),
    (
        "session-grace-defaults-created",
        2,
        "body",
        DEFAULT_TERMS_PRICE,
    ),
    ("session-chart", 2, "body", DEFAULT_TERMS_PRICE),
    (
        "settings-put-valid",
        0,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-valid",
        1,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("settings-put-valid", 1, "body", VAT_CHANGE_KEEPS_TERMS),
    (
        "settings-put-valid",
        2,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("settings-put-valid", 2, "body", VAT_CHANGE_KEEPS_TERMS),
    (
        "settings-put-valid",
        3,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("settings-put-valid", 3, "body", VAT_CHANGE_KEEPS_TERMS),
    (
        "settings-put-valid",
        4,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-valid",
        5,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-valid",
        6,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-valid",
        7,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-valid",
        8,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    ("settings-put-valid", 9, "body", PRICE_OF_TERMS_WITH_VAT),
    (
        "settings-put-valid",
        10,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-valid",
        11,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-valid",
        12,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        0,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        1,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        2,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        3,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        15,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        16,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        18,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-validation-errors",
        19,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        6,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        7,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        8,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        9,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        10,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        10,
        "body",
        VAT_CHANGE_KEEPS_TERMS,
    ),
    (
        "settings-put-body-errors",
        11,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        11,
        "body",
        VAT_CHANGE_KEEPS_TERMS,
    ),
    (
        "settings-put-body-errors",
        13,
        "settings-incl-vat",
        SETTINGS_INCL_VAT,
    ),
    (
        "settings-put-body-errors",
        13,
        "body",
        VAT_CHANGE_KEEPS_TERMS,
    ),
];

/// The reason of each `forecast-source` entry.
const FORECAST_SOURCE: &str = "the forecast is the external file of nordpool-predict-fi, so the estimate numbers differ and the body has no bands, which described the own model; owner decision of 2026-12-29, docs/adr/0012";

/// The reasons of the `forecast-no-own-model` entries.
const FORECAST_NO_FINGRID_DATA: &str = "the external forecast does not use the stored Fingrid data, so the body is the normal forecast of the seed window; the TypeScript model was unavailable without Fingrid data; owner decision of 2026-12-29, docs/adr/0012";
const FORECAST_THIN_HISTORY: &str = "the external forecast does not use the price history, so the body is a normal forecast of the same window; the TypeScript model answered a degraded default estimate for 20 FI quarters; owner decision of 2026-12-29, docs/adr/0012";
const FORECAST_NO_FI_PRICES: &str = "the external forecast does not use the price history, so the body is a normal forecast of the same window, which starts at the request instant; the TypeScript model answered a degraded default estimate without FI prices; owner decision of 2026-12-29, docs/adr/0012";

/// The fields of a recorded forecast without Fingrid data.
const RECORDED_NO_GRID_DATA: &str = r#""available":false,"degraded":true,"confidence":"low","reason":"No Fingrid grid data available for the forecast window","#;

/// The fields of a recorded forecast with too little price history.
const RECORDED_DEFAULT_ESTIMATE: &str = r#""available":true,"degraded":true,"confidence":"low","reason":"Insufficient price history to fit the model; using a default estimate","#;

/// The forecast entry fields that hold estimate numbers. A `forecast-source`
/// difference may change only these values and remove the bands.
const FORECAST_VALUE_FIELDS: [&str; 6] = [
    "estimatedSpotCentsKwh",
    "estimatedTotalCentsKwh",
    "estimatedSpotLowCentsKwh",
    "estimatedSpotHighCentsKwh",
    "estimatedTotalLowCentsKwh",
    "estimatedTotalHighCentsKwh",
];

/// The reason of each `tomorrow-available` entry. In `public-spot` step 2
/// the store has 40 quarters of tomorrow. In `session-signup-full-flow`
/// step 11 the user zone is Europe/Stockholm: tomorrow, 2026-10-25, ends at
/// 23:00Z, and the FI seed ends at 22:00Z.
const TOMORROW_COMPLETE_DAY: &str = "tomorrowAvailable is true only when the store has every quarter of the next local day; the TypeScript service set it for any stored row of that day; owner decision: https://github.com/jonikanerva/spot-price/issues/133#issuecomment-6261547267";

/// The reason of each `tomorrow-unavailable` entry. In
/// `price-dave-ee-partial-tomorrow` step 2 the store has part of tomorrow.
/// In `price-eve-fi-stockholm-zero-terms` step 2 the user zone is
/// Europe/Stockholm: tomorrow, 2026-10-25, ends at 23:00Z, and the FI seed
/// ends at 22:00Z.
const TOMORROW_ROUTE_COMPLETE_DAY: &str = "/api/v1/price/tomorrow is available only when the store has every quarter of the next local day; the TypeScript service answered available for any stored row of that day; owner decision: https://github.com/jonikanerva/spot-price/issues/145";

/// The body of `/api/v1/price/tomorrow` before the next day is complete.
const UNPUBLISHED_TOMORROW: &str = r#"{"start":"","end":"","startLocal":"","endLocal":"","minTotalCentsKwh":0,"maxTotalCentsKwh":0,"averageTotalCentsKwh":0,"prices":[],"available":false,"expectedAt":"12:00 UTC"}"#;

const ROOT_HTML: &str = "the owner's chart fix: the x axis of the setup page charts is time in the zone of the data, and the line continues across midnight; the TypeScript page placed points by index under fixed 00-06-12-18-00 labels. The owner's versioned contract terms (2026-11-17, docs/adr/0010): the settings form has a valid-from date and a list of the terms versions with edit and delete. The owner's dashboard layout (2026-11-17): three full-width cards in the order settings, chart, versions; each settings label is above its field; the terms versions are a table. The owner's prices with VAT (2026-11-18, docs/adr/0011): the labels and a hint say that the margin, the transfer prices, and the tax include VAT, and the page uses the InclVat field names";

/// The reason of each `settings-valid-from` entry.
const SETTINGS_VALID_FROM: &str = "the settings body ends with validFrom, the date of the contract terms version that holds the returned terms; the TypeScript service had one set of terms without a date; owner decision of 2026-11-17, docs/adr/0010";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    clock: String,
    profile: String,
    setup_sql: Option<String>,
    steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    clock: Option<String>,
    request: StepRequest,
    repeat: Option<usize>,
    repeat_statuses: Option<Vec<StatusRun>>,
    special: Option<String>,
    response: StepResponse,
    #[serde(default)]
    volatile: Vec<Volatile>,
}

#[derive(Debug, Deserialize)]
struct StepRequest {
    method: String,
    path: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    body: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StatusRun {
    status: u16,
    count: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StepResponse {
    status: u16,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    set_cookie: Vec<String>,
    body: Option<String>,
    body_file: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Volatile {
    pointer: String,
    pattern: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CookieVector {
    token: String,
    cookie_value: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthVectors {
    cookie_vectors: Vec<CookieVector>,
}

/// A clock that the harness moves between steps.
#[derive(Debug)]
struct StepClock(Mutex<Timestamp>);

impl Clock for StepClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

/// One recorded response of the Rust service.
#[derive(Debug, Clone)]
struct Got {
    status: u16,
    headers: Vec<(String, String)>,
    set_cookie: Vec<String>,
    body: String,
}

/// A difference of one step: `(case, step, kind, detail)`.
type Mismatch = (String, usize, String, String);

fn read(path: &str) -> String {
    std::fs::read_to_string(format!("{DIR}/{path}")).unwrap()
}

/// The two patterns of the fixtures.
fn matches_pattern(pattern: &str, text: &str) -> bool {
    match pattern {
        "^[A-Za-z0-9]{32}$" => text.len() == 32 && text.bytes().all(|b| b.is_ascii_alphanumeric()),
        "^sp_[0-9a-f]{64}$" => text.strip_prefix("sp_").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }),
        other => unreachable!("unknown pattern {other}"),
    }
}

const TS_SESSION_COOKIES: [&str; 2] = [
    "better-auth.session_token",
    "__Secure-better-auth.session_token",
];
const RUST_SESSION_COOKIES: [&str; 2] = ["spot_session", "__Host-spot_session"];

/// The JSON pointers that the Rust bodies do not have; see [`rust_shape`].
const ABSENT_POINTERS: [&str; 3] = ["/token", "/session/session/id", "/session/session/token"];

/// The TypeScript body in the documented Rust shape:
/// - A sign-in or sign-up body has `"token":null`: the session token goes
///   only into the `HttpOnly` cookie.
/// - The `session` object of `GET /api/session` has only `expiresAt`,
///   `createdAt`, and `userId`: no token, no id, no `updatedAt`, and no
///   always-null IP address and user agent.
fn rust_shape(body: &str) -> String {
    let mut out = body.to_owned();
    if let Some(rest) = out.strip_prefix(r#"{"session":{"session":"#)
        && let Some(end) = rest.find(r#","user":"#)
    {
        let inner: Value = serde_json::from_str(&rest[..end]).unwrap();
        let short = format!(
            r#"{{"expiresAt":{},"createdAt":{},"userId":{}}}"#,
            inner["expiresAt"], inner["createdAt"], inner["userId"]
        );
        out = format!(r#"{{"session":{{"session":{short}{}"#, &rest[end..]);
    }
    for prefix in [r#"{"token":""#, r#"{"redirect":false,"token":""#] {
        if let Some(rest) = out.strip_prefix(prefix) {
            let end = rest.find('"').unwrap();
            out = format!("{}null{}", &prefix[..prefix.len() - 1], &rest[end + 1..]);
            break;
        }
    }
    out
}

/// A `Set-Cookie` value with the session cookie name as `<session>` and a
/// non-empty value as `<volatile>`. Other Better Auth cookies give `None`.
fn normalize_cookie(line: &str) -> Option<String> {
    let (pair, attributes) = line.split_once("; ").unwrap_or((line, ""));
    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
    if !TS_SESSION_COOKIES.contains(&name) && !RUST_SESSION_COOKIES.contains(&name) {
        return None;
    }
    let value = if value.is_empty() { "" } else { "<volatile>" };
    Some(format!("<session>={value}; {attributes}"))
}

/// The cookie text `<name>=<value>` of the session cookie of a response.
fn session_cookie(got: &Got) -> Option<String> {
    got.set_cookie.iter().find_map(|line| {
        let pair = line.split(';').next()?;
        let (name, _) = pair.split_once('=')?;
        RUST_SESSION_COOKIES
            .contains(&name)
            .then(|| pair.to_owned())
    })
}

/// `body` with each value of [`FORECAST_VALUE_FIELDS`] replaced by `#`.
/// `None` when a value is not a finite JSON number.
fn mask_forecast_values(body: &str) -> Option<String> {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    loop {
        let next = FORECAST_VALUE_FIELDS
            .iter()
            .filter_map(|field| {
                let key = format!("\"{field}\":");
                rest.find(&key).map(|at| (at, key.len()))
            })
            .min();
        let Some((at, key_len)) = next else {
            out.push_str(rest);
            return Some(out);
        };
        if rest[..at].ends_with('\\') {
            return None;
        }
        let value_start = at + key_len;
        let value_len = rest[value_start..]
            .find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E'))
            .unwrap_or(rest.len() - value_start);
        let token = &rest[value_start..value_start + value_len];
        let number: serde_json::Number = serde_json::from_str(token).ok()?;
        if !number.as_f64().is_some_and(f64::is_finite) {
            return None;
        }
        out.push_str(&rest[..value_start]);
        out.push('#');
        rest = &rest[value_start + value_len..];
    }
}

/// `body` without its field `bands`, a flat object that is not the last
/// field. `None` when the body has no such field.
fn without_bands(body: &str) -> Option<String> {
    let (head, rest) = body.split_once(r#""bands":{"#)?;
    let (_, tail) = rest.split_once("},")?;
    Some(format!("{head}{tail}"))
}

/// The recorded body of a normal forecast for the window of `want`, a
/// recording of a TypeScript model with too little data. An unavailable
/// recording has no entries; its case has the user, the clock, and the FI
/// prices of `forecast-success` step 0, so that recording has its window.
fn recorded_normal_forecast(want: &str) -> Option<String> {
    if want.contains(RECORDED_NO_GRID_DATA) {
        return Some(read("bodies/forecast-success.0.json.body"));
    }
    let (head, tail) = want.split_once(RECORDED_DEFAULT_ESTIMATE)?;
    Some(format!(
        r#"{head}"available":true,"degraded":false,"confidence":"normal",{tail}"#
    ))
}

/// Whether `got` is byte for byte the recorded forecast `want` after
/// [`without_bands`] on `want` and [`mask_forecast_values`] on both.
fn is_recorded_forecast(got: &str, want: &str) -> bool {
    let want = without_bands(want).and_then(|want| mask_forecast_values(&want));
    want.is_some() && mask_forecast_values(got) == want
}

/// Whether `got` and `want` are `OpenAPI` documents that differ by exactly
/// the list `INTENTIONAL` of `contract.rs`.
fn is_contract_document(got: &Value, want: &Value) -> bool {
    if got.get("openapi").is_none() || want.get("openapi").is_none() {
        return false;
    }
    let mut found = Vec::new();
    crate::contract::differences(want, got, "", &mut found);
    found == crate::contract::INTENTIONAL
}

/// The kind of a body difference: `key-order` for equal JSON values,
/// `contract-document` for a contract document that differs from the
/// recorded one by exactly the list of `contract.rs`, `forecast-source` for
/// two forecast bodies that [`is_recorded_forecast`] accepts,
/// `forecast-no-own-model` for the same check against
/// [`recorded_normal_forecast`], `tomorrow-unavailable` for exactly
/// [`UNPUBLISHED_TOMORROW`] where the recording is an available price list
/// with prices, and `body` for any other difference.
fn body_difference(got: &str, want: &str) -> &'static str {
    let mine: Option<Value> = serde_json::from_str(got).ok();
    let theirs: Option<Value> = serde_json::from_str(want).ok();
    if mine.is_some() && mine == theirs {
        return "key-order";
    }
    if let (Some(mine), Some(theirs)) = (&mine, &theirs)
        && is_contract_document(mine, theirs)
    {
        return "contract-document";
    }
    let is_forecast = |value: &Option<Value>| {
        value.as_ref().and_then(|v| v.get("forecast")) == Some(&Value::Bool(true))
    };
    if is_forecast(&mine) && is_forecast(&theirs) {
        if is_recorded_forecast(got, want) {
            return "forecast-source";
        }
        if recorded_normal_forecast(want).is_some_and(|want| is_recorded_forecast(got, &want)) {
            return "forecast-no-own-model";
        }
    }
    if got == UNPUBLISHED_TOMORROW
        && let Some(theirs) = &theirs
        && theirs.get("available") == Some(&Value::Bool(true))
        && theirs
            .get("prices")
            .and_then(Value::as_array)
            .is_some_and(|prices| !prices.is_empty())
    {
        return "tomorrow-unavailable";
    }
    "body"
}

#[test]
fn tomorrow_unavailable_accepts_only_the_unpublished_body_for_an_available_list() {
    let available =
        r#"{"start":"2026-10-24T21:00:00.000Z","prices":[{"totalCentsKwh":1}],"available":true}"#;
    assert_eq!(
        body_difference(UNPUBLISHED_TOMORROW, available),
        "tomorrow-unavailable"
    );
    // Another unavailable body, or a recording that was not available.
    let other = UNPUBLISHED_TOMORROW.replace("12:00 UTC", "13:00 UTC");
    assert_eq!(body_difference(&other, available), "body");
    let empty = r#"{"start":"","prices":[],"available":true}"#;
    assert_eq!(body_difference(UNPUBLISHED_TOMORROW, empty), "body");
    let unavailable = r#"{"start":"x","prices":[{"totalCentsKwh":1}],"available":false}"#;
    assert_eq!(body_difference(UNPUBLISHED_TOMORROW, unavailable), "body");
}

struct Replay<'a> {
    case: &'a Case,
    app: Router,
    clock: Arc<StepClock>,
    pool: PgPool,
    history: Vec<Got>,
    mismatches: Vec<Mismatch>,
    seeded_cookies: &'a BTreeMap<String, String>,
}

impl Replay<'_> {
    fn mismatch(&mut self, step: usize, kind: &str, detail: String) {
        self.mismatches
            .push((self.case.name.clone(), step, kind.to_owned(), detail));
    }

    /// Fills `{{s<i>.json:<ptr>}}` and `{{s<i>.cookie:<name>}}`.
    fn fill(&self, value: &str) -> String {
        let mut out = value.to_owned();
        while let Some(start) = out.find("{{s") {
            let end = start + out[start..].find("}}").unwrap();
            let inner = &out[start + 3..end];
            let (index, rest) = inner.split_once('.').unwrap();
            let got = &self.history[index.parse::<usize>().unwrap()];
            let text = if let Some(pointer) = rest.strip_prefix("json:") {
                let body: Value = serde_json::from_str(&got.body).unwrap_or(Value::Null);
                body.pointer(pointer)
                    .and_then(Value::as_str)
                    .unwrap_or("<missing>")
                    .to_owned()
            } else {
                session_cookie(got).unwrap_or_else(|| "missing=1".to_owned())
            };
            out.replace_range(start..end + 2, &text);
        }
        out
    }

    /// Rewrites a signed seeded Better Auth cookie of the right name into
    /// the Rust cookie of the same token. Other cookies stay as they are.
    fn map_cookie(&self, header: &str) -> String {
        let (ts_name, rust_name) = if self.case.profile == "production" {
            (TS_SESSION_COOKIES[1], RUST_SESSION_COOKIES[1])
        } else {
            (TS_SESSION_COOKIES[0], RUST_SESSION_COOKIES[0])
        };
        header
            .split("; ")
            .map(|pair| match pair.split_once('=') {
                Some((name, value)) if name == ts_name => self
                    .seeded_cookies
                    .get(value)
                    .map_or_else(|| pair.to_owned(), |token| format!("{rust_name}={token}")),
                _ => pair.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    async fn send(&self, step: &Step) -> Got {
        let mut builder = Request::builder()
            .method(step.request.method.as_str())
            .uri(&step.request.path);
        for (name, value) in &step.request.headers {
            let mut value = self.fill(value);
            if name == "cookie" {
                value = self.map_cookie(&value);
            }
            builder = builder.header(name, value);
        }
        let body = step
            .request
            .body
            .as_deref()
            .map(|body| {
                if step.request.path == SETTINGS_PATH {
                    with_incl_vat_names(body)
                } else {
                    body.to_owned()
                }
            })
            .map_or_else(Body::empty, Body::from);
        let response: Response<Body> = self
            .app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let mut headers = Vec::new();
        let mut set_cookie = Vec::new();
        for (name, value) in response.headers() {
            let value = value.to_str().unwrap().to_owned();
            if name == "set-cookie" {
                set_cookie.push(value);
            } else {
                headers.push((name.as_str().to_owned(), value));
            }
        }
        let bytes = axum::body::to_bytes(response.into_body(), 16 << 20)
            .await
            .unwrap();
        let body = if step.request.method == "HEAD" {
            String::new()
        } else {
            String::from_utf8(bytes.to_vec()).unwrap()
        };
        Got {
            status,
            headers,
            set_cookie,
            body,
        }
    }

    async fn run(&mut self) {
        let case = self.case;
        for (index, step) in case.steps.iter().enumerate() {
            if let Some(clock) = &step.clock {
                *self.clock.0.lock().unwrap() = clock.parse().unwrap();
            }
            if step.special.as_deref() == Some("close-db") {
                self.pool.close().await;
            }
            let mut statuses = Vec::new();
            let mut got = self.send(step).await;
            statuses.push(got.status);
            for _ in 1..step.repeat.unwrap_or(1) {
                got = self.send(step).await;
                statuses.push(got.status);
            }
            if let Some(runs) = &step.repeat_statuses {
                let expected: Vec<u16> = runs
                    .iter()
                    .flat_map(|run| std::iter::repeat_n(run.status, run.count))
                    .collect();
                if expected != statuses {
                    self.mismatch(index, "repeat", format!("{statuses:?}"));
                }
            }
            self.compare(index, step, &got);
            self.history.push(got);
        }
    }

    fn compare(&mut self, index: usize, step: &Step, got: &Got) {
        let want = &step.response;
        if got.status != want.status {
            self.mismatch(
                index,
                "status",
                format!("want {} got {}", want.status, got.status),
            );
        }
        let got_headers: BTreeMap<&str, &str> = got
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        for (name, value) in &want.headers {
            if got_headers.get(name.as_str()) != Some(&value.as_str()) {
                self.mismatch(
                    index,
                    "header",
                    format!(
                        "{name}: want {value:?} got {:?}",
                        got_headers.get(name.as_str())
                    ),
                );
            }
        }
        for (name, value) in &got_headers {
            if !want.headers.contains_key(*name) && *name != "content-length" {
                self.mismatch(index, "extra-header", format!("{name}: {value}"));
            }
        }
        let want_cookies: Vec<String> = want
            .set_cookie
            .iter()
            .filter_map(|c| normalize_cookie(c))
            .collect();
        let got_cookies: Vec<String> = got
            .set_cookie
            .iter()
            .filter_map(|c| normalize_cookie(c))
            .collect();
        if want_cookies != got_cookies {
            self.mismatch(
                index,
                "cookie",
                format!("want {want_cookies:?} got {got_cookies:?}"),
            );
        }
        let other_cookies: Vec<&String> = want
            .set_cookie
            .iter()
            .filter(|c| normalize_cookie(c).is_none())
            .collect();
        if !other_cookies.is_empty() {
            self.mismatch(index, "better-auth-cookies", format!("{other_cookies:?}"));
        }
        self.compare_body(index, step, got);
    }

    fn compare_body(&mut self, index: usize, step: &Step, got: &Got) {
        let want = &step.response;
        let want_body = rust_shape(&match (&want.body, &want.body_file) {
            (Some(body), _) => body.clone(),
            (None, Some(file)) => read(file),
            (None, None) => String::new(),
        });
        let mut body = got.body.clone();
        if !step.volatile.is_empty() {
            let parsed: Value = serde_json::from_str(&got.body).unwrap_or(Value::Null);
            for volatile in step
                .volatile
                .iter()
                .filter(|volatile| !ABSENT_POINTERS.contains(&volatile.pointer.as_str()))
            {
                match parsed.pointer(&volatile.pointer).and_then(Value::as_str) {
                    Some(text) if matches_pattern(&volatile.pattern, text) => {
                        body = body.replace(&format!("\"{text}\""), "\"<volatile>\"");
                    }
                    other => self.mismatch(
                        index,
                        "volatile",
                        format!("{}: {other:?}", volatile.pointer),
                    ),
                }
            }
        }
        if let Some(recorded) = with_recorded_terms(&body, &want_body) {
            body = recorded;
            self.mismatch(index, "settings-incl-vat", "terms with VAT".to_owned());
        }
        if let Some(without) = without_valid_from(&body, &want_body) {
            body = without;
            self.mismatch(index, "settings-valid-from", "extra validFrom".to_owned());
        }
        if let Some(narrowed) = tomorrow_available_narrowed(&body, &want_body) {
            body = narrowed;
            self.mismatch(
                index,
                "tomorrow-available",
                "want true got false".to_owned(),
            );
        }
        if body == want_body {
            return;
        }
        let kind = body_difference(&body, &want_body);
        if kind == "key-order" {
            self.mismatch(index, kind, "equal JSON values".to_owned());
        } else {
            let at = body
                .bytes()
                .zip(want_body.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(body.len().min(want_body.len()));
            let from = at.saturating_sub(60);
            let window = |text: &str| {
                text.get(from..(at + 100).min(text.len()))
                    .unwrap_or("")
                    .to_owned()
            };
            self.mismatch(
                index,
                kind,
                format!(
                    "at byte {at}: want …{}… got …{}…",
                    window(&want_body),
                    window(&body)
                ),
            );
        }
    }
}

const SETTINGS_PATH: &str = "/api/v1/me/settings";

/// The money fields of a settings body: the name in the recordings and the
/// name in the Rust service, where the value includes VAT.
const TERM_FIELDS: [(&str, &str); 4] = [
    ("marginCentsKwh", "marginInclVatCentsKwh"),
    ("transferDayCentsKwh", "transferDayInclVatCentsKwh"),
    ("transferNightCentsKwh", "transferNightInclVatCentsKwh"),
    ("taxCentsKwh", "taxInclVatCentsKwh"),
];

/// A recorded settings request with the field names of the Rust service.
/// The numbers stay: the Rust service reads them as prices with VAT.
fn with_incl_vat_names(body: &str) -> String {
    TERM_FIELDS
        .iter()
        .fold(body.to_owned(), |body, (old, new)| {
            body.replace(&format!("\"{old}\""), &format!("\"{new}\""))
        })
}

/// The number text of the field `key` in the JSON object text `body`.
fn number_text<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = body.split_once(&format!("\"{key}\":"))?;
    let end = rest.find([',', '}'])?;
    rest.get(..end)
}

/// `got` with the money field names of the recordings, when `got` is a
/// settings body or an error body with the names of the Rust service. A money value that differs from the recorded
/// value becomes the recorded value only when it is exactly that price with
/// the VAT of the body added: the seed loader stores such values. Every
/// other value stays, and the rest of the body must match byte for byte.
fn with_recorded_terms(got: &str, want: &str) -> Option<String> {
    let settings_body = got.starts_with(r#"{"userId":""#) || got.starts_with(r#"{"error":""#);
    if !settings_body || !TERM_FIELDS.iter().any(|(_, new)| got.contains(new)) {
        return None;
    }
    let mut body = TERM_FIELDS
        .iter()
        .fold(got.to_owned(), |body, (old, new)| body.replace(new, old));
    let number = |text: &str, key: &str| number_text(text, key)?.parse::<f64>().ok();
    let Some(vat) = number(got, "vatPercent") else {
        return Some(body);
    };
    for (old, new) in TERM_FIELDS {
        let (Some(mine), Some(theirs)) = (number_text(got, new), number_text(want, old)) else {
            continue;
        };
        let (Ok(with_vat), Ok(recorded)) = (mine.parse::<f64>(), theirs.parse::<f64>()) else {
            continue;
        };
        let without_vat = spot_price_domain::settings::excl_vat(with_vat, vat);
        if mine != theirs && without_vat.map(f64::to_bits) == Some(recorded.to_bits()) {
            body = body.replace(&format!("\"{old}\":{mine}"), &format!("\"{old}\":{theirs}"));
        }
    }
    Some(body)
}

#[test]
fn settings_incl_vat_accepts_only_new_names_and_exact_prices_with_vat() {
    let want = r#"{"userId":"u","marginCentsKwh":0.49,"transferDayCentsKwh":2.92,"transferNightCentsKwh":1.37,"taxCentsKwh":2.82752,"vatPercent":25.5,"area":"FI"}"#;
    // The names of the Rust service with the recorded numbers.
    let renamed = with_incl_vat_names(want);
    assert!(renamed.contains(r#""marginInclVatCentsKwh":0.49"#));
    assert_eq!(with_recorded_terms(&renamed, want).as_deref(), Some(want));
    // The numbers of the seed loader: each recorded price with 25.5 % VAT.
    let seeded = r#"{"userId":"u","marginInclVatCentsKwh":0.61495,"transferDayInclVatCentsKwh":3.6645999999999996,"transferNightInclVatCentsKwh":1.71935,"taxInclVatCentsKwh":3.5485375999999995,"vatPercent":25.5,"area":"FI"}"#;
    assert_eq!(with_recorded_terms(seeded, want).as_deref(), Some(want));
    // A price that is not the recorded price with VAT stays a difference.
    let other = seeded.replace("0.61495", "0.61496");
    assert_ne!(with_recorded_terms(&other, want).as_deref(), Some(want));
    // Another VAT makes the same numbers a difference.
    let other_vat = seeded.replace("25.5", "24");
    let want_other_vat = want.replace("25.5", "24");
    assert_ne!(
        with_recorded_terms(&other_vat, &want_other_vat),
        Some(want_other_vat)
    );
    // A validation text has the new name too.
    assert_eq!(
        with_recorded_terms(
            r#"{"error":"marginInclVatCentsKwh: Too small: expected number to be >=0"}"#,
            ""
        )
        .as_deref(),
        Some(r#"{"error":"marginCentsKwh: Too small: expected number to be >=0"}"#)
    );
    // A body without the new names is not a settings body of the Rust service.
    assert_eq!(with_recorded_terms(want, want), None);
    // Another body with the new names, for example the setup page.
    assert_eq!(
        with_recorded_terms("<script>terms.marginInclVatCentsKwh</script>", ""),
        None
    );
}

/// A settings body `got` without its last field `validFrom`, when `want` is
/// a settings body without that field and the value is a `YYYY-MM-DD` date.
/// The Rust service adds the date of the terms version; the rest of the
/// body must still match byte for byte.
fn without_valid_from(got: &str, want: &str) -> Option<String> {
    const KEY: &str = r#","validFrom":""#;
    const USER: &str = r#"{"userId":""#;
    if !got.starts_with(USER) || !want.starts_with(USER) || want.contains("validFrom") {
        return None;
    }
    let (rest, value) = got.rsplit_once(KEY)?;
    let date = value.strip_suffix("\"}")?;
    (date.len() == 10 && date.parse::<jiff::civil::Date>().is_ok()).then(|| format!("{rest}}}"))
}

#[test]
fn settings_valid_from_accepts_only_a_trailing_date() {
    let want = r#"{"userId":"u","marginCentsKwh":0.49,"area":"FI"}"#;
    let with = |tail: &str| want.replacen('}', tail, 1);
    assert_eq!(
        without_valid_from(&with(r#","validFrom":"1970-01-01"}"#), want).as_deref(),
        Some(want)
    );
    // The value is not a date, the field is not last, or it is another field.
    for tail in [
        r#","validFrom":"1970-1-1"}"#,
        r#","validFrom":"2026-02-30"}"#,
        r#","validFrom":null}"#,
        r#","validFrom":"1970-01-01","extra":1}"#,
        r#","validfrom":"1970-01-01"}"#,
    ] {
        assert_eq!(without_valid_from(&with(tail), want), None, "{tail}");
    }
    // Another difference stays a difference after the removal.
    let other = with(r#","validFrom":"1970-01-01"}"#).replace("0.49", "0.5");
    assert_ne!(without_valid_from(&other, want).as_deref(), Some(want));
    // A recording with the field, or a body that is not a settings body.
    let recorded = with(r#","validFrom":"1970-01-01"}"#);
    assert_eq!(without_valid_from(&recorded, &recorded), None);
    assert_eq!(
        without_valid_from(
            r#"{"error":"x","validFrom":"1970-01-01"}"#,
            r#"{"error":"x"}"#
        ),
        None
    );
}

/// `got` with its one `"tomorrowAvailable":false` set to `true` when `want`
/// has `true` there. The Rust service is true only for a complete next day;
/// the rest of the body must still match byte for byte.
fn tomorrow_available_narrowed(got: &str, want: &str) -> Option<String> {
    const FALSE: &str = r#""tomorrowAvailable":false"#;
    const TRUE: &str = r#""tomorrowAvailable":true"#;
    (got.matches(FALSE).count() == 1 && !got.contains(TRUE) && want.matches(TRUE).count() == 1)
        .then(|| got.replacen(FALSE, TRUE, 1))
}

#[test]
fn tomorrow_available_narrows_only_from_true_to_false() {
    let body = |value: &str| {
        format!(r#"{{"area":"FI","today":[],"tomorrowAvailable":{value},"tomorrow":[]}}"#)
    };
    assert_eq!(
        tomorrow_available_narrowed(&body("false"), &body("true")),
        Some(body("true"))
    );
    assert_eq!(
        tomorrow_available_narrowed(&body("true"), &body("false")),
        None
    );
    assert_eq!(
        tomorrow_available_narrowed(&body("true"), &body("true")),
        None
    );
    assert_eq!(
        tomorrow_available_narrowed(&body("false"), &body("false")),
        None
    );
    assert_eq!(tomorrow_available_narrowed("{}", &body("true")), None);
}

/// Clears every application table and loads the seed and the case setup.
async fn reset(pool: &PgPool, seed: &str, setup: Option<&str>) {
    sqlx::raw_sql(
        r#"TRUNCATE app_sessions, api_keys, user_settings, usernames, account, "user", prices,
           fingrid_actuals, fingrid_forecasts, weather_forecasts, weather_daily_forecasts
           RESTART IDENTITY CASCADE"#,
    )
    .execute(pool)
    .await
    .unwrap();
    crate::common::load_golden_seed(pool, seed, setup).await;
}

#[sqlx::test(migrator = "spot_price_server::db::MIGRATOR")]
async fn the_typescript_cases_replay(pool: PgPool) {
    let cases: Vec<Case> = serde_json::from_str(&read("cases.json")).unwrap();
    let vectors: AuthVectors = serde_json::from_str(&read("auth-vectors.json")).unwrap();
    let seeded_cookies: BTreeMap<String, String> = vectors
        .cookie_vectors
        .iter()
        .map(|v| {
            (
                v.cookie_value.clone(),
                spot_price_server::auth::random::hex(v.token.as_bytes()),
            )
        })
        .collect();
    let seed = read("seed.sql");
    // The file covers the forecast window of the seed. It is made on
    // 2026-10-24, the day of the forecast cases.
    let source_server =
        FakeServer::start(|_| raw(StatusCode::OK, prediction_file("2026-10-22T21:00:00Z", 219)))
            .await;
    let source = forecast_source(&source_server);
    let only = std::env::var("GOLDEN_ONLY").ok();
    let options = (*pool.connect_options()).clone();
    let mut mismatches = Vec::new();
    let mut replayed = 0;
    for case in &cases {
        if only
            .as_deref()
            .is_some_and(|only| !case.name.contains(only))
        {
            continue;
        }
        reset(&pool, &seed, case.setup_sql.as_deref()).await;
        let case_pool = PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options.clone())
            .await
            .unwrap();
        let clock = Arc::new(StepClock(Mutex::new(case.clock.parse().unwrap())));
        let base_url = if case.profile == "production" {
            "https://spot.calmdonut.com"
        } else {
            "http://localhost:3000"
        };
        let forecast = ForecastCache::default();
        forecast
            .refresh(&case_pool, &source, clock.now(), "test")
            .await;
        let state = AppState::new(case_pool.clone(), clock.clone(), &base_url.parse().unwrap())
            .with_forecast(forecast);
        let mut replay = Replay {
            case,
            app: router(state),
            clock,
            pool: case_pool.clone(),
            history: Vec::new(),
            mismatches: Vec::new(),
            seeded_cookies: &seeded_cookies,
        };
        replay.run().await;
        mismatches.extend(replay.mismatches);
        case_pool.close().await;
        replayed += 1;
    }
    let listed: BTreeSet<(String, usize, String)> = INTENTIONAL
        .iter()
        .filter(|(case, ..)| only.as_deref().is_none_or(|only| case.contains(only)))
        .map(|(case, step, kind, _)| ((*case).to_owned(), *step, (*kind).to_owned()))
        .collect();
    let found: BTreeSet<(String, usize, String)> = mismatches
        .iter()
        .map(|(case, step, kind, _)| (case.clone(), *step, kind.clone()))
        .collect();
    let unexpected: Vec<&Mismatch> = mismatches
        .iter()
        .filter(|(case, step, kind, _)| !listed.contains(&(case.clone(), *step, kind.clone())))
        .collect();
    let stale: Vec<&(String, usize, String)> = listed.difference(&found).collect();
    let report = unexpected
        .iter()
        .map(|(case, step, kind, detail)| format!("{case} #{step} {kind}: {detail}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(replayed > 0, "no case matched GOLDEN_ONLY");
    assert!(
        unexpected.is_empty() && stale.is_empty(),
        "{} unexpected mismatches:\n{report}\nstale intentional entries: {stale:?}",
        unexpected.len()
    );
}

/// A recorded forecast body: [`forecast_body`] with bands.
fn recorded_forecast_body() -> String {
    forecast_body("6.429", "7.189", "").replace(
        r#""entries":["#,
        r#""bands":{"nominalCoverage":0.8,"observedCoverage":null,"generatedAt":""},"entries":["#,
    )
}

/// A forecast body with two entries; `{a}`, `{b}`, and `{rest}` fill in.
fn forecast_body(a: &str, b: &str, rest: &str) -> String {
    format!(
        r#"{{"forecast":true,"area":"FI","available":true,"degraded":false,"entries":[{{"start":"2026-10-25T22:00:00.000Z","estimatedSpotCentsKwh":{a},"estimatedTotalCentsKwh":13.951}},{{"start":"2026-10-25T22:15:00.000Z","estimatedSpotCentsKwh":{b},"estimatedTotalCentsKwh":14.905,"estimatedSpotLowCentsKwh":1.5,"estimatedSpotHighCentsKwh":9}}]{rest}}}"#
    )
}

#[test]
fn forecast_source_accepts_changed_estimate_numbers_without_bands() {
    let want = recorded_forecast_body();
    for got in [
        forecast_body("6.497", "7.189", ""),
        forecast_body("-0.5", "1e2", ""),
        forecast_body("6.429", "7.189", "")
            .replace("13.951", "14.037")
            .replace(":9}", ":10.25}"),
    ] {
        assert_eq!(body_difference(&got, &want), "forecast-source", "{got}");
    }
}

#[test]
fn forecast_source_rejects_a_difference_outside_the_estimate_numbers() {
    let want = recorded_forecast_body();
    let changed_number = forecast_body("6.497", "7.189", "");
    for got in [
        // The bands stay.
        want.replace("6.429", "6.497"),
        // Another field changes together with an estimate number.
        changed_number.replace(r#""degraded":false"#, r#""degraded":true"#),
        changed_number.replace("22:15:00.000Z", "22:30:00.000Z"),
        changed_number.replace(r#""area":"FI""#, r#""area":"SE3""#),
        // An estimate is not a finite JSON number.
        forecast_body("null", "7.189", ""),
        forecast_body(r#""6.497""#, "7.189", ""),
        forecast_body("+6.497", "7.189", ""),
        // A field, an entry, or a key goes missing, moves, or is added.
        changed_number.replace(r#","estimatedTotalCentsKwh":13.951"#, ""),
        changed_number.replace(
            r#""estimatedSpotCentsKwh":6.497,"estimatedTotalCentsKwh":13.951"#,
            r#""estimatedTotalCentsKwh":13.951,"estimatedSpotCentsKwh":6.497"#,
        ),
        forecast_body("6.497", "7.189", r#","reason":"x""#),
    ] {
        assert_eq!(body_difference(&got, &want), "body", "{got}");
    }
    // A body that is not a forecast never gets the forecast kind.
    let plain = |v: &str| format!(r#"{{"estimatedSpotCentsKwh":{v}}}"#);
    assert_eq!(body_difference(&plain("2"), &plain("1")), "body");
}

#[test]
fn forecast_no_own_model_accepts_only_a_normal_forecast_of_the_window() {
    let normal = without_bands(&read("bodies/forecast-success.0.json.body")).unwrap();
    let no_grid_data = format!(
        r#"{{"forecast":true,"area":"FI",{RECORDED_NO_GRID_DATA}"generatedAt":"2026-10-24T09:07:30.000Z","unit":"c/kWh","resolutionMinutes":15,"entries":[]}}"#
    );
    let thin_history = read("bodies/forecast-thin-history-fallback.0.json.body");
    let no_prices = read("bodies/forecast-no-fi-prices.0.json.body");
    for want in [&no_grid_data, &thin_history] {
        assert_eq!(body_difference(&normal, want), "forecast-no-own-model");
        for got in [
            "{}".to_owned(),
            r#"{"forecast":true}"#.to_owned(),
            normal.replace(r#""degraded":false"#, r#""degraded":true"#),
            // Another window, or a missing entry field.
            normal.replacen("2026-10-25T22:00:00.000Z", "2026-10-25T21:45:00.000Z", 1),
            normal.replacen(r#""localEnd":"2026-10-26T00:15:00+02:00","#, "", 1),
        ] {
            assert_eq!(body_difference(&got, want), "body");
        }
    }
    // The window without FI prices starts at the clock of the case.
    assert_eq!(body_difference(&normal, &no_prices), "body");
}

/// The JSON pointers of the numbers in `value`.
fn number_pointers(value: &Value, at: &str, out: &mut Vec<String>) {
    match value {
        Value::Number(_) => out.push(at.to_owned()),
        Value::Object(map) => {
            for (key, value) in map {
                number_pointers(value, &format!("{at}/{key}"), out);
            }
        }
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                number_pointers(value, &format!("{at}/{index}"), out);
            }
        }
        _ => {}
    }
}

#[test]
fn forecast_source_masks_no_other_number_of_a_recorded_forecast_body() {
    let recorded: Value =
        serde_json::from_str(&read("bodies/forecast-success.0.json.body")).unwrap();
    let want = recorded.to_string();
    let bump = |body: &mut Value, pointer: &str| {
        let number = body.pointer_mut(pointer).unwrap();
        *number = Value::from(number.as_f64().unwrap() + 1.0);
    };
    let mut without_bands = recorded;
    without_bands.as_object_mut().unwrap().remove("bands");
    let mut numbers = Vec::new();
    number_pointers(&without_bands, "", &mut numbers);
    let (estimates, others): (Vec<String>, Vec<String>) =
        numbers.into_iter().partition(|pointer| {
            FORECAST_VALUE_FIELDS
                .iter()
                .any(|field| pointer.ends_with(&format!("/{field}")))
        });
    let estimate = estimates.first().unwrap();
    assert_eq!(others, ["/resolutionMinutes"]);

    let mut got = without_bands.clone();
    bump(&mut got, estimate);
    assert_eq!(body_difference(&got.to_string(), &want), "forecast-source");
    // A number outside the estimates changes together with an estimate.
    for pointer in &others {
        let mut got = without_bands.clone();
        bump(&mut got, estimate);
        bump(&mut got, pointer);
        assert_eq!(
            body_difference(&got.to_string(), &want),
            "body",
            "{pointer}"
        );
    }
}

#[test]
fn contract_document_accepts_only_the_listed_differences() {
    let want: Value = serde_json::from_str(&read("openapi.ts.json")).unwrap();
    let got = spot_price_server::http::openapi::document().unwrap();
    let kind = |got: &Value| body_difference(&got.to_string(), &want.to_string());
    assert_eq!(kind(&got), "contract-document");

    // Another change together with the listed differences.
    let mut changed = got.clone();
    changed["info"]["title"] = Value::from("Other");
    assert_eq!(kind(&changed), "body");
    let mut added = got.clone();
    added["paths"]["/api/v1/other"] = serde_json::json!({});
    assert_eq!(kind(&added), "body");
    // A listed difference that has another value, or that is missing.
    let mut reworded = got.clone();
    reworded["paths"]["/api/v1/price/history"]["get"]["description"] = Value::from("Other");
    assert_eq!(kind(&reworded), "body");
    let mut without = got.clone();
    without["paths"]
        .as_object_mut()
        .unwrap()
        .remove("/api/v1/me/settings/versions");
    assert_eq!(kind(&without), "body");
    // A document that is not an OpenAPI document.
    assert_eq!(
        body_difference(r#"{"a":1,"validFrom":"x"}"#, r#"{"a":1}"#),
        "body"
    );
}

#[test]
fn equal_json_values_are_still_a_key_order_difference() {
    let want = forecast_body("6.429", "7.189", "");
    let got = want.replace(
        r#""area":"FI","available":true"#,
        r#""available":true,"area":"FI""#,
    );
    assert_eq!(body_difference(&got, &want), "key-order");
}
