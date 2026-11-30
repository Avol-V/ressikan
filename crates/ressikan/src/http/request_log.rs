//! One line in the log for every request.

use std::time::Instant;

use axum::extract::Request;
use axum::http::header::USER_AGENT;
use axum::middleware::Next;
use axum::response::Response;

use crate::http::body::header_text;

/// The path that monitors poll; its requests are logged at the `debug`
/// level, so that they do not flood the log.
const HEALTH_PATH: &str = "/healthz";

/// Writes the method, the path, the status and the duration of a request to
/// the log.
///
/// The query string is left out on purpose: a token may be passed there.
/// For the same reason no header is logged except `User-Agent`.
pub(crate) async fn log_request(request: Request, next: Next) -> Response
{
	let method = request.method().clone();
	let path = request.uri().path().to_owned();
	let user_agent = header_text(request.headers(), USER_AGENT).unwrap_or_default();
	let started = Instant::now();

	let response = next.run(request).await;

	let status = response.status().as_u16();
	let milliseconds = started.elapsed().as_millis();

	if path == HEALTH_PATH
	{
		tracing::debug!(%method, path, status, milliseconds, user_agent, "request");
	}
	else
	{
		tracing::info!(%method, path, status, milliseconds, user_agent, "request");
	}

	response
}
