//! The served FI forecast: the public file of nordpool-predict-fi. The file
//! has one price for each UTC hour, in c/kWh with VAT.

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};

use super::quarter::{HOUR_MS, QUARTER_MS};
use super::{ForecastSpotPoint, ForecastWindow, QuarterMap, QuarterStart};
use crate::js::round3;
use crate::time::local_date;

/// The `reason` of a forecast response without a usable file.
pub const REASON_SOURCE_UNAVAILABLE: &str = "Forecast source unavailable";

/// The file prices include the Finnish VAT of 25.5 %.
const SOURCE_VAT_DIVISOR: f64 = 1.255;

/// The first hour of the file is midnight in this zone, on the day before
/// the file was made.
const SOURCE_TIME_ZONE: &str = "Europe/Helsinki";

/// The largest epoch millisecond of the file that is accepted; far above
/// every real instant and exact in `f64`.
const MAX_EPOCH_MS: f64 = 1e14;

/// The file has no row, or a row breaks the documented format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the forecast source file is malformed")]
pub struct MalformedSource;

/// Why a file cannot answer for a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SourceUnusable {
    #[error("the forecast source file is stale")]
    Stale,
    #[error("the forecast source file does not cover the window")]
    Uncovered,
    #[error("the time zone of the forecast source is missing")]
    TimeZone,
}

impl SourceUnusable {
    /// A fixed code for diagnostics.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Stale => "forecast_source_stale",
            Self::Uncovered => "forecast_source_uncovered",
            Self::TimeZone => "forecast_source_time_zone",
        }
    }
}

/// A valid file as spot c/kWh without VAT for each quarter. An hour price
/// holds for its four quarters.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceForecast {
    first: QuarterStart,
    quarters: QuarterMap,
}

impl SourceForecast {
    /// Converts the `(epoch millisecond, c/kWh with VAT)` rows of the file.
    ///
    /// # Errors
    ///
    /// Returns [`MalformedSource`] for no rows, a timestamp that is not a
    /// full hour, or a price that is not finite.
    pub fn from_rows(rows: &[(f64, f64)]) -> Result<Self, MalformedSource> {
        let mut quarters = QuarterMap::new();
        for &(at, price_incl_vat) in rows {
            let hour = full_hour(at).ok_or(MalformedSource)?;
            if !price_incl_vat.is_finite() {
                return Err(MalformedSource);
            }
            let spot = round3(price_incl_vat / SOURCE_VAT_DIVISOR);
            for quarter in 0..4 {
                quarters.insert(hour.offset(quarter * QUARTER_MS), spot);
            }
        }
        let (&first, _) = quarters.first_key_value().ok_or(MalformedSource)?;
        Ok(Self { first, quarters })
    }

    /// The quarters of `window`, when the file is valid at `now`: on the
    /// Helsinki day that the file was made and on the next day.
    ///
    /// # Errors
    ///
    /// Returns [`SourceUnusable`] when the file is older than that, or when
    /// a quarter of the window has no price.
    pub fn series(
        &self,
        window: &ForecastWindow,
        now: Timestamp,
    ) -> Result<Vec<ForecastSpotPoint>, SourceUnusable> {
        let zone = TimeZone::get(SOURCE_TIME_ZONE).map_err(|_| SourceUnusable::TimeZone)?;
        let first = self.first.timestamp().map_err(|_| SourceUnusable::Stale)?;
        let oldest_valid = local_date(now, &zone).saturating_sub(2.days());
        if local_date(first, &zone) < oldest_valid {
            return Err(SourceUnusable::Stale);
        }
        let start = QuarterStart::floor(window.series_start);
        let end = QuarterStart::floor(window.series_end);
        std::iter::successors(Some(start), |quarter| Some(quarter.offset(QUARTER_MS)))
            .take_while(|quarter| *quarter < end)
            .map(|quarter| {
                let spot = self.quarters.get(&quarter);
                Ok(ForecastSpotPoint {
                    start: quarter,
                    estimated_spot_cents_kwh: *spot.ok_or(SourceUnusable::Uncovered)?,
                    band: None,
                })
            })
            .collect()
    }
}

