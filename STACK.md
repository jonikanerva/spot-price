# STACK.md — Spot-price: Rust / Axum service with PostgreSQL

> One Rust service serves the spot-price REST API, a small server-rendered
> setup page, and the OpenAPI document. It runs the scheduled Nord Pool,
> forecast source, Fingrid, and OpenWeatherMap fetch jobs in the same process. Axum, Tokio,
> and Tower provide HTTP and concurrency. SQLx gives checked SQL on
> PostgreSQL. Jiff represents time. There is no browser application build.

This file adapts the agent-setup profile `stacks/STACK-RUST.md` (selection of
13 October 2026) to this repository. Use it with `DOCTRINE.md` and
`CLAUDE.md`. MUST, MUST NOT, SHOULD, and MAY have their RFC 2119 meanings.
A rule of the profile that this file does not adopt is listed in
§0 "Not applicable" with its reason, or in §13 as an exception. This file
grants no authority beyond `CLAUDE.md`.

---

## 0. Project shape

- **Project risk rationale:** the owner's home automations depend on this
  API to schedule flexible loads (sauna, EV, heating). A wrong or missing
  price costs money and comfort, not safety. A revert PR or a fix PR
  corrects most failures within minutes. The database has no backup. The
  Neon history window of 6 hours (§5) is the only restore path. Fingrid
  forecast vintages and weather forecasts cannot be fetched again.
- **Hard-line surfaces** (`DOCTRINE.md` → Hard lines):
  - Stored data that the app cannot fetch again: the Fingrid forecast
    vintages, the weather forecasts, the account, the contract settings, and
    the API keys. The surfaces are `migrations/`, the queries and the
    retention rules in `crates/server/src/store/` and
    `crates/server/src/db.rs`, the `.sqlx/` metadata, and the writes of the
    jobs in `crates/server/src/jobs/`.
  - Secrets and private data: `crates/server/src/auth/`, the session,
    account, API key, and rate limit code in `crates/server/src/http/`, the
    secret settings in `crates/server/src/config.rs`, and the private data
    of `VISION.md → Persistence and Privacy Posture`, also in logs
    (`crates/server/src/observability.rs`).
  - Access control and spending: the auth checks in
    `crates/server/src/auth/` and the session and API key checks in
    `crates/server/src/http/`, because sign-up is public; the call rate of
    the upstream APIs that need a key (`crates/server/src/jobs/scheduler.rs`,
    `crates/server/src/upstream/`); and the growth of the database against
    the Neon plan (§5).
  - The release path and its checks: `railpack.json`, `RAILWAY.md`,
    `rust-toolchain.toml`, the `migrate` and `serve` commands
    (`crates/server/src/main.rs`, `crates/server/src/lifecycle.rs`), the
    Railway and Neon settings (§15), and the check gates: the tasks of
    `mise.toml`, `scripts/`, `deny.toml`, `.gitleaks.toml`, `clippy.toml`,
    and `.claude/settings.json`.
- A hard line is about the consequence, not the file path.

- **Shape:** one Rust service in a three-crate workspace. The setup page is
  one HTML document with one inline script, rendered once at start-up.
- **Critical execution paths:** (1) API request: key check, rate limit,
  query validation, store read, domain calculation, JSON writer; (2) the
  day-ahead price fetch job. Blocking work (scrypt) runs on the
  blocking pool, not on async request tasks.
- **Applicable states:** Handle the loading, empty, and error states the
  owner can meet in that view. API answers are a typed success or a typed
  error. When Nord Pool has not published, the answer is `available: false`
  or `404`, never an estimate. The setup page also has an awaiting-first-data
  state and a signed-out state.
- **Reason for Rust:** owner decision (2026-10-14) to align with the owner's
  other Rust services on Railway (mastofeed, commute, caltodo, psstore,
  weather) and to reduce memory use.

### Not applicable (with reasons)

| Profile part                                                                     | Reason                                                                                                                                                                                   |
| -------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Frontend SPA: TypeScript 7, React, Vite, TanStack, Oxlint, Vitest (§1, §2, §2.4) | The UI is a setup page only (`VISION.md`). `crates/server/src/http/ui/` holds the TypeScript page; the chart drawing, the terms versions, and the dashboard layout differ from it.       |
| Hey API client and Zod validators (§2.1 steps 3–5)                               | No first-party client consumes the API. Home Assistant and scripts are the clients. `contract/openapi.json` is committed and drift-checked.                                              |
| RFC 9457 Problem Details (§2.2)                                                  | The v1 contract keeps `{"error": "..."}` (docs/adr/0003). A change needs `/api/v2`.                                                                                                      |
| OIDC (§2.5)                                                                      | The product uses local username and password accounts (docs/adr/0002).                                                                                                                   |
| Exact decimals (§7)                                                              | Prices are `DOUBLE PRECISION` and binary floats with JavaScript rounding (docs/adr/0003).                                                                                                |
| axe accessibility checks (§11)                                                   | Not adopted in the port. The chart drawing, the terms versions, and the dashboard layout differ from the TypeScript page. The §11 keyboard and contrast thresholds remain review checks. |
| proptest, uuid, rust_decimal, Tailwind                                           | No current need. Golden files and seeded sweeps cover the rounding rules.                                                                                                                |

### Repository layout and boundaries

```text
crates/
  domain/src/          # areas, price math, local-day rules, query rules, JavaScript number rules, forecast
  domain/tests/        # golden tests against TypeScript output
  server/src/          # config, store, upstream clients, jobs, HTTP, auth, logging, lifecycle
  server/tests/        # integration tests, HTTP golden replay, schema snapshot
  server/sqlx.toml     # SQLx macro type override (TIMESTAMPTZ -> jiff_sqlx::Timestamp)
  server/build.rs      # rebuild the server when migrations/ changes
  tools/               # offline forecast tools (backtest, regenerate-bands, revision-magnitude)
migrations/            # SQLx migrations
.sqlx/                 # committed SQLx query metadata
contract/openapi.json  # exported OpenAPI 3.1 document
e2e/                   # Playwright journeys against the Rust binary
scripts/               # db.sh, db-lock-test.sh, db-service-test.sh, smoke-local.sh, schema-snapshot.sql, golden generators (history only)
docs/adr/              # decisions
Cargo.toml  Cargo.lock  rust-toolchain.toml  clippy.toml  deny.toml  mise.toml
railpack.json  .gitleaks.toml  package.json  pnpm-lock.yaml
STACK.md  VISION.md  DOCTRINE.md  CLAUDE.md
```

- `spot-price-domain` depends only on `jiff`, `serde`, and `thiserror`. It
  MUST NOT depend on Axum, Tokio, SQLx, reqwest, or the server crate. It
  reads no clock, environment, or file; callers pass `now` and the data.
- `spot-price-server` owns all effects: configuration (`config.rs`), the
  store (`store/`), the upstream clients (`upstream/`), the jobs (`jobs/`),
  HTTP (`http/`), sign-in (`auth/`), logging (`observability.rs`), and the
  process lifecycle (`lifecycle.rs`, `main.rs`).
- `spot-price-tools` is an offline binary. The release build compiles only
  `spot-price-server`, so the tools never ship. The tools depend on the
  domain crate, not on the server crate.
- Cargo enforces the crate dependencies. Purity inside the domain crate is a
  review check.

---

## 1. Language & Runtime

- **Language:** Rust 1.101.0, edition 2024, pinned in `rust-toolchain.toml`
  with rustfmt and Clippy. `rust-version = "1.101"` in the workspace; the
  server crate repeats it (§15, Railpack).
- **Runtime:** a native Linux binary in the Railpack runtime image. A local
  macOS build does not validate the Linux artifact.
- **Package manager:** Cargo with workspace dependency inheritance, committed
  `Cargo.lock`, `--locked` on every task.
- **Strictness:** the workspace lints of the profile (`unsafe_code =
"forbid"`, Clippy pedantic, and the deny list) plus
  `missing_debug_implementations`. `clippy.toml` allows unwrap, expect,
  panic, and print in tests.
- **Node.js:** Node 26 and pnpm 12 run only Playwright and Prettier. They
  are not in the production image.

### Provisioning

Install mise and rustup. Then run in the repository root:

```bash
mise trust && mise run setup
```

On an Apple silicon Mac, install the Apple `container` tool 1.0.0 or later.
The database tasks start its service when it is stopped (§3). On Linux,
install Docker. No machine needs a PostgreSQL install: every local server
runs in a container (§3). `rust-toolchain.toml` owns the Rust version.
`SPOT_PRICE_PG_IMAGE` in `mise.toml` owns the PostgreSQL image. `mise.toml`
owns the other tools: Node, pnpm, sqlx-cli 0.9.1,
cargo-deny, cargo-nextest, cargo-shear, and Gitleaks.

