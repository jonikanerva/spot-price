//! The adapter of the FI forecast file of nordpool-predict-fi (MIT,
//! <https://github.com/vividfog/nordpool-predict-fi>).
//!
//! The file is public and needs no key. Its body is a JSON array of
//! `[epoch millisecond, c/kWh with VAT]` pairs, one for each hour.

use reqwest::Url;
use spot_price_domain::forecast::SourceForecast;

use super::{HttpClient, TransportError};

/// A failed fetch. The variants carry no URL and no body.
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
pub enum ForecastSourceError {
    #[error("the forecast source returned HTTP {0}")]
    Status(u16),
    #[error("the forecast source request failed: {0}")]
    Transport(TransportError),
    #[error("the forecast source file is malformed")]
    Malformed,
}

impl ForecastSourceError {
    /// A fixed code for diagnostics.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Status(_) => "status",
            Self::Transport(error) => error.code(),
            Self::Malformed => "malformed",
        }
    }
}

/// The forecast source adapter.
#[derive(Debug, Clone)]
pub struct ForecastSourceClient {
    http: HttpClient,
    url: Url,
}

impl ForecastSourceClient {
    #[must_use]
    pub fn new(http: HttpClient, url: Url) -> Self {
        Self { http, url }
    }

    /// Fetches the file in one attempt.
    ///
    /// # Errors
    ///
    /// Returns [`ForecastSourceError`] for a transport error, a status that
    /// is not 2xx, or a malformed file.
    pub async fn fetch(&self) -> Result<SourceForecast, ForecastSourceError> {
        let response = self
            .http
            .inner()
            .get(self.url.clone())
            .send()
            .await
            .map_err(|error| {
                ForecastSourceError::Transport(TransportError::from_reqwest(&error))
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(ForecastSourceError::Status(status.as_u16()));
        }
        let body = self
            .http
            .read_body(response)
            .await
            .map_err(ForecastSourceError::Transport)?;
        parse(&body)
    }
}

fn parse(body: &[u8]) -> Result<SourceForecast, ForecastSourceError> {
    let rows: Vec<(f64, f64)> =
        serde_json::from_slice(body).map_err(|_| ForecastSourceError::Malformed)?;
    SourceForecast::from_rows(&rows).map_err(|_| ForecastSourceError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_float_and_integer_pairs_of_the_file() {
        assert!(parse(b"[[1782162000000.0, 4.51], [1782165600000, -1]]").is_ok());
    }

    #[test]
    fn a_body_of_another_shape_is_malformed() {
        for body in [
            "",
            "[]",
            "{}",
            "404: Not Found",
            "[[1782162000000.0, 4.51]",
            "[[1782162000000.0, null]]",
            "[[1782162000000.0, NaN]]",
            r#"[[1782162000000.0, "4.51"]]"#,
            r#"[["2026-06-22T21:00:00Z", 4.51]]"#,
            "[[1782162000000.0]]",
            "[[1782162000000.0, 4.51, 1]]",
            "[[1782162000001.0, 4.51]]",
            "[[1782162000000.0, 4.51], 7]",
        ] {
            assert_eq!(
                parse(body.as_bytes()),
                Err(ForecastSourceError::Malformed),
                "{body}"
            );
        }
    }
}
