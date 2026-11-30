//! Requests to ListenBrainz endpoints that this server does not have yet.
//!
//! They are answered with a 404, and they leave a trace: a line in the log,
//! and, if the request presents a valid token, a rejected row in
//! `submissions` with the body. Those rows show what the clients really
//! call, which is what the next endpoints are built from.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::http::header::USER_AGENT;
use axum::response::Response;
use ressikan_core::NewSubmission;
use ressikan_core::Protocol;
use ressikan_core::SubmissionOutcome;
use ressikan_core::Timestamp;

use crate::http::AppState;
use crate::http::body::BodyError;
use crate::http::body::header_text;
use crate::http::body::read_limited;
use crate::http::listenbrainz::PREFIX;
use crate::http::listenbrainz::auth::PresentedToken;
use crate::http::listenbrainz::auth::token_from_headers;
use crate::http::listenbrainz::error_response;

/// The largest body of such a request that is stored, in bytes. A body is
/// kept whole or not at all: a cut one would not be what the client sent.
const MAXIMUM_STORED_BODY_SIZE: usize = 64 * 1024;

/// The part of the path that names the version of the API.
const VERSION_PREFIX: &str = "1/";

/// Records the request and answers that the endpoint does not exist.
pub(crate) async fn handle(state: AppState, request: Request) -> Response
{
	let received_at = Timestamp::now();
	let (parts, body) = request.into_parts();
	let path = parts.uri.path().to_owned();
	let http_method = parts.method.clone();
	let user_agent = header_text(&parts.headers, USER_AGENT);

	// The query string stays out of the log and of the database: it may
	// carry a token.
	tracing::warn!(
		method = %http_method,
		path,
		user_agent,
		"a request to a ListenBrainz endpoint that is not implemented",
	);

	let response = error_response(
		StatusCode::NOT_FOUND,
		"This endpoint is not implemented by this server.",
	);

	let PresentedToken::Token(token) = token_from_headers(&parts.headers)
	else
	{
		return response;
	};

	let authentication = match state
		.storage(move |database| database.authenticate(&token, received_at))
		.await
	{
		Ok(Some(authentication)) => authentication,
		Ok(None) => return response,
		Err(failure) =>
		{
			tracing::error!(error = %failure, "cannot check the token of a request to an unknown endpoint");

			return response;
		},
	};

	let body = match read_limited(body, &parts.headers, MAXIMUM_STORED_BODY_SIZE).await
	{
		Ok(body) => body,
		Err(BodyError::TooLarge) =>
		{
			tracing::warn!(
				path,
				"the body is over {MAXIMUM_STORED_BODY_SIZE} bytes and is not stored"
			);

			return response;
		},
		Err(BodyError::Unreadable(error)) =>
		{
			tracing::warn!(%error, path, "the body did not arrive whole and is not stored");

			return response;
		},
	};

	let content_type = header_text(&parts.headers, CONTENT_TYPE);
	let method = method_name(&path).to_owned();
	let error = format!("unknown endpoint: {http_method} {path}");

	let stored = state
		.storage(move |database| {
			database.insert_submission(&NewSubmission {
				received_at,
				user_id: authentication.user_id,
				token_id: authentication.token_id,
				protocol: Protocol::ListenBrainz,
				method: &method,
				listen_type: None,
				item_count: None,
				content_type: content_type.as_deref(),
				user_agent: user_agent.as_deref(),
				body: &body,
				outcome: SubmissionOutcome::Rejected {
					error,
				},
			})
		})
		.await;

	// The answer is a 404 either way; a failure here loses only the trace.
	if let Err(failure) = stored
	{
		tracing::error!(error = %failure, "cannot store a request to an unknown endpoint");
	}

	response
}

/// The name of the method for `submissions`: the path after the prefix of
/// the API and its version, for example `feedback/recording-feedback`.
fn method_name(path: &str) -> &str
{
	let rest = path.strip_prefix(PREFIX).unwrap_or(path);

	rest.strip_prefix(VERSION_PREFIX).unwrap_or(rest)
}

#[cfg(test)]
mod tests
{
	use axum::http::Method;
	use axum::http::StatusCode;
	use ressikan_core::Protocol;
	use ressikan_core::SubmissionOutcome;
	use serde_json::json;

	use super::MAXIMUM_STORED_BODY_SIZE;
	use super::method_name;
	use crate::http::testing::TestServer;

	/// An endpoint of ListenBrainz that this server does not have.
	const PATH: &str = "/apis/listenbrainz/1/feedback/recording-feedback";

	/// A body that a client sends to that endpoint.
	const BODY: &str = r#"{"recording_mbid":"5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b","score":1}"#;