---

## 2. Frameworks

| Concern             | Technology                                   | Role                                           |
| ------------------- | -------------------------------------------- | ---------------------------------------------- |
| HTTP                | Axum 0.8, tower-http 0.7                     | Routes, extraction, panic containment          |
| Concurrency         | Tokio 1 (multi-thread, 2 workers)            | Async I/O, jobs, signals, blocking pool        |
| Errors              | `Result`, enums, thiserror                   | Fixed-text error kinds per adapter             |
| Wire representation | serde, serde_json, a first-party JSON writer | JavaScript number format (docs/adr/0003)       |
| HTTP contract       | utoipa 6, utoipa-axum 0.3                    | OpenAPI 3.1 document of the API routes         |
| Time                | Jiff 1 (bundled tzdb), jiff-sqlx 1           | Instants, local days, DST                      |
| Schedule            | croner 5 (`std`, `jiff` features)            | Job schedules in UTC and Europe/Oslo           |
| Persistence         | PostgreSQL 19, SQLx 0.9                      | Checked query macros, migrations, transactions |
| Outbound HTTP       | reqwest 0.13 (rustls, gzip)                  | Nord Pool, Fingrid, OpenWeatherMap             |
| Passwords           | scrypt, unicode-normalization, subtle        | Better Auth-compatible hashes (docs/adr/0002)  |
| Logging             | tracing, tracing-subscriber                  | One JSON line per event with a field allowlist |
| Tests               | nextest, `#[sqlx::test]`, Playwright         | Unit, golden, integration, browser journeys    |
| Formatting and lint | rustfmt, Clippy, Prettier                    | Named checks through mise                      |

### 2.1 Public contract

- `/api/v1/*`, `/api/public/spot`, `/api/session*`, `/api/keys*`, and
  `/health` keep the TypeScript wire format byte for byte
  (docs/adr/0003). `crates/server/tests/golden/http/` holds 91 recorded cases
  of the TypeScript service; `golden_http.rs` replays them. The test lists
  each intentional difference and fails when one stops occurring. The
  `forecast-source` kind accepts a forecast body that equals the recorded
  body byte for byte after it removes the recorded `bands` and masks the
  `estimated*CentsKwh` values; each masked value must be a finite JSON
  number. The replay serves the forecast from a local stub of the forecast
  source (§9). Three recorded forecast bodies were unavailable or degraded
  because the TypeScript model had too little data. The Rust body is a
  normal forecast there. The `forecast-no-own-model` kind accepts it when it
  passes the `forecast-source` check against the recorded body with the
  fields of a normal forecast. The unavailable recording has no entries, so
  that case uses the recorded body of `forecast-success`, which has the same
  user, clock, and FI prices.
  The `tomorrow-available` kind sets a `"tomorrowAvailable":false` of a body
  to `true` when the recorded body has `true`, before the other body checks.
  The Rust service is true only when the store has every quarter of the next
  local day; the TypeScript service was true for any stored row of that day.
  The `tomorrow-unavailable` kind accepts a `/api/v1/price/tomorrow` body
  that is exactly the unpublished list where the recorded body is an
  available list with prices. The Rust route is available only for a
  complete next local day.
  The `settings-valid-from` kind removes the last field `validFrom` of a
  settings body before the other body checks, when the value is a
  `YYYY-MM-DD` date and the recorded body has no such field. The settings
  routes answer the terms of one contract terms version and its date (§5).
  The `settings-incl-vat` kind gives the money fields of a settings body
  the names of the recordings before the other body checks. A value that
  differs from the recorded value becomes the recorded value only when it
  is exactly that value with the VAT of the body added. The replay also
  gives the money fields of a recorded settings request the names of the
  Rust service. The Rust service reads and stores these prices with VAT
  (§5); the TypeScript service read them without VAT. The seed loader adds
  the VAT to each seeded price and fails when the service does not derive
  the seeded price again bit for bit, so the price bodies stay equal.
  The seed has the TypeScript schema. The replay loads it through
  temporary tables and gives each seeded `user_settings` row its first
  terms version, like migration 4.
- `GET /api/v1/me/settings/versions` and
  `DELETE /api/v1/me/settings/versions/{validFrom}` have no TypeScript
  recording. `contract_terms.rs` tests them.
- `contract/openapi.json` is the export of `spot-price export-openapi`. The
  `contract:check` task fails on drift. `contract.rs` compares it with the
  TypeScript document field by field. Its list `INTENTIONAL` holds the
  intentional differences: the descriptions of the forecast route and of its
  `generatedAt`, the contract terms versions (`validFrom`,
  the two version routes, and the descriptions of the changed routes), and
  the settings prices with VAT (the `InclVat` field names and the
  descriptions that say which prices have VAT). The
  golden kind `contract-document` accepts exactly that list in the recorded
  OpenAPI body.
- `/api/docs` serves the Scalar reference page of the TypeScript service. It
  loads Scalar from the jsDelivr CDN in the browser.
- A breaking change needs `/api/v2` (`VISION.md`). The owner decided one
  exception: the settings fields with `InclVat` in the name replaced the
  fields without it in v1 (docs/adr/0011).

### 2.2 Errors and failure containment

- API errors are `{"error": "..."}` with the texts of the TypeScript service,
  including the zod validation texts joined with `; `.
- An unexpected failure gives 500 `Internal Server Error` as `text/plain`,
  like the TypeScript service. `CatchPanicLayer` turns a handler panic into
  the same answer.
- A stored settings row that breaks the domain rules (an unsupported time
  zone, an hour outside 0–23) gives 500 and logs `invalid_settings` with the
  user id only. A settings row without a contract terms version gives 500
  and logs `contract_terms_missing`.
- Adapters map every failure to a fixed kind. Transport error text never
  leaves the adapter, because it can contain a URL with a key.
- Upstream data: an invalid Nord Pool entry is left out; an invalid row of
  the forecast source file rejects the whole file; an invalid Fingrid
  record degrades the whole response; the OpenWeatherMap hourly and daily
  blocks degrade separately (§9).

### 2.3 Outbound sources

One shared reqwest client: `User-Agent: spot-price/<version>`, redirects off,
connect timeout 10 s, a 30 s deadline per attempt that covers the body, and a
16 MiB body limit. Transport errors use `without_url`.

- **Nord Pool:** `GET dataportal-api.nordpoolgroup.com/api/DayAheadPrices`
  for all 21 areas in one call; 3 attempts, 7 s apart.
- **Forecast source:** `GET raw.githubusercontent.com`, path
  `/vividfog/nordpool-predict-fi/main/deploy/prediction.json`; the public FI
  forecast file of nordpool-predict-fi (MIT, docs/adr/0012). No key, one
  attempt, no retry. The body is a JSON array of
  `[epoch millisecond, c/kWh with VAT 25.5 %]` rows, one for each UTC hour.
  An empty array, a value that is not a number, a price that is not finite,
  or a time that is not a full hour makes the file malformed.
- **Fingrid:** `GET data.fingrid.fi/api/data`, header `x-api-key`; no
  retry, never throws. Each run sends two requests, 2 s apart, because
  Fingrid allows one request every 2 s per key. The first request gets
  datasets 245, 75, 165, 124 for the own forecast model, which the API no
  longer serves (docs/adr/0012). The second request
  gets datasets 166 (consumption forecast, 72 h) and 248 (solar forecast,
  72 h) for `[issued_at − 6 h, now + 73 h)`. A failure of one request does
  not affect the other request. Fingrid answers 401 to a missing or
  invalid key (checked 2026-11-17). The adapter logs a 401 with the code
  `fingrid_key_rejected` and a 403 with the code `fingrid_request_blocked`:
  a 403 is a blocked request, not a rejected key. The 403 line has the
  field `www_authenticate`: true when the response had a
  `WWW-Authenticate` header, which the Fingrid API management sends. Both
  are a degraded fetch without a retry.
- **OpenWeatherMap:** One Call 3.0 for two fixed FI points; the key is in the
  query, so errors never include the URL.

### 2.4 Sign-in and sessions

docs/adr/0002 records the design. In short: Better Auth scrypt hashes in
`account.password`; sign-up writes Better Auth rows in one transaction;
sessions in `app_sessions` (SHA-256 of a 32-byte random token, 7-day expiry,
renewed after one day, no IP or user agent); cookie `spot_session`
(`__Host-spot_session` with `Secure` on HTTPS), `HttpOnly`, `SameSite=Lax`;
a foreign `Origin` on a state-changing session route gives 403. scrypt runs
on the blocking pool behind a semaphore of two.

