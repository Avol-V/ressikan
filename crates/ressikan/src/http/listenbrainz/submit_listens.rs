//! `POST /1/submit-listens`: a client hands over what was played.
//!
//! The body is stored exactly as it arrived, in `submissions`; nothing is
//! derived from it here. The order of the steps is what makes the answers
//! honest:
//!
//! 1. the token is checked first, so a stranger cannot make the server read
//!    or store anything;
//! 2. the whole body is read, up to the limit;
//! 3. the body is checked and stored in one row, accepted or rejected;
//! 4. only when that row is committed, the client is answered with a 200 or
//!    with a 400. If the row could not be stored, the answer is a 500 and
//!    the client sends the listen again.

use axum::Json;
use axum::extract::Request;
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::http::header::USER_AGENT;
use axum::response::IntoResponse;
use axum::response::Response;
use ressikan_core::NewSubmission;
use ressikan_core::Protocol;
use ressikan_core::SubmissionOutcome;
use ressikan_core::Timestamp;
use serde_json::json;

use crate::http::AppState;
use crate::http::body::BodyError;
use crate::http::body::header_text;
use crate::http::body::read_limited;
use crate::http::listenbrainz::auth::authenticate;
use crate::http::listenbrainz::error_response;
use crate::http::listenbrainz::storage_failure_response;
use crate::http::listenbrainz::validation;

/// The name of the method in `submissions` and in the log.
const METHOD: &str = "submit-listens";

/// The largest body in bytes, as in ListenBrainz: 1000 listens of 10240
/// bytes each.
pub(crate) const MAXIMUM_BODY_SIZE: usize = 10_240_000;

/// Stores the body of the request and answers `{"status": "ok"}`.
pub(crate) async fn handle(State(state): State<AppState>, request: Request) -> Response
{
	let received_at = Timestamp::now();
	let (parts, body) = request.into_parts();

	let authentication = match authenticate(&state, &parts.headers, received_at).await
	{
		Ok(authentication) => authentication,
		Err(refusal) => return refusal.into_response(METHOD),
	};

	let body = match read_limited(body, &parts.headers, MAXIMUM_BODY_SIZE).await
	{
		Ok(body) => body,
		Err(BodyError::TooLarge) =>
		{
			return error_response(
				StatusCode::PAYLOAD_TOO_LARGE,
				&format!("Payload too large. Payload cannot exceed {MAXIMUM_BODY_SIZE} bytes."),
			);
		},
		Err(BodyError::Unreadable(error)) =>
		{
			// The connection broke in the middle of the body, so there is
			// nobody to answer and nothing whole to store.
			tracing::warn!(%error, "the body of a submit-listens request did not arrive whole");

			return error_response(
				StatusCode::BAD_REQUEST,
				"The body of the request did not arrive whole.",
			);
		},
	};

	let content_type = header_text(&parts.headers, CONTENT_TYPE);
	let user_agent = header_text(&parts.headers, USER_AGENT);

	// The check parses the whole body, so it runs on the blocking thread
	// together with the write. The result is the reason of a refusal, if the
	// body was stored as refused.
	let stored = state
		.storage(move |database| {
			let inspection = validation::inspect(&body);
			let outcome = match &inspection.problem
			{
				None => SubmissionOutcome::Accepted,
				Some(problem) => SubmissionOutcome::Rejected {
					error: problem.clone(),
				},
			};

			database.insert_submission(&NewSubmission {
				received_at,
				user_id: authentication.user_id,
				token_id: authentication.token_id,
				protocol: Protocol::ListenBrainz,
				method: METHOD,
				listen_type: inspection.listen_type,
				item_count: inspection.item_count,
				content_type: content_type.as_deref(),
				user_agent: user_agent.as_deref(),
				body: &body,
				outcome,
			})?;

			Ok(inspection.problem)
		})
		.await;

	// The answer depends on the commit: a body that was not stored is never
	// answered as accepted, nor as refused.
	match stored
	{
		Ok(None) => Json(json!({ "status": "ok" })).into_response(),
		Ok(Some(problem)) => error_response(StatusCode::BAD_REQUEST, &problem),
		Err(failure) => storage_failure_response(&failure, METHOD),
	}
}

#[cfg(test)]
mod tests
{
	use axum::http::Method;
	use axum::http::StatusCode;
	use ressikan_core::ListenType;
	use ressikan_core::Protocol;
	use ressikan_core::SubmissionOutcome;
	use ressikan_core::Timestamp;
	use serde_json::json;