/// The hour that starts at the epoch millisecond `at`.
fn full_hour(at: f64) -> Option<QuarterStart> {
    if at.fract() != 0.0 || !(0.0..=MAX_EPOCH_MS).contains(&at) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the value is an integer inside the i64 range"
    )]
    let ms = at as i64;
    (ms % HOUR_MS == 0).then(|| QuarterStart::from_millisecond(ms))
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;

    fn ts(iso: &str) -> Timestamp {
        iso.parse().unwrap()
    }

    #[expect(clippy::cast_precision_loss, reason = "epoch milliseconds fit f64")]
    fn ms(at: Timestamp) -> f64 {
        at.as_millisecond() as f64
    }

    /// `hours` rows from `first`; row `i` has the price `i * 1.255`.
    fn rows(first: &str, hours: u32) -> Vec<(f64, f64)> {
        (0..hours)
            .map(|i| {
                let at = ts(first) + SignedDuration::from_hours(i64::from(i));
                (ms(at), f64::from(i) * 1.255)
            })
            .collect()
    }

    fn file(first: &str, hours: u32) -> SourceForecast {
        SourceForecast::from_rows(&rows(first, hours)).unwrap()
    }

    /// The window after the last published quarter `last`.
    fn window(last: &str) -> ForecastWindow {
        ForecastWindow::new(Some(ts(last)), ts(last)).unwrap()
    }

    #[test]
    fn the_series_has_no_vat_and_holds_each_hour_over_its_quarters() {
        // The file starts at midnight of 23 October in Helsinki.
        let file = file("2026-10-22T21:00:00Z", 219);
        let series = file
            .series(&window("2026-10-25T21:45:00Z"), ts("2026-10-24T09:07:30Z"))
            .unwrap();
        // Three days of quarters, clipped to the window.
        assert_eq!(series.len(), 288);
        assert_eq!(
            series[0].start.timestamp().unwrap(),
            ts("2026-10-25T22:00:00Z")
        );
        assert_eq!(
            series[287].start.timestamp().unwrap(),
            ts("2026-10-28T21:45:00Z")
        );
        // The window starts 73 hours after the first row.
        let spots: Vec<f64> = series.iter().map(|p| p.estimated_spot_cents_kwh).collect();
        assert_eq!(spots[..5], [73.0, 73.0, 73.0, 73.0, 74.0]);
        assert_eq!(spots[287], 144.0);
        assert!(series.iter().all(|point| point.band.is_none()));
    }

    #[test]
    fn a_price_is_divided_by_the_vat_and_can_be_negative() {
        let at = ms(ts("2026-10-24T21:00:00Z"));
        let spot = |price| {
            let file = SourceForecast::from_rows(&[(at, price)]).unwrap();
            *file.quarters.first_key_value().unwrap().1
        };
        assert_eq!(spot(12.55), 10.0);
        assert_eq!(spot(5.0), 3.984);
        assert_eq!(spot(-1.255), -1.0);
    }

    #[test]
    fn a_window_inside_an_hour_starts_at_that_quarter() {
        let file = file("2026-10-22T21:00:00Z", 219);
        let series = file
            .series(&window("2026-10-25T22:15:00Z"), ts("2026-10-24T09:07:30Z"))
            .unwrap();
        let spots: Vec<f64> = series.iter().map(|p| p.estimated_spot_cents_kwh).collect();
        assert_eq!(spots[..3], [73.0, 73.0, 74.0]);
        assert_eq!(spots.len(), 288);
    }

    #[test]
    fn a_missing_hour_of_the_window_makes_the_file_unusable() {
        let now = ts("2026-10-24T09:07:30Z");
        let window = window("2026-10-25T21:45:00Z");
        // 73 hours before the window and 72 hours in the window.
        let all = rows("2026-10-22T21:00:00Z", 145);
        let series = |rows: &[(f64, f64)]| {
            SourceForecast::from_rows(rows)
                .unwrap()
                .series(&window, now)
                .map(|series| series.len())
        };
        assert_eq!(series(&all), Ok(288));
        for missing in [73, 100, 144] {
            let mut gap = all.clone();
            gap.remove(missing);
            assert_eq!(series(&gap), Err(SourceUnusable::Uncovered), "{missing}");
        }
        // A gap before the window does not matter.
        let mut before = all.clone();
        before.remove(72);
        assert_eq!(series(&before), Ok(288));
    }

    #[test]
    fn a_file_is_valid_until_the_end_of_the_day_after_it_was_made() {
        let state = |first: &str, now: &str| {
            file(first, 219)
                .series(&window("2026-10-25T21:45:00Z"), ts(now))
                .err()
        };
        // Made on 24 October: the first hour is 23 October 00:00 (+03:00).
        // Its last valid day, 25 October, has 25 hours and ends at 22:00Z.
        let made_24 = "2026-10-22T21:00:00Z";
        assert_eq!(state(made_24, "2026-10-24T09:00:00Z"), None);
        assert_eq!(state(made_24, "2026-10-25T21:59:59Z"), None);
        assert_eq!(
            state(made_24, "2026-10-25T22:00:00Z"),
            Some(SourceUnusable::Stale)
        );
        // Made on 25 October: valid until 26 October 24:00 (+02:00).
        let made_25 = "2026-10-23T21:00:00Z";
        assert_eq!(state(made_25, "2026-10-26T21:59:59Z"), None);
        assert_eq!(
            state(made_25, "2026-10-26T22:00:00Z"),
            Some(SourceUnusable::Stale)
        );
    }

    #[test]
    fn the_validity_follows_the_short_spring_day() {
        // Made on 28 March 2026: the first hour is 27 March 00:00 (+02:00).
        // 29 March has 23 hours and ends at 21:00Z.
        let file = file("2026-03-26T22:00:00Z", 219);
        let window = window("2026-03-29T21:45:00Z");
        assert!(file.series(&window, ts("2026-03-29T20:59:59Z")).is_ok());
        assert_eq!(
            file.series(&window, ts("2026-03-29T21:00:00Z")),
            Err(SourceUnusable::Stale)
        );
    }

    #[test]
    fn malformed_rows_are_rejected() {
        let at = ms(ts("2026-10-24T21:00:00Z"));
        for rows in [
            vec![],
            vec![(at, f64::NAN)],
            vec![(at, 1.0), (at + 3_600_000.0, f64::INFINITY)],
            vec![(at + 1.0, 1.0)],
            vec![(at + 900_000.0, 1.0)],
            vec![(at + 0.5, 1.0)],
            vec![(f64::NAN, 1.0)],
            vec![(1e300, 1.0)],
        ] {
            assert_eq!(
                SourceForecast::from_rows(&rows),
                Err(MalformedSource),
                "{rows:?}"
            );
        }
    }
}