---

## 3. Build & verify commands

| Variable      | Command           |
| ------------- | ----------------- |
| `$FORMAT_CMD` | `mise run format` |
| `$LINT_CMD`   | `mise run lint`   |
| `$BUILD_CMD`  | `mise run build`  |
| `$TEST_CMD`   | `mise run test`   |
| `$VERIFY_CMD` | `mise run verify` |

- **format:** `cargo fmt --all` and Prettier. `format-check` runs both in
  check mode.
- **lint:** `cargo clippy --workspace --all-targets --locked -- -D warnings`
  with `SQLX_OFFLINE=true`, and `tsc` on the e2e TypeScript (`e2e/tsconfig.json`).
- **build:** `cargo build --release --locked --package spot-price-server`
  with `SQLX_OFFLINE=true`.
- **test:** runs `scripts/db-lock-test.sh` (the lock test of
  `scripts/db.sh`; a temporary directory only, no container). Then it starts
  a new test server and runs `cargo nextest run --workspace --locked` and
  `cargo test --doc --workspace --locked`.
- **e2e:** the Playwright journeys in `e2e/` against a copy of the release
  binary, on a new test server.
- **verify:** format-check, lint, `sqlx:check`, `contract:check`,
  `scan:secrets`, `scan:deps`, build, test, and e2e, in this order. It stops
  at the first failed step. The Playwright journeys are part of `verify`.
  All steps of one `verify` run share one test server.
- **Fast check:** `mise run light`, for development (`DOCTRINE.md` →
  Checks). It runs format-check, lint, a syntax check of `scripts/*.sh`,
  `scripts/db-lock-test.sh`, `scripts/db-service-test.sh` (the service check
  of `scripts/db.sh` against a stub `container` program), and the nextest
  tests that need no database and end fast: the unit tests of the three
  crates and the domain tests. It leaves out the `integration` test binary
  of `spot-price-server` (it needs a database), the test binaries in
  `crates/tools/tests/` (`db` needs a database; the others run backtests
  for minutes), the doc tests, `sqlx:check`, `contract:check`, the scans,
  the release build, and e2e. It needs no network, no container, and no
  database. It does not replace `verify`.
- **Tests that CI does not run:** there is no CI. Every required test runs
  locally. `mise run verify` holds all of them except
  the syntax check of the scripts; only `mise run light` runs it. A change to `scripts/` needs
  `mise run light` and one database task outside the sandbox, for example
  `mise run sqlx:check`. A change to a query, a migration, a store, an HTTP route,
  the forecast, or the offline tools also needs `mise run test` before
  the full check, because `light` leaves out the database tests and the tools tests.
- **Local services:** the database tasks (`dev`, `test`, `e2e`, `sqlx:*`,
  `verify`, `db:*`, and `setup`) need a container tool and a PostgreSQL
  server in a container. They use Apple `container` when it is installed,
  else Docker. An installed tool that does not work is a failure; the task
  does not change to the other one. A Docker that does not run is a failure.
  Each task starts a stopped service of Apple `container` itself with `container system start --enable-kernel-install`,
  without a question, and leaves it running. Each task then starts its
  server, waits until PostgreSQL answers, and removes what "Local PostgreSQL"
  below states. Each worktree and each test run has its own server. An agent
  sandbox blocks the service; the task then fails with "an agent sandbox
  blocks the Apple container service" and starts nothing. Run the task
  outside the sandbox ("Agent sandbox" below).
- **dev:** starts the dev server of the worktree, migrates it, and runs the
  service with `.env.local`. At exit it stops the dev server.
- **Other tasks:** `sqlx:prepare` (regenerate `.sqlx` after a query or
  migration change) and `setup`. The `db:` tasks are optional tools:
  `db:start` / `db:stop` (keep the dev server running / stop it), `db:info`,
  `db:psql`, `db:dump`, `db:restore`, `db:clone`, `db:reset` (dev data), and
  `db:gc` (the clean-up now, and the kept test servers of the worktree).
- **Dependency freshness check** (`DOCTRINE.md` → Dependencies, read-only): run
  `cargo update --dry-run --verbose`, `pnpm outdated --recursive`, and
  `mise outdated --bump`. Each crate pin in `Cargo.toml` is exact, so also
  compare each direct crate with its latest stable release on crates.io.
  Read the PostgreSQL major version of production with
  `neon projects get crimson-cell-39172746` (field `pg_version`). Neon
  applies the minor updates. Compare that major version with the latest
  PostgreSQL major version and with the major versions that Neon supports
  (the Neon version policy page). A newer major version is a data move to
  a new Neon project (§5, §15 Maintenance).
  Compare `rust-toolchain.toml` with the latest stable Rust release. Compare
  `SPOT_PRICE_PG_IMAGE` with the latest `postgres` tag on Docker Hub of the
  production major version, and with the latest major version.
  Compare
  each infrastructure version in §15 with its latest stable release. Record
  the release date of each candidate version (§15, Dependencies). The checks
  need network access to crates.io, npm, GitHub, and the mise version
  service. A sandbox that blocks them gives no result; that is a gap, not a
  pass.

**Local PostgreSQL.** `scripts/db.sh` runs every local server in a container
of `SPOT_PRICE_PG_IMAGE`: Apple `container` on the Mac, Docker on Linux. The tasks start and remove the servers
themselves, so a developer or an agent runs only `dev`, `test`, `e2e`,
`sqlx:*`, or `verify`. Agents and people never start, stop, or remove the
containers or volumes by hand.

`scripts/db.sh`, `scripts/db-lock-test.sh`, and `scripts/db-service-test.sh`
are the same files in caltodo, mastofeed, and spot-price; keep them
byte-identical. `scripts/db-project.sh` holds the settings and the
commands of this project: the names, the port range, the service address of
`dev`, and `e2e`.

- **Dev server:** one per worktree, `spot-price-dev-<id>`, with the database
  `spot_price` in the volume `spot-price-dev-<id>-pg<major>`. `<id>` is a hash
  of the physical checkout path. The server uses the durable PostgreSQL
  defaults. A command that needs it (`dev`, `db:psql`, `db:dump`,
  `db:restore`, `db:clone`, `db:reset`) starts it, and the last such command
  of the worktree stops it at exit. `db:start` keeps it running until
  `db:stop`. The data stays in the volume. A stop removes the container, because a stopped container keeps a copy of the image (about 750 MB). The data stays in the volume, and the next start creates the container again on a new port. The clean-up also removes stopped dev containers, for example of an earlier version of the script.
  `db:clone` dumps the source worktree through the same rules: it starts the
  source server when needed and stops it again. A volume of another major version
  stays, and the new major version gets a new volume; move data with
  `db:dump` and `db:restore`. A volume without the `-pg<major>` suffix comes
  from the first version of the script and holds major version 18. `dev`
  sets `DATABASE_URL`, `PORT`, and `BETTER_AUTH_URL`; the service port is
  kept per worktree in `.tmp/db/app-port`. A `PORT` and `BETTER_AUTH_URL` of
  `.env.local` win. A `DATABASE_URL` of `.env.local` never selects the
  database; `SPOT_PRICE_DATABASE_URL` does.
- **Dev data:** `db:restore`, `db:clone`, and `db:reset` replace the dev
  database. They first write a non-empty database to `.tmp/db/backups/`. The
  next `dev` migrates the result.
- **Test server:** one per independent run of `test`, `e2e`, `sqlx:check`,
  `sqlx:prepare`, or `verify`, `spot-price-test-<id>-<random>`. It starts
  empty, is migrated, keeps its data in tmpfs, and runs with `fsync`,
  `synchronous_commit`, and `full_page_writes` off. These settings never
  reach a dev server. The test tasks set `DATABASE_URL` to that server and
  unset the `PG*` variables, so a `DATABASE_URL` of the shell or `.env.local`
  cannot reach a test. `#[sqlx::test]` creates and drops one database per
  test. A nested task reuses the server of the enclosing run only when that
  run passes `--share` (`verify` does) and the server still runs.
- **Ports and access:** a random host port in 40000–48999 on `127.0.0.1`
  only. caltodo uses 20000–29999 and mastofeed 30000–39999; all stay below
  the macOS ephemeral range. A port in use makes `container run` fail, and
  the script retries with another port. Each server has a random password
  (dev: `.tmp/db/dev-password`), because other containers of the Mac can
  reach the container network. No TLS on local servers.