	use super::MAXIMUM_BODY_SIZE;
	use crate::http::testing::TestResponse;
	use crate::http::testing::TestServer;

	/// The path of the endpoint.
	const PATH: &str = "/apis/listenbrainz/1/submit-listens";

	/// The body of a finished track exactly as skewffle serializes it
	/// (`JSON.stringify` of the object built in its
	/// `submit-listenbrainz-listen.ts`), with made-up names and ids.
	const SKEWFFLE_SINGLE: &str = concat!(
		r#"{"listen_type":"single","payload":[{"listened_at":1796049531,"track_metadata":{"#,
		r#""artist_name":"The Paper Lanterns","track_name":"Harbour Lights (feat. Mira K.)","#,
		r#""release_name":"Low Tide","additional_info":{"media_player":"MPD","#,
		r#""submission_client":"Skewffle","submission_client_version":"0.1.0","#,
		r#""duration_ms":215347,"tracknumber":3,"#,
		r#""recording_mbid":"5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b","#,
		r#""release_mbid":"8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f","#,
		r#""artist_mbids":["1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d"]}}}]}"#,
	);

	/// The body of a track that has just started, as skewffle sends it.
	const SKEWFFLE_PLAYING_NOW: &str = concat!(
		r#"{"listen_type":"playing_now","payload":[{"track_metadata":{"#,
		r#""artist_name":"The Paper Lanterns","track_name":"Harbour Lights","#,
		r#""additional_info":{"media_player":"MPD","submission_client":"Skewffle","#,
		r#""submission_client_version":"0.1.0"}}}]}"#,
	);

	/// Sends a body as skewffle does: with its token, content type and
	/// user agent.
	async fn submit(server: &TestServer, body: impl Into<Vec<u8>>) -> TestResponse
	{
		server
			.send(
				Method::POST,
				PATH,
				&[
					("authorization", &server.authorization()),
					("content-type", "application/json"),
					("user-agent", "Skewffle/0.1.0"),
				],
				body.into(),
			)
			.await
	}

	#[tokio::test]
	async fn a_listen_from_skewffle_is_stored_byte_for_byte()
	{
		let server = TestServer::new();
		let before = Timestamp::now();

		let response = submit(&server, SKEWFFLE_SINGLE).await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(response.json(), json!({ "status": "ok" }));
		assert_eq!(server.submission_count(), 1);

		let stored = server.submission(1);

		assert_eq!(stored.body, SKEWFFLE_SINGLE.as_bytes());
		assert_eq!(stored.user_id, server.user_id);
		assert_eq!(stored.token_id, server.token_id);
		assert_eq!(stored.protocol, Protocol::ListenBrainz);
		assert_eq!(stored.method, "submit-listens");
		assert_eq!(stored.listen_type, Some(ListenType::Single));
		assert_eq!(stored.item_count, Some(1));
		assert_eq!(stored.content_type.as_deref(), Some("application/json"));
		assert_eq!(stored.user_agent.as_deref(), Some("Skewffle/0.1.0"));
		assert_eq!(stored.outcome, SubmissionOutcome::Accepted);
		assert_eq!(stored.parsed_at, None);
		assert!(stored.received_at >= before && stored.received_at <= Timestamp::now());
	}

	#[tokio::test]
	async fn the_bytes_are_kept_even_where_json_does_not_care()
	{
		let server = TestServer::new();

		// The same document with other spacing, key order, escapes and a
		// decomposed letter: all of it must come back untouched.
		let body = "{\r\n\t\"payload\" : [ { \"track_metadata\" : { \"track_name\" : \
		            \"Cafe\u{301} \\u041d\\u043e\\u0447\\u044c\", \"artist_name\" : \"Les Lanternes\" }, \
		            \"listened_at\" : 1796049531 } ],\n\t\"listen_type\" : \"single\"\r\n}\n\n";

		let response = submit(&server, body).await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(server.submission(1).body, body.as_bytes());
	}

