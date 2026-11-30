//! The ListenBrainz-compatible API.
//!
//! The behaviour follows the ListenBrainz server (its
//! `listenbrainz/webserver/views/api.py` and `api_tools.py`, read on
//! 2026-11-30): the shapes of the answers, the texts of the common errors
//! and the limits are the same, so that a client written for ListenBrainz
//! finds what it expects.
//!
//! Where this server differs, it differs on the careful side, because a
//! client throws away a listen that got a 400:
//!
//! - a body is checked only for what makes it impossible to tell which
//!   listens it carries; everything else is accepted and stored as it is;
//! - a body over the size limit is answered with 413, not 400.

mod auth;
pub(crate) mod submit_listens;
pub(crate) mod unknown;
pub(crate) mod validate_token;
mod validation;

use axum::Json;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use serde_json::json;

use crate::http::state::StorageFailure;

/// The beginning of the paths of this API, whatever its version.
pub(crate) const PREFIX: &str = "/apis/listenbrainz/";

/// The path of `validate-token`.
pub(crate) const VALIDATE_TOKEN_PATH: &str = "/apis/listenbrainz/1/validate-token";

/// The path of `submit-listens`.
pub(crate) const SUBMIT_LISTENS_PATH: &str = "/apis/listenbrainz/1/submit-listens";

/// An error answer in the form of the API: `{"code": 400, "error": "…"}`
/// with the same HTTP status.
pub(crate) fn error_response(status: StatusCode, message: &str) -> Response
{
	(
		status,
		Json(json!({ "code": status.as_u16(), "error": message })),
	)
		.into_response()
}

/// The answer to a request that could not be served because the storage
/// failed: a 500, so that the client sends the request again later.
pub(crate) fn storage_failure_response(failure: &StorageFailure, endpoint: &str) -> Response
{
	tracing::error!(error = %failure, endpoint, "the storage failed while serving a request");

	error_response(
		StatusCode::INTERNAL_SERVER_ERROR,
		"The server could not read or store its data. Try again later.",
	)
}