- **Other checkouts:** `SPOT_PRICE_DB_ROOT=<checkout>` makes a `db:*` task
  act on the dev server of that checkout. A task that mise finds in the
  `mise.toml` of an outer checkout stops instead of using the servers of
  that checkout.
- **Limits:** 2 CPUs and 1 GiB per server (`SPOT_PRICE_DB_CPUS`,
  `SPOT_PRICE_DB_MEMORY`). At most 4 test servers run at the same time over
  all worktrees of this repository (`SPOT_PRICE_DB_MAX_TEST`); a run waits
  for a free slot, at most 2 hours. The locks wait at most 2 hours too.
  A lock or a slot is a directory with an owner file. A process removes a
  stale one only under a kernel lock (`flock`) on its `.guard` file, after a
  second check. Two processes never hold one lock when every worktree runs
  this version of `scripts/db.sh`. An owner counts as gone only when `ps` and
  `kill -0` both find no process with its PID, or `ps` finds another start
  time. An error of `ps` keeps the lock, the slot, and the test server of the
  owner.
- **Clean-up:** a run removes its own test server on exit, also on Ctrl-C and
  on a SIGTERM to the script: the command runs in its own process group, and
  the clean-up stops it first. Every command that starts a server, and
  `db:gc`, first removes:
  - the stopped dev containers that no command is creating (under the dev lock of their worktree; their volumes stay);
  - the test servers of this repository whose owner process is gone; a kept
    test server stays;
  - the dev server and the dev volume of a worktree whose directory is gone,
    when git no longer lists the worktree and the parent directory still
    exists. This deletes the dev data of that worktree. Move a worktree only
    with its data: `db:dump` before, `db:restore` after.
- **Keep a failed run:** `SPOT_PRICE_DB_KEEP=failed` (or `always`) keeps the
  server of a failed run and writes its log to `.tmp/db/logs`; `db:gc`
  removes it.
- **E2E files:** each run uses `.tmp/e2e/<test server>/` for the binary copy
  and the Playwright output, and a free service port. A failed run keeps the
  directory. The release build and the copy hold a worktree lock. A manual
  `mise run build` does not take the lock, so do not run it beside `e2e` in
  the same worktree.
- **SQLx metadata:** `sqlx:prepare` and `sqlx:check` hold a worktree lock,
  because prepare rewrites `.sqlx` and both use the SQLx work files in
  `target/`.
- **Agent sandbox:** `.claude/settings.json` lists these tasks in
  `sandbox.excludedCommands`, because the `container` tool needs XPC. The
  list also holds `light`: `scripts/db-lock-test.sh` needs `ps`, and the
  sandbox blocks `ps`. The
  entries match only a plain call such as `mise run verify`. A call with
  `cd`, a pipe, or a redirect stays in the sandbox and fails.

**Local database measurements** (2026-11-15, Apple silicon Mac, container
1.0.0, image `postgres:18.7`; other agents loaded the Mac):

| Step                                                      | Result                                                                     |
| --------------------------------------------------------- | -------------------------------------------------------------------------- |
| Image pull, `--platform linux/arm64`                      | About 8 s. A pull without `--platform` unpacks every platform: about 6 min |
| Test server: start, migrate, and remove (`-- true`)       | 2.3–5.9 s. The former local `initdb` server took 0.9–1.1 s                 |
| Dev server: first start / restart / start after `kill`    | 12 s / 4–6 s / 4 s                                                         |
| `cargo nextest -p spot-price-server` (203 database tests) | 24–29 s in a container, 24–31 s on the former local server                 |
| `mise run verify`                                         | 671 s, load average above 100                                              |
| Memory                                                    | Test server about 525 MiB of 1 GiB during `test`; idle dev server 233 MiB  |

The readiness check sends a PostgreSQL SSLRequest to the published port; an
open TCP port is not enough. When the Mac changes the bridge of the container
network, the published port of an older container accepts connections but
never answers. `db:start` and `dev` then create the dev container again; the data
stays in the volume.

The container adds a few seconds of start-up per run. The database work
itself has the same speed. Limitations: a sandbox that blocks XPC stops the
database tasks; the first start of a worktree creates its volume.

**No `.env` file.** The SQLx query macros parse every `.env` file in the
crate directory and its parent directories at compile time. Keep local
settings in `.env.local`. sqlx-cli runs with `--no-dotenv`.

**Sandboxes.** The `container` tool talks to its system service over XPC,
and the tests bind `127.0.0.1` ports. A sandbox that blocks either makes the
database tasks fail. For the service, the failure is "an agent sandbox
blocks the Apple container service"; run the task outside the sandbox. That
failure is a missing environment, not a pass.

---

## 4. Performance budgets

| Budget     | Adopted value and conditions                                                                 |
| ---------- | -------------------------------------------------------------------------------------------- |
| Cold start | Ready within 2 s, excluding migrations                                                       |
| Memory     | Container limit 375 MB (Railway setting). scrypt uses at most 64 MiB (two hashes at 32 MiB). |

Targets. Measure one when the request, `VISION.md`, or a §14 check names it.
Do not raise a budget to fit a result.