	#[tokio::test]
	async fn playing_now_is_stored_too()
	{
		let server = TestServer::new();

		let response = submit(&server, SKEWFFLE_PLAYING_NOW).await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(response.json(), json!({ "status": "ok" }));

		let stored = server.submission(1);

		assert_eq!(stored.body, SKEWFFLE_PLAYING_NOW.as_bytes());
		assert_eq!(stored.listen_type, Some(ListenType::PlayingNow));
		assert_eq!(stored.item_count, Some(1));
		assert_eq!(stored.outcome, SubmissionOutcome::Accepted);
	}

	#[tokio::test]
	async fn an_import_of_three_listens_is_one_submission()
	{
		let server = TestServer::new();

		// The lines of a scrobble file glued together as they are.
		let lines = [
			r#"{"listened_at":1796049531,"track_metadata":{"artist_name":"The Paper Lanterns","track_name":"Harbour Lights","additional_info":{"release_artist_name":"The Paper Lanterns"}}}"#,
			r#"{"listened_at":1796049800,"track_metadata":{"artist_name":"Les Lanternes","track_name":"Marée basse"}}"#,
			r#"{"listened_at":1796050100,"track_metadata":{"artist_name":"Mira K.","track_name":"Ночь"}}"#,
		];
		let body = format!(
			r#"{{"listen_type":"import","payload":[{}]}}"#,
			lines.join(",")
		);

		let response = submit(&server, body.clone()).await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(response.json(), json!({ "status": "ok" }));
		assert_eq!(server.submission_count(), 1);

		let stored = server.submission(1);

		assert_eq!(stored.body, body.as_bytes());
		assert_eq!(stored.listen_type, Some(ListenType::Import));
		assert_eq!(stored.item_count, Some(3));
	}

	#[tokio::test]
	async fn the_bearer_scheme_works_like_token()
	{
		let server = TestServer::new();
		let authorization = format!("Bearer {}", server.token);

		let response = server
			.send(
				Method::POST,
				PATH,
				&[("authorization", &authorization)],
				SKEWFFLE_SINGLE,
			)
			.await;

		assert_eq!(response.status, StatusCode::OK);

		let stored = server.submission(1);

		assert_eq!(stored.body, SKEWFFLE_SINGLE.as_bytes());
		// The headers that were not sent are not made up.
		assert_eq!(stored.content_type, None);
		assert_eq!(stored.user_agent, None);
	}

	#[tokio::test]
	async fn the_same_listen_twice_is_two_submissions()
	{
		let server = TestServer::new();

		assert_eq!(
			submit(&server, SKEWFFLE_SINGLE).await.status,
			StatusCode::OK
		);
		assert_eq!(
			submit(&server, SKEWFFLE_SINGLE).await.status,
			StatusCode::OK
		);

		// Duplicates are a matter of deriving listens, not of keeping what
		// arrived.
		assert_eq!(server.submission_count(), 2);
	}

	#[tokio::test]
	async fn a_request_without_a_valid_token_is_a_401_and_leaves_no_trace()
	{
		let server = TestServer::new();

		let cases = [
			(vec![], "You need to provide an Authorization header."),
			(
				vec![("authorization", "Token")],
				"Provided Authorization header is invalid.",
			),
			(
				vec![("authorization", "Basic bWlyYTpzZWNyZXQ=")],
				"Provided Authorization header is invalid.",
			),
			(
				vec![(
					"authorization",
					"Token 00000000-0000-4000-8000-000000000000",
				)],
				"Invalid authorization token.",
			),
		];

		for (headers, message) in cases
		{
			let response = server
				.send(Method::POST, PATH, &headers, SKEWFFLE_SINGLE)
				.await;

			assert_eq!(response.status, StatusCode::UNAUTHORIZED);
			assert_eq!(response.json(), json!({ "code": 401, "error": message }));
		}

		// A token in the query string is not a way in here.
		let response = server
			.send(
				Method::POST,
				&format!("{PATH}?token={}", server.token),
				&[],
				SKEWFFLE_SINGLE,
			)
			.await;

		assert_eq!(response.status, StatusCode::UNAUTHORIZED);
		assert_eq!(server.submission_count(), 0);
	}

	#[tokio::test]
	async fn a_revoked_token_is_a_401_and_leaves_no_trace()
	{
		let server = TestServer::new();

		server.revoke_token();

		let response = submit(&server, SKEWFFLE_SINGLE).await;

		assert_eq!(response.status, StatusCode::UNAUTHORIZED);
		assert_eq!(
			response.json(),
			json!({ "code": 401, "error": "Invalid authorization token." })
		);
		assert_eq!(server.submission_count(), 0);
	}

