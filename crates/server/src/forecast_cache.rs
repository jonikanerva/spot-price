//! The served FI forecast in memory (STACK.md §9).
//!
//! The cache holds the last valid file of the forecast source and the
//! forecast window. The refreshes run at start-up, every hour, and after a
//! price run that stored prices, because a new price moves the window. The
//! handler reads only the cache and never calls the upstream.

use std::sync::{Arc, PoisonError, RwLock};

use jiff::Timestamp;
use spot_price_domain::forecast::{
    FORECAST_AREA, ForecastSpotPoint, ForecastWindow, SourceForecast, SourceUnusable,
};
use spot_price_domain::time::truncate_to_millisecond;
use sqlx::PgPool;

use crate::store::prices;
use crate::upstream::forecast_source::ForecastSourceClient;

/// One fetched file and the window that it must answer.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub source: Arc<SourceForecast>,
    /// The instant of the fetch of `source`: the `generatedAt` of the
    /// response.
    pub fetched_at: Timestamp,
    pub window: ForecastWindow,
}

impl Snapshot {
    /// The forecast of the window at `now`.
    ///
    /// # Errors
    ///
    /// Returns [`SourceUnusable`] when the file is stale at `now` or does
    /// not cover the window.
    pub fn series(&self, now: Timestamp) -> Result<Vec<ForecastSpotPoint>, SourceUnusable> {
        self.source.series(&self.window, now)
    }
}

/// The shared forecast. Cloning shares the same content.
#[derive(Debug, Clone, Default)]
pub struct ForecastCache {
    inner: Arc<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    current: RwLock<Option<Snapshot>>,
    /// Serialises the refreshes, so a slow older one cannot replace a newer
    /// result.
    refresh: tokio::sync::Mutex<()>,
}

impl ForecastCache {
    /// The current snapshot, or `None` before the first successful fetch.
    #[must_use]
    pub fn current(&self) -> Option<Snapshot> {
        self.inner
            .current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Reads the window from the latest stored FI price and fetches the
    /// file. A failed fetch keeps the previous file with the new window. A
    /// failed window read keeps the previous snapshot. `trigger` is the
    /// label of the log lines.
    pub async fn refresh(
        &self,
        pool: &PgPool,
        client: &ForecastSourceClient,
        now: Timestamp,
        trigger: &'static str,
    ) {
        let _serial = self.inner.refresh.lock().await;
        let now = truncate_to_millisecond(now);
        let window = match prices::get_latest_delivery_start(pool, FORECAST_AREA).await {
            Ok(last) => ForecastWindow::new(last, now).map_err(|_| "time_range"),
            Err(error) => Err(error.code()),
        };
        let window = match window {
            Ok(window) => window,
            Err(reason) => {
                tracing::warn!(
                    job = "forecast_source",
                    stage = trigger,
                    code = "forecast_window",
                    reason,
                    "the forecast window could not be read; the previous forecast stays"
                );
                return;
            }
        };
        let snapshot = match client.fetch().await {
            Ok(source) => {
                tracing::info!(
                    job = "forecast_source",
                    stage = trigger,
                    "forecast source fetched"
                );
                Some(Snapshot {
                    source: Arc::new(source),
                    fetched_at: now,
                    window,
                })
            }
            Err(error) => {
                tracing::warn!(
                    job = "forecast_source",
                    stage = trigger,
                    code = "forecast_source_fetch",
                    reason = error.code(),
                    "the forecast source fetch failed; the previous file stays"
                );
                self.current()
                    .map(|previous| Snapshot { window, ..previous })
            }
        };
        let Some(snapshot) = snapshot else { return };
        if let Err(unusable) = snapshot.series(now) {
            tracing::warn!(
                job = "forecast_source",
                stage = trigger,
                code = unusable.code(),
                generated_at = snapshot.fetched_at.to_string(),
                "the forecast is unavailable"
            );
        }
        *self
            .inner
            .current
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(snapshot);
    }
}