	#[test]
	fn the_method_is_the_path_inside_the_api()
	{
		assert_eq!(
			method_name("/apis/listenbrainz/1/feedback/recording-feedback"),
			"feedback/recording-feedback"
		);
		assert_eq!(
			method_name("/apis/listenbrainz/1/user/mira/listens"),
			"user/mira/listens"
		);
		assert_eq!(
			method_name("/apis/listenbrainz/2/submit-listens"),
			"2/submit-listens"
		);
		assert_eq!(method_name("/apis/listenbrainz/"), "");
	}

	#[tokio::test]
	async fn a_request_with_a_valid_token_is_answered_404_and_kept()
	{
		let server = TestServer::new();

		let response = server
			.send(
				Method::POST,
				&format!("{PATH}?token=must-not-be-stored"),
				&[
					("authorization", &server.authorization()),
					("content-type", "application/json"),
					("user-agent", "test-player/1.0"),
				],
				BODY,
			)
			.await;

		assert_eq!(response.status, StatusCode::NOT_FOUND);
		assert_eq!(
			response.json(),
			json!({ "code": 404, "error": "This endpoint is not implemented by this server." })
		);
		assert_eq!(server.submission_count(), 1);

		let stored = server.submission(1);

		assert_eq!(stored.body, BODY.as_bytes());
		assert_eq!(stored.protocol, Protocol::ListenBrainz);
		assert_eq!(stored.method, "feedback/recording-feedback");
		assert_eq!(stored.listen_type, None);
		assert_eq!(stored.item_count, None);
		assert_eq!(stored.content_type.as_deref(), Some("application/json"));
		assert_eq!(stored.user_agent.as_deref(), Some("test-player/1.0"));
		assert_eq!(
			stored.outcome,
			SubmissionOutcome::Rejected {
				error: format!("unknown endpoint: POST {PATH}"),
			}
		);
	}

	#[tokio::test]
	async fn a_request_without_a_body_is_kept_too()
	{
		let server = TestServer::new();

		let response = server
			.send(
				Method::GET,
				"/apis/listenbrainz/1/user/mira/listens?count=5",
				&[("authorization", &server.authorization())],
				"",
			)
			.await;

		assert_eq!(response.status, StatusCode::NOT_FOUND);

		let stored = server.submission(1);

		assert_eq!(stored.method, "user/mira/listens");
		assert_eq!(stored.body, b"");
		assert_eq!(
			stored.outcome,
			SubmissionOutcome::Rejected {
				error: "unknown endpoint: GET /apis/listenbrainz/1/user/mira/listens".to_owned(),
			}
		);
	}

	#[tokio::test]
	async fn a_request_without_a_valid_token_is_answered_404_and_not_kept()
	{
		let server = TestServer::new();

		for headers in [
			vec![],
			vec![(
				"authorization",
				"Token 00000000-0000-4000-8000-000000000000",
			)],
			vec![("authorization", "garbage")],
		]
		{
			let response = server.send(Method::POST, PATH, &headers, BODY).await;

			assert_eq!(response.status, StatusCode::NOT_FOUND);
			assert_eq!(response.json()["code"], 404);
		}

		assert_eq!(server.submission_count(), 0);
	}

	#[tokio::test]
	async fn a_large_body_is_not_kept_in_part()
	{
		let server = TestServer::new();
		let headers = [("authorization", server.authorization())];
		let headers: Vec<(&str, &str)> = headers
			.iter()
			.map(|(name, value)| (*name, value.as_str()))
			.collect();

		let response = server
			.send(
				Method::POST,
				PATH,
				&headers,
				vec![b'x'; MAXIMUM_STORED_BODY_SIZE],
			)
			.await;

		assert_eq!(response.status, StatusCode::NOT_FOUND);
		assert_eq!(server.submission(1).body.len(), MAXIMUM_STORED_BODY_SIZE);

		let response = server
			.send(
				Method::POST,
				PATH,
				&headers,
				vec![b'x'; MAXIMUM_STORED_BODY_SIZE + 1],
			)
			.await;

		assert_eq!(response.status, StatusCode::NOT_FOUND);
		assert_eq!(server.submission_count(), 1);
	}

	#[tokio::test]
	async fn a_storage_failure_is_still_a_404()
	{
		let server = TestServer::new();

		server.break_submissions();

		let response = server
			.send(
				Method::POST,
				PATH,
				&[("authorization", &server.authorization())],
				BODY,
			)
			.await;

		assert_eq!(response.status, StatusCode::NOT_FOUND);
	}
}