	#[tokio::test]
	async fn a_body_that_cannot_be_accepted_is_a_400_and_is_kept_as_rejected()
	{
		let server = TestServer::new();

		let two_in_single = SKEWFFLE_SINGLE.replace(
			r#""payload":["#,
			r#""payload":[{"listened_at":1796049000,"track_metadata":{"artist_name":"Les Lanternes","track_name":"Marée basse"}},"#,
		);
		let without_track_name =
			SKEWFFLE_SINGLE.replace(r#""track_name":"Harbour Lights (feat. Mira K.)","#, "");

		let cases: [(&str, &str, Option<ListenType>, Option<u32>); 3] = [
			(
				"this is not JSON",
				"Cannot parse JSON document: ",
				None,
				None,
			),
			(
				&without_track_name,
				"JSON document does not contain required track_metadata.track_name.",
				Some(ListenType::Single),
				Some(1),
			),
			(
				&two_in_single,
				"JSON document contains more than listen for a single/playing_now. It should contain \
				 only one.",
				Some(ListenType::Single),
				Some(2),
			),
		];

		for (index, (body, message, listen_type, item_count)) in cases.into_iter().enumerate()
		{
			let response = submit(&server, body).await;

			assert_eq!(response.status, StatusCode::BAD_REQUEST);
			assert_eq!(response.json()["code"], 400);

			let reported = response.json()["error"].as_str().unwrap().to_owned();

			assert!(reported.starts_with(message), "{reported}");

			let stored = server.submission(i64::try_from(index).unwrap() + 1);

			assert_eq!(stored.body, body.as_bytes());
			assert_eq!(stored.listen_type, listen_type);
			assert_eq!(stored.item_count, item_count);
			// The client and the database are told the same reason.
			assert_eq!(
				stored.outcome,
				SubmissionOutcome::Rejected {
					error: reported,
				}
			);
		}

		assert_eq!(server.submission_count(), 3);
	}

	#[tokio::test]
	async fn an_empty_body_is_rejected_and_kept_as_well()
	{
		let server = TestServer::new();

		let response = submit(&server, "").await;

		assert_eq!(response.status, StatusCode::BAD_REQUEST);
		assert_eq!(server.submission(1).body, b"");
	}

	#[tokio::test]
	async fn a_body_over_the_limit_is_a_413_and_is_not_stored()
	{
		let server = TestServer::new();

		// Valid JSON of exactly the limit passes: spaces after a document
		// are allowed.
		let mut at_the_limit = SKEWFFLE_SINGLE.as_bytes().to_vec();
		at_the_limit.resize(MAXIMUM_BODY_SIZE, b' ');

		assert_eq!(
			submit(&server, at_the_limit.clone()).await.status,
			StatusCode::OK
		);
		assert_eq!(server.submission(1).body.len(), MAXIMUM_BODY_SIZE);

		let mut over_the_limit = at_the_limit;
		over_the_limit.push(b' ');

		let response = submit(&server, over_the_limit).await;

		assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
		assert_eq!(
			response.json(),
			json!({
				"code": 413,
				"error": "Payload too large. Payload cannot exceed 10240000 bytes.",
			})
		);
		assert_eq!(server.submission_count(), 1);
	}

	#[tokio::test]
	async fn a_listen_that_could_not_be_stored_is_a_500_not_a_200()
	{
		let server = TestServer::new();

		// The token can still be checked, but there is nowhere to write.
		server.break_submissions();

		let response = submit(&server, SKEWFFLE_SINGLE).await;

		assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
		assert_eq!(response.json()["code"], 500);
		assert_eq!(response.json().get("status"), None);
	}

	#[tokio::test]
	async fn a_bad_body_that_could_not_be_stored_is_a_500_not_a_400()
	{
		let server = TestServer::new();

		server.break_submissions();

		// A 400 would make the client drop the listen for good, while the
		// server has no record that it ever came.
		let response = submit(&server, "this is not JSON").await;

		assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
	}

	#[tokio::test]
	async fn a_token_that_could_not_be_checked_is_a_500_not_a_401()
	{
		let server = TestServer::new();

		server.break_database();

		// A 401 would make the client stop until its settings change.
		let response = submit(&server, SKEWFFLE_SINGLE).await;

		assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
		assert_eq!(response.json()["code"], 500);
	}
}
