# Spot Price

Nord Pool spot electricity price API with total price calculation and cheapest window finder. Built for Home Assistant and home automation integrations.

## What it does

Spot Price fetches day-ahead electricity prices from Nord Pool, combines them with your contract terms (margin, transfer fees, taxes), and exposes a REST API that returns:

- **Current total price** with full cost breakdown
- **Cheapest contiguous window** for scheduling flexible loads (EV charging, water heater, sauna, etc.)
- **Today's and tomorrow's prices** as quarter-hourly time series
- **Historical prices** for an inclusive local date range (up to 31 days)
- **A clearly-labelled FI price estimate** for the days Nord Pool has not published yet (the external forecast of [nordpool-predict-fi](https://github.com/vividfog/nordpool-predict-fi) — never presented as a published price)

Supports all 21 Nord Pool delivery areas across the Nordics, Baltics, and Central Europe.

## Tech stack

| Component  | Choice                                                                     |
| ---------- | -------------------------------------------------------------------------- |
| Language   | Rust 1.101 (edition 2024)                                                  |
| Framework  | [Axum](https://docs.rs/axum) + Tokio                                       |
| Database   | PostgreSQL via [SQLx](https://docs.rs/sqlx) (checked queries, no ORM)      |
| Time       | [Jiff](https://docs.rs/jiff) with the bundled time zone database           |
| Auth       | Username and password (Better Auth-compatible scrypt hashes), API keys     |
| Scheduling | In-process jobs (croner): Nord Pool, forecast, Fingrid, OpenWeatherMap     |
| Testing    | nextest, golden files from the former TypeScript service, Playwright       |
| Hosting    | Railway for the service (Railpack, `railpack.json`); Neon for the database |

`STACK.md` holds the full technical contract.

## API endpoints

All `/api/v1/price/*` endpoints require an API key via `Authorization: Bearer <key>` header.

| Method | Endpoint                 | Description                                                                            |
| ------ | ------------------------ | -------------------------------------------------------------------------------------- |
| GET    | `/api/v1/price/now`      | Current total price with breakdown                                                     |
| GET    | `/api/v1/price/today`    | All of today's prices with total cost                                                  |
| GET    | `/api/v1/price/tomorrow` | Tomorrow's prices; `available` only once all of tomorrow is known (~12:00 UTC)         |
| GET    | `/api/v1/price/all`      | All currently-known published prices in one list (today, plus tomorrow once published) |
| GET    | `/api/v1/price/cheapest` | Cheapest contiguous window for a duration                                              |
| GET    | `/api/v1/price/history`  | Historical total prices for an inclusive local date range                              |
| GET    | `/api/v1/price/forecast` | FI-only price **estimate** for days Nord Pool has not published yet                    |
| GET    | `/api/public/spot`       | Public spot prices (no auth required)                                                  |
| GET    | `/health`                | Health check                                                                           |

The web UI also uses session-protected `/api/v1/me/*` routes (settings, chart); these are part of the setup UI, not the API-key surface.

### Authentication

`POST /api/session/login-or-signup` with `{username, password}` returns a session cookie. `GET /api/keys` (with that cookie) returns or creates the API key. Use it as `Authorization: Bearer <key>`.

The interactive API reference is served at `/api/docs` and the OpenAPI 3.1 document at `/api/v1/openapi.json`.

### Query parameters

**`/api/v1/price/cheapest`**

| Parameter   | Required | Description                                   |
| ----------- | -------- | --------------------------------------------- |
| `duration`  | Yes      | Window length in minutes (1-1440)             |
| `startTime` | No       | ISO 8601 start bound (default: now)           |
| `endTime`   | No       | ISO 8601 end bound (default: end of tomorrow) |
| `maxPrice`  | No       | Max allowed interval total (c/kWh, inclusive) |

**`/api/v1/price/history`**

| Parameter | Required | Description                                                             |
| --------- | -------- | ----------------------------------------------------------------------- |
| `from`    | Yes      | Inclusive range start, `YYYY-MM-DD`, interpreted in the user's timezone |
| `to`      | Yes      | Inclusive range end, `YYYY-MM-DD`, interpreted in the user's timezone   |

Each interval uses the contract terms that applied at that interval: the terms version of the local date of the interval start. The setup UI saves a terms version with a valid-from date and lists, edits, and deletes the versions. The server enforces `from <= to` and a maximum inclusive span of 31 days; out-of-range requests return `400`. An empty-but-valid range returns `200` with `available: false` and an empty `prices` array.

**`/api/v1/price/forecast`**

| Parameter | Required | Description                                                                                    |
| --------- | -------- | ---------------------------------------------------------------------------------------------- |
| `area`    | No       | Delivery area (default: `FI`). The forecast is FI-only; other areas return `available: false`. |

The forecast is a **clearly-labelled estimate**, not a published price. Every money field is named `estimatedSpotCentsKwh` / `estimatedTotalCentsKwh`, each entry carries `estimated: true`, and the response carries `forecast: true` — so it shares no money-field name with the real-price endpoints and a misrouted consumer cannot read an estimate as a published price. Check `available`: when the source file is missing, stale, or does not cover the whole forecast window, the response has `available: false`, `degraded: true`, `confidence: "low"`, and the reason `Forecast source unavailable`. There is no fallback model.

The estimate is the FI forecast of nordpool-predict-fi without its VAT. The source has one price for each hour; it applies to the four quarters of that hour. The service fetches the file at start-up, every hour, and after each price fetch that stores prices, and keeps it in memory. Your contract terms and time zone apply per request. `generatedAt` is the time when the service fetched the served file, not the request time.

**`/api/public/spot`**

| Parameter | Required | Description                         |
| --------- | -------- | ----------------------------------- |
| `area`    | No       | Nord Pool area code (default: `FI`) |

The response has the spot prices of today and tomorrow in the time zone of the area. `tomorrowAvailable` is `true` only when every quarter of tomorrow is stored. Before Nord Pool publishes the next day (about 12:00 UTC), `tomorrow` can already hold the first quarters of tomorrow, and `tomorrowAvailable` is `false`.

### Response types and interactive docs

Full request/response schemas with examples are available in the [Interactive API Documentation](https://spot.calmdonut.com/api/docs). The OpenAPI 3.1 spec is also available at [`/api/v1/openapi.json`](https://spot.calmdonut.com/api/v1/openapi.json).

### Error responses

All errors follow the same shape:

```json
{
  "error": "Description of what went wrong"
}
```

| Status | Meaning                                        |
| ------ | ---------------------------------------------- |
| 400    | Invalid request (bad parameters, invalid area) |
| 401    | Missing or invalid API key                     |
| 403    | Registration closed (user cap reached)         |
| 404    | No price data available                        |
| 429    | Rate limit exceeded                            |

### Rate limits

| Scope           | Limit             |
| --------------- | ----------------- |
| Global (per IP) | 120 requests/min  |
| API key         | 60 requests/min   |
| Login/signup    | 10 attempts/15min |

Standard `RateLimit-*` headers are included in responses (draft-6).

## Supported delivery areas

Finland (FI), Sweden (SE1-SE4), Norway (NO1-NO5), Denmark (DK1-DK2), Estonia (EE), Lithuania (LT), Latvia (LV), Austria (AT), Belgium (BE), France (FR), Germany (GER), Netherlands (NL), Poland (PL).

## Local development

### Prerequisites

Install [mise](https://mise.jdx.dev), [rustup](https://rustup.rs), and a container tool: the Apple [`container`](https://github.com/apple/container/releases) tool 1.0.0 or later on an Apple silicon Mac, or Docker on Linux. The database tasks start the service of Apple `container` when it is stopped; Docker must run. `rust-toolchain.toml` pins Rust. `mise.toml` pins the PostgreSQL image (`SPOT_PRICE_PG_IMAGE`) and the other tools: Node and pnpm (Playwright and Prettier only), sqlx-cli, cargo-deny, cargo-nextest, cargo-shear, and Gitleaks. Do not install PostgreSQL. The Mac does not need Docker, Colima, or OrbStack.

### Setup

```bash
git clone https://github.com/jonikanerva/spot-price.git
cd spot-price
mise trust && mise run setup   # tools, locked dependencies, Playwright browser, PostgreSQL image
mise run dev                   # dev PostgreSQL of this worktree, migrations, and the service
```

Keep local settings in `.env.local`, not `.env`: the SQLx query macros read every `.env` file at compile time.

### Local PostgreSQL

Every local PostgreSQL server runs in a container (`scripts/db.sh`, `STACK.md` §3). You do not start or stop a database yourself: `mise run dev` starts the dev database of the worktree and stops it at exit, and each test task starts its own test database and removes it at the end. Do not start or remove the containers by hand.

- **Dev server:** one per worktree. The data stays in a named volume between runs. `mise run db:info` shows its port, database, and password file. `mise run db:start` keeps it running, for example for a database tool, until `mise run db:stop`.
- **Service address:** `mise run dev` serves each worktree on its own port, not on 3000. It prints the address, and `mise run db:info` shows it. `mise run smoke` uses it. Set both `PORT` and `BETTER_AUTH_URL` in `.env.local` to choose another address.
- **Test server:** each run of `test`, `e2e`, `sqlx:check`, `sqlx:prepare`, or `verify` gets a new, empty, migrated server and removes it at the end. Runs in parallel, in one worktree or in many, do not share a database. The tests never use the `DATABASE_URL` of `.env.local` or the shell.
- **Clean-up:** each task first removes the test servers of ended runs and the dev data of removed worktrees. Before you move a worktree, write its data with `mise run db:dump <file>`.
- **Keep a failed run:** `SPOT_PRICE_DB_KEEP=failed mise run test` keeps the server and its log; `mise run db:gc` removes it.
- **Copy dev data:** `mise run db:clone <path of another worktree>`, `db:restore <file>`, and `db:reset` replace the dev database. They first write the old database to `.tmp/db/backups/`. `db:dump <file>` writes a `pg_dump` archive.
- **Sandbox:** on the Mac, the database tasks need the XPC service of `container`. In a sandbox that blocks it, they stop with "an agent sandbox blocks the Apple container service". Run the task outside the sandbox.

### Tasks

| Task                            | Description                                                                     |
| ------------------------------- | ------------------------------------------------------------------------------- |
| `mise run format`               | Format Rust and the other files (rustfmt, Prettier)                             |
| `mise run lint`                 | Clippy on every target; warnings are errors                                     |
| `mise run build`                | Release build of the server                                                     |
| `mise run test`                 | All Rust tests against a new test server                                        |
| `mise run e2e`                  | Playwright journeys against the Rust binary                                     |
| `mise run verify`               | The full gate: format, lint, query metadata, contract, scans, build, tests, e2e |
| `mise run light`                | The fast check: format, lint, script tests, and the tests without a database    |
| `mise run dev`                  | Start and migrate the dev server, then run the service with `.env.local`        |
| `mise run sqlx:prepare`         | Regenerate `.sqlx` after a query or migration change                            |
| `mise run db:start` / `db:stop` | Optional: keep the dev server running / stop it; the data stays                 |
| `mise run db:info` / `db:psql`  | Show the servers of this worktree; open `psql` on the dev database              |
| `mise run db:dump <file>`       | Write the dev database to a `pg_dump` archive                                   |
| `mise run db:restore <file>`    | Replace the dev database with an archive (backup in `.tmp/db/backups/`)         |
| `mise run db:clone <path>`      | Replace the dev database with the one of another worktree (backup first)        |
| `mise run db:reset`             | Replace the dev database with an empty one (backup first)                       |
| `mise run db:gc`                | Run the clean-up now and remove the kept test servers of this worktree          |

The server binary has three commands: `spot-price migrate`, `spot-price serve`, and `spot-price export-openapi <path>`.

### Verification & governance

There is no CI. During development, run `mise run light` and the tests of the changed parts. The full `mise run verify` runs once for each version to be merged; `DOCTRINE.md` Checks and Hard lines state who runs it and which changes need an independent `/codereview`. `STACK.md → Applicability and evidence` lists the full gate.

### Environment variables

| Variable                 | Default                 | Description                                                                                                         |
| ------------------------ | ----------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `PORT`                   | `3000`                  | Server port                                                                                                         |
| `DATABASE_URL`           | —                       | PostgreSQL connection string (required)                                                                             |
| `NODE_ENV`               | `development`           | `production` makes `BETTER_AUTH_URL` required                                                                       |
| `BETTER_AUTH_URL`        | `http://localhost:3000` | Public origin. It sets the cookie security and the allowed `Origin` of session requests                             |
| `FINGRID_API_KEY`        | —                       | Fingrid Open Data key. Without it the Fingrid job does not run. The served forecast does not need it                |
| `OPENWEATHERMAP_API_KEY` | —                       | OpenWeatherMap One Call 3.0 key. Without it the weather job does not run                                            |
| `LOG_FORMAT`             | `json`                  | `text` gives readable logs                                                                                          |
| `DATABASE_PUBLIC_URL`    | —                       | Only for `spot-price-tools --db` from a dev machine. For production, the direct Neon URL with `sslmode=verify-full` |

## How it works

1. An in-process **scheduled job** fetches day-ahead prices from the [Nord Pool Data Portal API](https://dataportal-api.nordpoolgroup.com) for all 21 delivery areas: every 2 hours as a baseline, plus a 10-minute burst during the publication window (12:00–13:59 CET) that pauses once tomorrow's prices are captured. A fetch also runs on startup.
2. Prices are stored in PostgreSQL as raw spot prices in EUR/MWh; Nord Pool's current granularity is 15-minute, and the calculator handles variable interval lengths.
3. When a user calls the API, their contract settings are applied: `total = (spot + margin + transfer + tax) * (1 + VAT%)`. The settings hold the margin, the transfer prices, and the tax with VAT, as an invoice shows them. The service removes that VAT before it applies the formula.
4. The cheapest window algorithm finds the optimal contiguous time slot using a weighted sliding window over variable-length intervals.
5. A separate **hourly** job fetches the FI forecast file of [nordpool-predict-fi](https://github.com/vividfog/nordpool-predict-fi) into memory. The FI forecast endpoint serves it as a clearly-labelled estimate for days Nord Pool has not published yet. A failure of this source can never affect published prices; the forecast then says that it is unavailable.
6. When `FINGRID_API_KEY` is set, another **hourly** job stores public Fingrid grid series (wind/consumption) in PostgreSQL. They are the inputs of the project's own forecast model, which the API no longer serves (`docs/adr/0012`).

## Backtesting

The accuracy of the project's own forecast model is measured on demand with the offline `spot-price-tools` binary (`crates/tools`). The release build does not include it, and it never runs in the server process. The API does not serve this model (`docs/adr/0012`). It replays the issue-time, leakage-guarded rolling-origin backtest and prints MAE / rMAE-vs-naive / sMAPE plus, per horizon (d+1/d+2/d+3), Spearman and precision@N and empirical band coverage.

```bash
cargo run -p spot-price-tools -- backtest --data crates/tools/data/fixture.json
cargo run -p spot-price-tools -- backtest --db [--window <days>] [--export <file>] [--compare]
cargo run -p spot-price-tools -- backtest --db [--window <days>] --ab <key=value[,key=value]>
cargo run -p spot-price-tools -- revision-magnitude --db [--window <days>]
cargo run -p spot-price-tools -- regenerate-bands --data <file>
```

- `--db` reads `DATABASE_PUBLIC_URL` (or `--db-url`) from the process environment. No `.env` file is read.
- `--db --export <file>` snapshots the assembled window; `--data <file>` replays it.
- `--ab` scores the production model (A) and a variant (B) on the same origins. It also works with `--data`, but not with `--compare`. The variant keys are `ridge_lambda`, `wind_extension_weeks`, `consumption_extension_weeks`, `latest_published` (`before` is production, `at_or_before` is the variant), and `prev_day_basis` (`utc` is production; `delivery` reads the previous CET/CEST delivery day). The paired MAE per horizon is the verdict line.

Prediction bands ship **dark** (`calibrated: false`). `regenerate-bands` rewrites `crates/domain/src/forecast/conformal_artifact.rs` only when the coverage gate clears. A human reviews and commits the result. The API returns no bands.

## Data source

Spot prices are sourced from the [Nord Pool Data Portal API](https://dataportal-api.nordpoolgroup.com/api) — the same API used by Home Assistant's official Nord Pool integration ([pynordpool](https://github.com/gjohansson-ST/pynordpool)). Data is owned by Nord Pool.

The FI price **estimate** is the forecast of [nordpool-predict-fi](https://github.com/vividfog/nordpool-predict-fi) by vividfog (MIT license), read from its public `deploy/prediction.json`. It is never blended into, or presented as, a published Nord Pool price. The forecast is a clearly-labelled estimate, FI only, and structurally separate from the real-price endpoints.

## License

Private project.
