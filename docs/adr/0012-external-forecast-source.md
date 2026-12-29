# 0012. The forecast endpoint serves nordpool-predict-fi

- Status: accepted
- Date: 2026-12-29

## Context

`GET /api/v1/price/forecast` served the project's own regression model. The
model used Fingrid grid data and the stored price history.

[nordpool-predict-fi](https://github.com/vividfog/nordpool-predict-fi) (MIT)
publishes an hourly FI price forecast in its repository. A replay compared
the two forecasts on the test quarter 2026-10-01 to 2026-12-29:

| Issue time and horizon | nordpool-predict-fi, MAE | Own model, MAE |
| ---------------------- | ------------------------ | -------------- |
| 06 UTC, D+1            | 2.72 c/kWh               | 4.11 c/kWh     |
| 13 UTC, D+2            | 3.00 c/kWh               | 4.08 c/kWh     |

The owner decided on 2026-12-29 to serve the external forecast.

## Decision

1. The service fetches `deploy/prediction.json` from the `main` branch of
   the source repository at start, every hour, and after a price run that
   stored prices. The file stays in process memory only.
2. The domain divides each price by 1.255, because the file has prices with
   VAT 25.5 %. It holds each hour over its four quarters and keeps the
   existing forecast window.
3. The file has no issue time. In 487 archived versions, the first row was
   midnight in Europe/Helsinki on the day before the file was made. The
   file is valid on the day it was made and on the next day. The first row
   must thus be at or after Helsinki midnight of today − 2 calendar days.
4. There is no fallback to the own model. When the file is missing,
   malformed, stale, or does not cover every hour of the window, the
   endpoint answers `available: false` with the reason
   `Forecast source unavailable`.
5. The v1 response structure does not change, and it has no field for the
   source. An available body has no `bands`, because the bands described the
   own model. `generatedAt` is the instant of the fetch.

## Consequences

- The forecast depends on a third party. A change of the file format, of its
  VAT percent, or of its first row needs a change here. A format change or
  an old file makes the forecast unavailable. The service cannot detect a
  changed VAT percent.
- The estimate has one value for each hour, not for each quarter.
- The own model, `crates/tools`, the Fingrid and weather jobs, and their
  tables stay for now. The API does not use them. A later PR removes them.
  The Fingrid forecast vintages and the weather forecasts cannot be fetched
  again, so that PR needs the owner's approval for their deletion.

## Cost of reversal

A revert of the PR restores the own model. No migration and no stored data
change, and the jobs still collect the model inputs. After the later removal
PR, a return to the own model also needs the deleted data.

## Reassessment

Reassess when the source stops its updates or changes its format, or when
its error is no longer lower than that of a simple alternative.
