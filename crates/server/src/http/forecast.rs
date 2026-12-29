//! `GET /api/v1/price/forecast`: the FI price estimate.
//!
//! The estimate is the external forecast in the cache
//! (`crate::forecast_cache`). The handler applies the contract terms and the
//! time zone of the user per request. It never calls the upstream: without a
//! usable file it answers `available: false`.

use axum::Extension;
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use jiff::Timestamp;
use spot_price_domain::areas::Area;
use spot_price_domain::endpoints::PRICE_UNIT;
use spot_price_domain::forecast::{
    FORECAST_AREA, ForecastSpotPoint, REASON_FI_ONLY, REASON_SETTINGS_NOT_FOUND,
    REASON_SOURCE_UNAVAILABLE, to_forecast_entries_at,
};
use spot_price_domain::price::apply_contract_terms;
use spot_price_domain::settings::ContractSchedule;

use super::api_key::ApiUser;
use super::dto::{ForecastEntryDto, ForecastResponseDto};
use super::input::{self, Query};
use super::price::{Internal, load_schedule, resolution};
use super::{AppState, wire};

/// A forecast estimate for the days that Nord Pool has not published.
#[utoipa::path(
    get,
    path = "/api/v1/price/forecast",
    tag = "Forecast",
    summary = "FI price forecast (estimate)",
    description = "Returns a clearly-labelled price ESTIMATE for the days Nord Pool has not published yet. The estimate is the external FI forecast of nordpool-predict-fi (https://github.com/vividfog/nordpool-predict-fi, MIT) without its VAT; each hour price applies to its four quarters, and your contract terms give the total. The response has no bands. Structurally distinct from the real-price endpoints — every money field is named `estimated*` and the response carries `forecast: true`. FI only; other areas return available:false. When the source file is missing, stale, or does not cover the whole forecast window, the response is available:false with the reason 'Forecast source unavailable'.",
    security(("BearerAuth" = [])),
    params(("area" = Option<String>, Query, description = "Delivery area. The forecast is FI-only; other areas return available:false.")),
    responses(
        (status = 200, description = "Forecast estimate (check available/degraded/confidence). Non-FI areas return available:false.", body = ForecastResponseDto),
        (status = 404, description = "User settings not found", body = ForecastResponseDto)
    )
)]
pub async fn forecast(
    State(state): State<AppState>,
    Extension(user): Extension<ApiUser>,
    RawQuery(raw): RawQuery,
) -> Response {
    let area = match input::area_query(&Query::parse(raw.as_deref())) {
        Ok(area) => area,
        Err(text) => return wire::error(StatusCode::BAD_REQUEST, &text),
    };
    answer(&state, &user.0, area)
        .await
        .unwrap_or_else(Response::from)
}

/// The body of a forecast without entries.
fn unavailable(area: Area, reason: &'static str, generated_at: Timestamp) -> ForecastResponseDto {
    ForecastResponseDto {
        forecast: true,
        area: area.code().to_owned(),
        available: false,
        degraded: true,
        confidence: "low",
        reason: Some(reason),
        generated_at: wire::iso(generated_at),
        unit: PRICE_UNIT,
        resolution_minutes: resolution(),
        bands: None,
        entries: Vec::new(),
    }
}

async fn answer(state: &AppState, user_id: &str, area: Area) -> Result<Response, Internal> {
    let now = state.now();
    let Some(schedule) = load_schedule(state, user_id).await? else {
        return Ok(wire::json(
            StatusCode::NOT_FOUND,
            &unavailable(area, REASON_SETTINGS_NOT_FOUND, now),
        ));
    };
    if area != FORECAST_AREA {
        return Ok(wire::json(
            StatusCode::OK,
            &unavailable(area, REASON_FI_ONLY, now),
        ));
    }
    let served = state.forecast.current().and_then(|snapshot| {
        let series = snapshot.series(now).ok()?;
        Some((series, snapshot.fetched_at))
    });
    let body = match served {
        Some((series, fetched_at)) => available(&series, fetched_at, &schedule, area)?,
        None => unavailable(area, REASON_SOURCE_UNAVAILABLE, now),
    };
    Ok(wire::json(StatusCode::OK, &body))
}

/// The body of a forecast for one user. Each quarter uses the contract terms
/// that `schedule` gives for its start.
fn available(
    series: &[ForecastSpotPoint],
    fetched_at: Timestamp,
    schedule: &ContractSchedule,
    area: Area,
) -> Result<ForecastResponseDto, Internal> {
    let zone = schedule.timezone().time_zone();
    let entries = to_forecast_entries_at(series, zone, |start, spot, hour| {
        let hour = u8::try_from(hour).unwrap_or(0);
        apply_contract_terms(spot, schedule.settings_at(start), hour).total_cents_kwh
    })
    .map_err(|_| {
        tracing::error!(code = "time_range", "a forecast quarter is out of range");
        Internal
    })?;
    Ok(ForecastResponseDto {
        forecast: true,
        area: area.code().to_owned(),
        available: true,
        degraded: false,
        confidence: "normal",
        reason: None,
        generated_at: wire::iso(fetched_at),
        unit: PRICE_UNIT,
        resolution_minutes: resolution(),
        bands: None,
        entries: entries.iter().map(ForecastEntryDto::from).collect(),
    })
}