API requests have no latency budget. The owner decided this on 2026-11-16
(#188): the only callers are the owner's home automations, which poll a
few times an hour. The database on Neon adds latency (§5). The first
request after a compute suspend waits for the compute start and a new TLS
connection.

---

## 5. Persistence shape

- **Storage:** PostgreSQL 19 in the Neon project `spot-price` (project
  id `crimson-cell-39172746`, region `aws-eu-central-1`, branch `main`,
  database `neondb`, role `neondb_owner`), on the Neon Free plan (owner
  decision 2026-11-16, docs/adr/0009). A Neon project has one PostgreSQL
  major version, so a major upgrade moves the data to a new project (Data
  move below). The compute autoscales from 0.25 to 2 CU and suspends
  after 5 minutes without queries (the Neon default). The service stays on Railway. Until
  2026-11-16 the database was the Railway service `Postgres spot-price`.
  The owner removed that service and its volume on 2026-11-17 (§15). The
  schema is the schema of the TypeScript migrations
  `001`–`007` plus `app_sessions` and `contract_terms`, without the objects
  that migrations 3 and 5 drop. The schema `public`
  also holds the extension `pg_stat_statements`; the copy brought it from
  the Railway database.
- **Migrations:** numbered SQLx files in `migrations/`. `0001_baseline.sql`
  is idempotent and changes nothing on the production schema; the old ledger
  `_migrations` stays. `0002_app_sessions.sql` adds the session table.
  `0003_drop_redundant_indexes.sql` drops three indexes that duplicate other
  indexes, with a `lock_timeout` of 5 s. `0004_contract_terms.sql` adds
  `contract_terms` and copies each `user_settings` row as the terms version
  of `1970-01-01`, with a `lock_timeout` of 5 s. It fails when a
  `user_settings` row has a night hour outside 0–23 (§15).
  `0005_drop_unused_columns_and_tables.sql` drops the Better Auth tables
  `"session"` and `"verification"` and the seven term columns of
  `user_settings`, with a `lock_timeout` of 5 s. It deletes their data and
  cannot be undone (owner approval 2026-11-17). After migration 5, the
  production catalog differs from `fixtures/schema-snapshot.txt` by the
  three dropped indexes, by the objects of `"session"` and
  `"verification"`, by the seven term columns of `user_settings`, and by
  the objects of `app_sessions`, of `contract_terms`, and of the extension
  `pg_stat_statements`. The migration runs as a separate step before the
  server starts (§15).
  `serve` refuses to start on an unmigrated database. New migrations MUST
  stay compatible with the running release.
- **Queries:** SQLx `query!` macros with committed `.sqlx` metadata. The
  offline tools use runtime queries with bound parameters.
- **Connection:** `DATABASE_URL` uses the direct Neon endpoint with
  `sslmode=verify-full`, over the public internet from `europe-west4` to
  `aws-eu-central-1`. Do not use the Neon pooler endpoint (host name with
  `-pooler`): the pooler runs PgBouncer in transaction mode, the SQLx
  migrator holds a session advisory lock, and the pool sends
  `statement_timeout` as a startup parameter. Pool of 10 connections,
  acquire timeout 10 s, `statement_timeout` 30 s, `min_connections` 0.
  SQLx logs a warning for a statement that takes 5 s or longer
  (`SLOW_STATEMENT_THRESHOLD`; the SQLx default is 1 s). The value is
  provisional: above the usual latency to Neon, below `statement_timeout`.
  The other pool options are the SQLx defaults: `idle_timeout` 10 min,
  `max_lifetime` 30 min, and a ping before each acquire. An unused
  connection closes 10–20 min after its last use.
- **Compute time:** an idle connection does not keep the Neon compute
  active. The compute suspends after 5 minutes without queries and closes
  the connections. SQLx replaces a closed connection at the next acquire.
  The rehearsal of 2026-11-16 showed the suspend with `serve` running. The
  database work comes at HH:00 (the jobs and Home Assistant), at HH:05 (the
  latest FI price for the forecast window, §9), at HH:30 (Home Assistant),
  and every 10 minutes in the price burst of 12:00–13:59 Europe/Oslo. The
  estimate is about 58 CU-hours a month at 0.25 CU: 43 without the HH:05
  query, which keeps the compute active about 5 minutes longer each hour. A `min_connections` above 0, a new periodic
  query, or an uptime check of `/health` keeps the compute active longer
  (0.25 CU for 730 hours is about 182 CU-hours) and needs a new estimate.
- **Neon Free plan limits** (read 2026-11-16): 100 CU-hours a month, 1 GB
  of storage, and a history window of 6 hours with up to 1 GB of changes.
  The compute suspends after 5 minutes without queries; the Free plan
  cannot disable this. When the project uses all CU-hours of a month, Neon
  suspends the compute until the next month, and every database request
  fails. At the storage limit, writes fail and reads continue: the price
  job then stores no new prices. Neon does not upgrade the plan
  automatically.
- **TLS:** SQLx with rustls (`tls-rustls-aws-lc-rs`) and
  `sslmode=verify-full`. SQLx checks the Neon certificate against its
  bundled roots and checks the host name. Neon rejects a connection
  without TLS. A libpq client (`psql`, `pg_dump`, `pg_restore`) needs
  `sslmode=verify-full&sslrootcert=system`. `migrate` logs a TLS failure
  as `migrate_tls`.
- **Data move** (the move to Neon on 2026-11-16, a PostgreSQL major
  upgrade, or a move to another database host): the owner decides it.
  Issue #188 records the full procedure and its evidence. In short:
  1. Pass the connection strings through `railway run` and
     `neon connection-string`, never through a file, a log, or a chat. Use
     the client of the newer major version, for example
     `mise x conda:postgresql@19.0 -- pg_dump`. The conda client of mise
     reads the CA store of macOS, so `sslrootcert=system` works. Pipe
     `pg_dump -Fc` into `pg_restore`, so no dump file is written.
  2. Rehearse first. Copy with `pg_dump -Fc -O -x --lock-wait-timeout=20s`
     and `pg_restore -O -x --single-transaction` into the new database.
     Compare the checksum of every table on both sides. The
     rehearsal of 2026-11-16 took about 8 minutes.
  3. Do the move in one hour, from HH:06 to HH:55. The HH:00 jobs then
     finish before the copy, and the next HH:00 jobs run after the switch,
     so no vintage or weather row is lost. A price row that reaches the
     source after the copy is not lost: the new deployment fetches the
     prices again at start. The move of 2026-11-16 ran from 11:17 to
     11:28 UTC.
  4. Copy again with `--clean --if-exists`, compare the checksums, and
     delete any dump file. It holds the account and the API key.
  5. Change `DATABASE_URL`. When the previous deployment is `REMOVED`, read
     the source checksums again. Only `api_keys.last_used_at` can differ.
     Another difference is a lost write: stop, and let the owner decide.
     Never run a second `--clean` copy over a target that the service uses.
- **`prices`:** upsert by `(delivery_start, area)`. Kept; no pruning.
- **`fingrid_actuals`:** upsert-latest by `(dataset_id, start_time)` with a
  change guard: `DO UPDATE … WHERE (end_time, value) IS DISTINCT FROM
(EXCLUDED.end_time, EXCLUDED.value)`. `fetched_at` means last changed, not
  last seen. Pruned beyond `RETENTION_DAYS` (730).
- **`fingrid_forecasts`:** datasets 245, 165, 166, and 248. Append-only per
  issuance (`ON CONFLICT DO NOTHING`). `issued_at` is the fetch time cut to
  the UTC hour, not the Fingrid publication time; each row is the newest
  Fingrid version at the fetch. An issuance stores only targets with
  `start_time >= issued_at − VINTAGE_BACKFILL_HOURS` (6 h). Pruned by
  `issued_at` beyond `VINTAGE_RETENTION_DAYS` (730), for every dataset,
  after a successful first Fingrid request (§2.3). The served forecast reads
  none of them. The own forecast model reads 245 and 165; 166 and 248 are
  archived for offline evaluation. At 730
  days the table holds about 3.0–4.3 GB. The database grows about 5 MB a
  day and passes the 1 GB of the Neon Free plan near March 2027. The owner
  keeps this retention and changes to a paid Neon plan before the database
  reaches 850 MB (owner decision 2026-11-16, #168, docs/adr/0009). **Live
  read shape (do not change):** the latest-per-target read is a LATERAL
  skip-scan on `idx_fingrid_forecasts_target_issued`, not `DISTINCT ON`;
  `DISTINCT ON` sorts every in-range issuance to disk and makes the
  read take seconds. No request or job runs this read since docs/adr/0012.
- **`weather_forecasts`, `weather_daily_forecasts`:** append-only per
  issuance; never collapse to the latest issuance. `target_date` is the UTC
  calendar date of `dt`. Pruned beyond `WEATHER_RETENTION_DAYS` (400). The
  weather-feature work gets its first honest look on 2026-12-13. That date
  is not a kill checkpoint, and the date alone closes nothing. If the work
  is closed later, the daily table is dropped in the same PR.
- **Accounts:** `"user"`, `"account"`, `usernames`, `user_settings`,
  `contract_terms`, `api_keys` (plaintext keys, `VISION.md`), and
  `app_sessions`.
- **`user_settings`, `contract_terms`:** `user_settings` holds the time
  zone and the area of a user, one current value each. `contract_terms`
  holds the versions of the contract terms: margin, day and night transfer,
  tax, VAT, and the night hours. The primary key is `(user_id, valid_from)`.
  `valid_from` is a local calendar date (`DATE`) in the time zone of the
  user, not an instant. An interval uses the latest version with a
  `valid_from` on or before the local date of the interval start. An
  interval before the first version uses the first version. Sign-up and the
  first session read create the settings row and the version of
  `1970-01-01` in one statement. A user has 1 to 100 versions. A save or a
  delete locks the settings row first. A save writes the time zone, the
  area, and the version in one transaction. Migration 5 dropped the term
  columns that `user_settings` had in the TypeScript schema.
  The margin, the transfer prices, and the tax of a version include VAT at
  the VAT percent of that version, as an invoice shows them. The column
  names do not say so. The settings routes read and write these values
  unchanged, in fields with `InclVat` in the name. The price calculation
  uses prices without VAT: `ContractTerms::settings` derives each one as
  `price × 100 / (100 + VAT)`. A version without a finite derived price
  gives 500 `invalid_settings`. The VAT percent adds VAT to the spot price
  only. The TypeScript service stored prices without VAT in the same
  columns (owner decision 2026-11-18, docs/adr/0011).
- **Recovery:** the Neon history window of 6 hours gives a point-in-time
  restore of the branch in the Neon Console. Older data has no restore
  path. The owner accepts the data-loss risk (2026-10-19). After a loss,
  the jobs fetch the public price and grid actuals again within upstream
  limits. The Fingrid forecast vintages and the weather forecasts are lost.
  The account, the contract settings, and the API key are lost; the owner
  creates them again, and the home automations need the new key.

---

## 6. Approved dependencies

Exact versions are pinned in `Cargo.toml`. The lead approved the set on
2026-10-14 in the Rust port PR.

| Dependency                   | Version            | Why it earns its place                                                                                       |
| ---------------------------- | ------------------ | ------------------------------------------------------------------------------------------------------------ |
| axum                         | 0.8.9              | HTTP routing and extraction                                                                                  |
| tokio                        | 1.55.1             | Async runtime, timers, signals, blocking pool                                                                |
| tower-http                   | 0.7.1              | `CatchPanicLayer`, header layers. reqwest 0.13.5 still brings 0.6.11: two copies until reqwest moves to 0.7. |
| tower (dev)                  | 0.5.3              | `ServiceExt::oneshot` in router tests                                                                        |
| serde / serde_json           | 1.0.230 / 1.0.157  | Wire types. `float_roundtrip` parses numbers like JavaScript.                                                |
| thiserror                    | 2.0.27             | Error enums with fixed text                                                                                  |
| jiff / jiff-sqlx             | 1.1.1 / 1.0.0      | Time values with the bundled tzdb, and their SQLx encoding                                                   |
| croner                       | 5.1.2              | Cron schedules with Jiff types                                                                               |
| sqlx                         | 0.9.1              | PostgreSQL, checked macros, migrations, `#[sqlx::test]`, TLS (rustls, aws-lc-rs)                             |
| log                          | 0.4.35             | The level type of the SQLx statement log settings; already in the graph                                      |
| reqwest                      | 0.13.5             | Upstream requests; rustls, gzip                                                                              |
| futures-util                 | 0.3.34             | `catch_unwind` for jobs; already in the graph                                                                |
| tracing / tracing-subscriber | 0.1.45 / 0.3.24    | Structured logs; the formatter is first-party (§8)                                                           |
| utoipa / utoipa-axum         | 6.0.0 / 0.3.0      | OpenAPI 3.1 document of the routes                                                                           |
| scrypt                       | 0.12.0             | Better Auth password hashes (N=16384, r=16, p=1, 64 bytes)                                                   |
| unicode-normalization        | 0.1.26             | NFKC of a password, like `String.prototype.normalize`                                                        |
| subtle                       | 2.6.1              | Constant-time comparison of a password hash                                                                  |
| sha2                         | 0.11.3             | SHA-256 of a stored session token                                                                            |
| getrandom                    | 0.4.4              | Random tokens, API keys, ids, and salts                                                                      |
| @playwright/test (dev, Node) | see `package.json` | Browser journeys                                                                                             |
| prettier (dev, Node)         | see `package.json` | Format check of Markdown, JSON, YAML, and e2e TypeScript                                                     |

The dev profile builds scrypt, salsa20, pbkdf2, and sha2 with `opt-level =
3`, because an unoptimized scrypt takes seconds per hash in tests.

---

## 7. Stack-specific reject-list additions

The profile list applies. In addition:

- A change of a v1 response, status, header, or error text without a matching
  golden change, an `INTENTIONAL` entry in `golden_http.rs`, and an owner
  decision. A breaking change needs `/api/v2`, or an owner decision in an
  ADR that it does not.
- A change of the password hash format or of the `"user"` and `"account"`
  row shapes that stops an existing account from signing in
  (docs/adr/0002).
- `DISTINCT ON` in the live latest-vintage read (§5).
- A log field outside `ALLOWED_FIELDS`, added only to see a value.
- Local-time arithmetic below the response boundary; time zone conversion
  outside Jiff.
- An external call without a deadline and a degraded result. An upstream
  failure must never block the price request path.
- A test task that reaches a database other than its own test server, or a
  test that calls a live upstream.

### Code comments

A comment earns its place by stating a **constraint a reader would otherwise
break** — units, ownership, failure behaviour, what a caller must not do. It
does not describe the code. Default to none. A comment runs to at most 5
lines; past that, move the content to the issue, the PR, or this file, and
leave a pointer. Never write history, rationale, rejected alternatives, issue
or PR numbers, line numbers, or counts of things elsewhere. Write for a
reader who has only the source file. Keep an existing comment unless the
change makes it wrong.

---

## 8. Logging & privacy

- `observability.rs` writes one JSON object per line to standard output
  (`LOG_FORMAT=json`, the default) or readable text (`LOG_FORMAT=text`).
  Railway keeps the log.
- Only the fields in `ALLOWED_FIELDS` keep their values. Other fields are
  dropped, and only their names appear in `dropped_fields`.
- One line per request: method, matched route pattern (or `unmatched`),
  status, and time. The raw path, the query string, headers, bodies, keys,
  and IP addresses are never logged.
- A user id is logged only for the `invalid_settings` diagnosis (§2.2).
- `www_authenticate` is a boolean of a refused Fingrid response (§2.3). The
  value of a response header is never logged.
- The SQLx slow statement warning keeps only `elapsed_secs`, the duration
  in seconds. Its fields with statement text (`summary`, `db.statement`)
  are never allowed.
- The panic hook logs only the source location.
- `Config` debug output redacts `DATABASE_URL` and the upstream keys. A
  configuration error names the setting, never the value.
- No crash reporter, analytics, or telemetry exporter.

---

## 9. Background & lifecycle

`lifecycle::serve` owns the scheduler task. Each job run has a deadline and
`catch_unwind`; a failure or a panic of one job never affects another job
or the request path. Runs of one job never overlap. All jobs run once at
start. These are the only allowed background tasks; a new one needs an
entry here.

| Job               | Schedule                                                                          | Work                                                                                                                                                                                           |
| ----------------- | --------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Day-ahead prices  | `0 */2 * * *` UTC, plus `*/10 12-13 * * *` Europe/Oslo until tomorrow is complete | Nord Pool for today and tomorrow (UTC dates); skip a date when every area has at least `MIN_ENTRIES_PER_AREA` (23) rows. After a run that stored prices, refresh the forecast. Deadline 300 s. |
| Fingrid grid data | `0 * * * *` UTC, only with `FINGRID_API_KEY`                                      | Actuals (75, 124) upsert and prune; forecast vintages (245, 165) append and prune (§5). Then archive vintages of 166 and 248 (§2.3). Deadline 120 s.                                           |
| OpenWeatherMap    | `0 * * * *` UTC, only with `OPENWEATHERMAP_API_KEY`                               | Hourly and daily blocks for two FI points, stored separately; no pruning when every point failed. About 48 calls per day. Deadline 120 s.                                                      |
| Forecast source   | `5 * * * *` UTC, and after the price runs above                                   | Read the start of the latest stored FI price, fetch the forecast file (§2.3), and keep both in `ForecastCache`, in memory only. No database write. Deadline 60 s.                              |

- **Served forecast:** `GET /api/v1/price/forecast` answers only from
  `ForecastCache`; the handler never calls the upstream. The domain removes
  the VAT (÷ 1.255), holds each hour over its four quarters, and keeps the
  forecast window: `FORECAST_DAYS` (3) days after the last stored FI price,
  or from the request instant when no FI price is stored.
  The contract terms and the time zone of the user apply per request.
  Refreshes are serialised. A failed fetch or a malformed file drops the
  previous file and logs a warning with the code `forecast_source_fetch`;
  the forecast is unavailable until the next good fetch. A failed database
  read skips the fetch and keeps the previous state.
- **Staleness of the forecast file:** its first row is midnight in
  Europe/Helsinki on the day before the file was made. The file is valid on
  the day it was made and on the next day: the first row must be at or after
  Helsinki midnight of today − 2 calendar days. The handler checks this with
  the request clock.
- **Unavailable forecast:** without a file, with a stale file, or when the
  file misses an hour of the window, the answer is 200 with
  `available: false` and the reason `Forecast source unavailable`. There is
  no fallback to another model. A refresh logs a warning with the code
  `forecast_source_stale` or `forecast_source_uncovered`.
- **`generatedAt` of a forecast:** the instant of the fetch of the served
  file, not the request instant. A response with `available: false` has the
  request instant.
- **Own forecast model:** `crates/domain/src/forecast/` and `crates/tools`
  still hold it, and the Fingrid and weather jobs still store their data.
  Only the offline tools run it. A later PR removes them (docs/adr/0012).

- **Shutdown:** SIGTERM or SIGINT stops accepting connections and signals the
  jobs. Active requests get 10 s; jobs get 5 s, then they are aborted; the
  pool gets 5 s; the runtime gets 5 s for blocking tasks.
- **Durable work:** none. A restart loses nothing; the next run fetches
  again.
- **Forbidden:** long-polling connections, idle computation, and any task
  that keeps data that `VISION.md` forbids.

---

## 10. Time & timezones

- **Instant:** `jiff::Timestamp`; PostgreSQL `timestamptz`; on the wire
  `YYYY-MM-DDTHH:MM:SS.sssZ`.
- **Calendar value:** a delivery day is a local date in the user's IANA zone
  (`user_settings.timezone`, one of the 13 supported zones). `time.rs` turns
  it into a UTC range with `ZonedDateTime::start_of_day`, so 23-hour and 25-hour days
  are correct. The night window is a recurring local hour range, evaluated
  per instant.
- **Duration:** a number with the unit in its name (`duration_minutes`,
  `RETENTION_DAYS`). Never assume 24 hours per local day.
- **Conversion:** only through Jiff with the bundled time zone database. The
  database updates with the jiff crate version.
- **Tests:** pass fixed time (`FixedClock`, explicit `now`). Golden files
  cover every supported zone on every day of 2026 and around the 2025 DST
  changes. Results do not depend on the host time zone.

---

## 11. Design guidelines & UX thresholds

The web UI is a setup surface only (`VISION.md`). It is the page of the
TypeScript service, except the chart drawing, the contract terms
versions, and the dashboard layout. The settings form has a valid-from
date. The margin, the transfer prices, and the tax of the form are prices
with VAT, as an invoice shows them. The page sends and shows these numbers
unchanged; it does no price calculation. The dashboard has three full-width cards in this order: settings,
chart, and a table of the versions with edit and delete. It must be usable
without a pointer.

- **Design authority:** WCAG 2.2 AA and native HTML semantics.
- **Thresholds:** pointer target size ≥ 24×24 CSS px (WCAG 2.5.8); text
  contrast ≥ 4.5:1 and ≥ 3:1 for large text (WCAG 1.4.3); a visible focus
  indicator on every interactive element (WCAG 2.4.7).
- **Input paths:** full keyboard operation; focus order follows DOM order.
- **Browser evidence:** the Playwright journeys in `e2e/` (Chromium) run
  against the Rust binary with seeded data and no live upstream calls.
- **Copy:** terse and technical, as in `VISION.md → Audience & Voice`.

---

## 12. Best practices source

- [Axum 0.8](https://docs.rs/axum/0.8.9/), [tower-http 0.7](https://docs.rs/tower-http/0.7.1/), [Tokio shutdown](https://tokio.rs/tokio/topics/shutdown)
- [SQLx 0.9](https://docs.rs/sqlx/0.9.1/), [jiff-sqlx](https://docs.rs/jiff-sqlx/1.0.0/), [PostgreSQL 19](https://www.postgresql.org/docs/19/)
- [Jiff](https://docs.rs/jiff/1.1.1/), [croner 5](https://docs.rs/croner/5.1.2/), [reqwest 0.13](https://docs.rs/reqwest/0.13.5/), [utoipa](https://docs.rs/utoipa/6.0.0/)
- [scrypt](https://docs.rs/scrypt/0.12.0/), [ECMAScript Number::toString](https://tc39.es/ecma262/#sec-numeric-types-number-tostring)
- Upstream contracts: Nord Pool Data Portal API, [Fingrid open data](https://data.fingrid.fi/), [OpenWeatherMap One Call 3.0](https://openweathermap.org/api/one-call-3)
- Neon: [plans](https://neon.com/docs/introduction/plans), [compute lifecycle](https://neon.com/docs/introduction/compute-lifecycle), [connection pooling](https://neon.com/docs/connect/connection-pooling), [history window](https://neon.com/docs/postgres/backup-restore/history-window)
- [Railpack Rust](https://railpack.com/languages/rust/), [Railpack config file](https://railpack.com/config/file/), Railway [healthchecks](https://docs.railway.com/deployments/healthchecks)
- [WCAG 2.2](https://www.w3.org/TR/WCAG22/), [Playwright](https://playwright.dev/)

---

## 13. Scoped exceptions

Do not weaken a rule or check to make a change pass. Only the owner approves
an exception. Record each lasting exception as one row. No ADR is required.

| Rule or check (scope)                                                                                                                                                          | Reason (substitute evidence, approving PR)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | Expiry or reassessment condition                                                            |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| Profile §15 build isolation: Railpack gives every Railway service variable, including `DATABASE_URL` and the upstream keys, to every build command and dependency build script | `railpack.json` sets `"secrets": []` for the install and build steps. The Railpack documentation says that this limits the secrets of a step, but the owner's other services found that it limits only cache invalidation. This file assumes that every build step can see every variable. The same applies to the owner's other Railpack services. Substitute evidence: committed `Cargo.lock` with `--locked`; cargo-deny (sources, bans, advisories); a small dependency set with a reason each (§6). Approved in the Rust port PR (2026-10-14, review round 2). | When a dependency with a build script or proc macro is added, or on a supply-chain advisory |
| Profile §15 dependency-aware readiness: `/health` checks only `SELECT 1`                                                                                                       | The TypeScript contract of `/health` stays. The start command runs `migrate` first, so a broken database stops the deploy before traffic moves. Substitute evidence: migration and health tests; §15 healthcheck. Approved in the Rust port PR (2026-10-14, review round 2).                                                                                                                                                                                                                                                                                        | When the service gets another dependency that a deploy must check                           |
| Forecast parity: values before rounding differ from V8 by a few ULPs                                                                                                           | Rust uses the platform maths library for `asinh`, `sinh`, `exp`, `sin`, `cos`. A residual exactly on a band edge can flip the observed band coverage of the offline regeneration. Substitute evidence: golden tests with relative tolerance 1e-9 before rounding and exact values after rounding; the band-edge count is asserted. Approved in the Rust port PR (2026-10-14, review round 2).                                                                                                                                                                       | When the bands are calibrated and shipped                                                   |

---

## 14. Applicability and evidence

Evidence for a change is these checks and a test of the promised behaviour
(`DOCTRINE.md` → Checks). Run the fast check while you work. Run the full
check once on the version to merge: the required CI run named here, or
`$VERIFY_CMD`. A failed or missing required check blocks the merge. An
unavailable tool is a gap, not a pass.

- **Fast check:** `mise run light` (§3).
- **Full check:** `mise run verify`. There is no CI. `verify` includes the
  Playwright journeys (Chromium only; no axe check).
- **Security:** Gitleaks (`scan:secrets`), cargo-deny (`scan:deps`), and
  `pnpm audit`, all in `mise run verify`. Scanners do not prove
  authorization.
- **Interfaces and journeys:** the HTTP golden replay, `contract:check`,
  `sqlx:check`, and the migration tests, all in `mise run verify`. The
  golden files come from one TypeScript commit (Golden files below). The
  test server runs PostgreSQL 19.0 in a local container; production runs
  PostgreSQL 19 on Neon with `sslmode=verify-full`. Run a journey check when
  the request or `VISION.md` names a journey.
- **Release:** before merge, the Railpack plan after a change to
  `railpack.json`, to `rust-toolchain.toml`, or to a package field that
  `crates/server/Cargo.toml` repeats (§15), and the owner-run schema
  snapshot and precheck when §15 asks for them. After release, the
  deployed version and the §15 post-release checks. A local macOS build is
  not the Linux artifact.

### Golden files

`crates/server/tests/golden/http/README.md`, the domain golden files, and the
tools golden files record how they were produced from the TypeScript
service. The TypeScript service is gone from the tree; regenerate them only
from the port PR's history. Exception: the synthetic backtest sections of
`crates/tools/tests/golden/backtest_expected.json` come from the Rust tools,
because the backtest follows the own forecast model of the Rust service.
Their README gives the regeneration command. The HTTP forecast bodies stay
TypeScript output; they differ through `forecast-source` entries (§2.1). A golden
change is a contract change.

---

## 15. Release, recovery, and maintenance

The release is one always-on Railway service (`spot-price` in project
`calmdonut`, environment `production`, 1 replica) built by Railpack from
`railpack.json`. Each merge to `main` deploys automatically.

### Build and start (in the repository)

| Item          | Value                                                                                                                                                   |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Builder       | Railpack, Rust provider (`"provider": "rust"`: the root also has `package.json`)                                                                        |
| Toolchain     | Rust 1.101.0 from `rust-toolchain.toml`                                                                                                                 |
| Build         | One command: remove the old binary, `SQLX_OFFLINE=true cargo build --release --locked --package spot-price-server`, copy it to `bin/`                   |
| Caches        | `cargo_registry`, `cargo_git`, `cargo_target` (`"type": "locked"`: one build at a time)                                                                 |
| Image content | `bin/spot-price` only                                                                                                                                   |
| Start         | `./bin/spot-price migrate && exec ./bin/spot-price serve`. The entrypoint is `/bin/bash -c`, so after `exec` the service is PID 1 and receives SIGTERM. |
| Build context | Without `mise.toml` (local tools only)                                                                                                                  |

The removal, the build, and the copy run in one command. `target` is a
Railpack cache mount, and a separate copy command can see a different
cache state than the build: no binary, or an old binary from another
build. An old binary can lack a migration, and `migrate` then stops with
`migrate_version`. The `cargo_target` cache is `locked`, so an overlapping
build of the service cannot replace the binary between the build and the
copy.

`crates/server/build.rs` prints `cargo:rerun-if-changed=../../migrations`.
`sqlx::migrate!` embeds the migrations, and without the build script Cargo
does not rebuild the server for a change that only adds a migration file.
Manual check: add a file to `migrations/` and run `cargo build --package
spot-price-server`; Cargo must print `Compiling spot-price-server`.

`SQLX_OFFLINE=true` is required: the build gets the service variable
`DATABASE_URL`, and the SQLx macros would otherwise connect to the
production database. Railpack cannot read inherited package fields in the
binary crate, so `crates/server/Cargo.toml` repeats them. Before the merge
of a change to `railpack.json`, to `rust-toolchain.toml`, or to one of
these repeated fields, check the plan: `mise x github:railwayapp/railpack
-- railpack info --show-plan .` (no project tool; mise fetches Railpack for
the call). Any other manifest change, such as a dependency line or a
dependency version, needs no plan check.

### Service settings (in Railway)

| Setting       | Value                                                 |
| ------------- | ----------------------------------------------------- |
| Healthcheck   | `/health`, timeout 30 s                               |
| Memory limit  | 375 MB                                                |
| Custom domain | `spot.calmdonut.com` (port 8080); Railway sets `PORT` |

### Runtime variables (names only)

- Required in production: `DATABASE_URL` (the direct Neon URL with
  `?sslmode=verify-full`, from `neon connection-string`; §5. Set it with
  `railway variables --set` from the shell, so the value never appears in
  a log or a chat), `BETTER_AUTH_URL` (the public
  origin; it sets the cookie security and the `Origin` check),
  `NODE_ENV=production`.
- Optional: `FINGRID_API_KEY`, `OPENWEATHERMAP_API_KEY` (a missing key
  disables its job and logs a warning), `LOG_FORMAT`.
- Platform: `PORT`.
- The service does not read `BETTER_AUTH_SECRET`, the secret of the
  TypeScript service. A set value has no effect.
- An invalid value stops the start with exit code 2. The message names the
  setting, never its value.

### Release procedure

1. Record the active deployment and its commit in the PR.
2. Before the merge of a release that adds a migration, or that changes the
   database connection, `BETTER_AUTH_URL`, or the start command, the owner
   checks production read-only:
   - Run both scripts with the Neon URL. The Mac has no `psql`; the
     conda client of mise is the client. `PGOPTIONS` makes the session
     read-only:

     ```bash
     NEON="$(neon connection-string --project-id crimson-cell-39172746 \
       --database-name neondb --role-name neondb_owner | sed 's/?.*$//')?sslmode=verify-full&sslrootcert=system"
     pgc() { PGOPTIONS='-c default_transaction_read_only=on' \
       mise x conda:postgresql@19.0 -- psql "$@"; }
     pgc "$NEON" -X -q -A -t -f - <scripts/schema-snapshot.sql \
       | diff crates/server/tests/fixtures/schema-snapshot.txt -
     pgc "$NEON" -X -q -A -t -f - <scripts/release-precheck.sql
     ```

   - The snapshot differs only by the Rust migrations that production
     already has, and by the objects of the extension `pg_stat_statements`.
     Through migration 5, the migrations add `app_sessions` and
     `contract_terms`, and drop three indexes, the tables `"session"` and
     `"verification"`, and seven columns of `user_settings` (§5). The
     snapshot numbers the columns of a table from 1, so the diff also shows
     `timezone`, `area`, and `updated_at` of `user_settings` with the
     numbers 002 to 004 in place of 009 to 011. Before migration 5, the
     diff does not show the two tables and the `user_settings` columns.
     The precheck prints
     `typescript_migrations|1,2,3,4,5,6,7`, the server version, `0` for
     each `user_settings_invalid_*` count,
     `contract_terms_invalid_night_hours|0`, and
     `user_settings_without_contract_terms|0`. After migration 5, the line
     `user_settings_invalid_night_hours` ends with `dropped` in place of
     the count. Before migration 4, the last two lines end with
     `not migrated` in place of the count. A non-zero count is a user for
     whom the Rust service answers 500. It blocks the merge until the owner
     decides how to correct the row.
   - `DATABASE_URL` of the service uses the direct Neon endpoint (no
     `-pooler` in the host name) with `sslmode=verify-full` (§5).
   - `BETTER_AUTH_URL` is exactly `https://spot.calmdonut.com`: no trailing
     slash, no path. The `Origin` check compares it byte for byte.

3. Merge. Watch the build log: the Railpack version, Rust 1.101.0, the
   offline build, `migrations are up to date`, and a passing healthcheck.
4. Run the post-release checks.

### Post-release checks (read-only)

- The active deployment shows the merged commit.
- `GET https://spot.calmdonut.com/health` gives `{"status":"ok","db":"connected"}`.
- The next scheduled price fetch appears in the log without errors.
- The owner calls one price route with their own API key.

Never run `scripts/smoke-local.sh` against production: it creates an account
and an API key.

### Rollback and recovery

- **Bad release:** fix it with a revert PR or a fix PR, through the normal
  review, merge, and release path. Owner decision (2026-10-19): do not use
  the Railway rollback after a migration. A deployment that does not know
  every applied migration stops at `migrate` (`migrate_version`). A failed
  build or a failed start leaves the active deployment in service.
- **Code:** `git revert -m 1 <merge commit>` on a branch, then merge. A
  revert keeps the migration files of the reverted change. The revert path
  to the TypeScript service ended on 2026-11-17 (docs/adr/0010).
- **Data:** migration 5 dropped the term columns of `user_settings`. A
  revert PR of the contract terms versions therefore needs a data step
  first: a new migration that adds the term columns again and fills them
  from `contract_terms`. A return to the TypeScript service is not
  possible: its tables `"session"` and `"verification"` and its term
  columns are gone. A revert to a 180-day vintage retention deletes every
  Fingrid forecast vintage older than 180 days at its first Fingrid run.
  That deletion cannot be undone.
- **Database:** no rollback database exists. The owner removed the Railway
  service `Postgres spot-price` and its volume on 2026-11-17, after a
  `pg_dump` of the Neon database (22.6 MB, 15 tables), which the owner
  keeps outside the repository. To leave Neon, create a new PostgreSQL
  database, copy the data with the data move procedure (§5), and set
  `DATABASE_URL` to the new database. Only the owner decides a move.
- **Database loss:** the Neon history window of 6 hours is the only
  restore path (§5).

### Maintenance

- **Infrastructure:**

  | Component      | Production                                                                                                          | Test and local                                                                    | How to read the version                                                                                               |
  | -------------- | ------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
  | PostgreSQL     | 19.0 on Neon (project `spot-price`, `aws-eu-central-1`, Free plan; read 2026-11-29); Neon applies the minor updates | Image `postgres:19.0` in a local container (`SPOT_PRICE_PG_IMAGE` in `mise.toml`) | Production: `neon projects get crimson-cell-39172746` (`pg_version`) or `SELECT version()`. Test: `mise run db:info`. |
  | Source builder | Railpack; Railway selects the version                                                                               | Not used                                                                          | The Railway build log                                                                                                 |
  | Runtime image  | Railpack runtime image; Railway selects the version                                                                 | Not used                                                                          | The Railway build log                                                                                                 |
  | Rust toolchain | 1.101.0 (`rust-toolchain.toml`)                                                                                     | 1.101.0                                                                           | `rust-toolchain.toml`                                                                                                 |

  Keep test and production PostgreSQL on the same major version (§5).

  Do not pin Railpack or its runtime image. Do not set `RAILPACK_VERSION`
  on the service. Each build uses the Railpack version that Railway selects
  by default. That default can be older than the latest Railpack release;
  the build log shows the version. A failed build leaves the active
  deployment in service. When a new Railpack version breaks the build, fix
  the repository in a `fix/` PR. When the new image breaks the running
  service, fix it with a revert PR or a fix PR (Rollback and recovery).

- **Dependencies:** follow `DOCTRINE.md` → Dependencies. The minimum release age is 1440
  minutes. `pnpm-workspace.yaml` enforces it for npm packages. For crates and
  mise tools, check the release date by hand during the freshness check.
  Exclude a version from the age rule only for a security fix. These pins
  change together: Node in `mise.toml`, `.nvmrc`, and `package.json`
  `engines`, with `@types/node` on the same major version; pnpm in
  `mise.toml` and `packageManager`; `sqlx`, `sqlx-cli`, and `jiff-sqlx`. A
  new Node major version follows the Node LTS line.

Review toolchain and dependency upgrades with the same evidence. After a
query or migration change, run `mise run sqlx:prepare` and commit `.sqlx`.
After a Railpack change, compare the plan again.
