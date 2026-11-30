//! `GET /1/validate-token`: whether a token is known.
//!
//! Clients call it when the user enters a token, to say at once whether it
//! is right and whose it is.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::Uri;
use axum::response::IntoResponse;
use axum::response::Response;
use ressikan_core::Timestamp;
use serde_json::json;

use crate::http::AppState;
use crate::http::listenbrainz::auth::PresentedToken;
use crate::http::listenbrainz::auth::token_from_headers;
use crate::http::listenbrainz::error_response;
use crate::http::listenbrainz::storage_failure_response;

/// The name of the endpoint for the log.
const ENDPOINT: &str = "validate-token";

/// The query parameter that may carry the token instead of the header.
const TOKEN_PARAMETER: &str = "token";

/// Answers whether the presented token is valid and, if it is, with the
/// name of its user.
///
/// A wrong token is not an error of the request: the answer is a 200 with
/// `"valid": false`. A request without any token is a 400.
pub(crate) async fn handle(State(state): State<AppState>, uri: Uri, headers: HeaderMap)
-> Response
{
	// The header comes first; the query parameter is the older way, which
	// ListenBrainz keeps for compatibility.
	let token = match token_from_headers(&headers)
	{
		PresentedToken::Token(token) => Some(token),
		PresentedToken::Missing | PresentedToken::Malformed => token_from_query(uri.query()),
	};

	let Some(token) = token
	else
	{
		return error_response(
			StatusCode::BAD_REQUEST,
			"You need to provide an Authorization token.",
		);
	};

	let now = Timestamp::now();

	match state
		.storage(move |database| database.authenticate(&token, now))
		.await
	{
		Ok(Some(authentication)) => Json(json!({
			"code": 200,
			"message": "Token valid.",
			"valid": true,
			"user_name": authentication.user_name,
		}))
		.into_response(),
		Ok(None) => Json(json!({
			"code": 200,
			"message": "Token invalid.",
			"valid": false,
		}))
		.into_response(),
		Err(failure) => storage_failure_response(&failure, ENDPOINT),
	}
}

/// The token from the query string, if it has a non-empty one.
fn token_from_query(query: Option<&str>) -> Option<String>
{
	form_urlencoded::parse(query?.as_bytes())
		.find(|(name, _)| name == TOKEN_PARAMETER)
		.map(|(_, value)| value.trim().to_owned())
		.filter(|token| !token.is_empty())
}

#[cfg(test)]
mod tests
{
	use axum::http::Method;
	use axum::http::StatusCode;
	use serde_json::json;

	use super::token_from_query;
	use crate::http::testing::TestServer;

	/// The path of the endpoint.
	const PATH: &str = "/apis/listenbrainz/1/validate-token";

	#[test]
	fn the_token_is_found_among_query_parameters()
	{
		assert_eq!(token_from_query(None), None);
		assert_eq!(token_from_query(Some("")), None);
		assert_eq!(token_from_query(Some("token=")), None);
		assert_eq!(token_from_query(Some("other=1")), None);
		assert_eq!(token_from_query(Some("token=abc")), Some("abc".to_owned()));
		assert_eq!(
			token_from_query(Some("first=1&token=a%2Db+&last=2")),
			Some("a-b".to_owned())
		);
	}

	#[tokio::test]
	async fn a_valid_token_names_its_user()
	{
		let server = TestServer::new();
		let expected = json!({
			"code": 200,
			"message": "Token valid.",
			"valid": true,
			"user_name": "Mira",
		});

		for scheme in ["Token", "Bearer"]
		{
			let authorization = format!("{scheme} {}", server.token);
			let response = server
				.send(Method::GET, PATH, &[("authorization", &authorization)], "")
				.await;

			assert_eq!(response.status, StatusCode::OK);
			assert_eq!(response.json(), expected);
		}

		let response = server
			.send(
				Method::GET,
				&format!("{PATH}?token={}", server.token),
				&[],
				"",
			)
			.await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(response.json(), expected);
	}

	#[tokio::test]
	async fn a_wrong_or_revoked_token_is_invalid_but_not_an_error()
	{
		let server = TestServer::new();
		let expected = json!({
			"code": 200,
			"message": "Token invalid.",
			"valid": false,
		});

		let response = server
			.send(
				Method::GET,
				PATH,
				&[(
					"authorization",
					"Token 00000000-0000-4000-8000-000000000000",
				)],
				"",
			)
			.await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(response.json(), expected);

		server.revoke_token();

		let response = server
			.send(
				Method::GET,
				PATH,
				&[("authorization", &server.authorization())],
				"",
			)
			.await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(response.json(), expected);
	}

	#[tokio::test]
	async fn a_request_without_a_token_is_a_400()
	{
		let server = TestServer::new();

		for (uri, headers) in [
			(PATH.to_owned(), vec![]),
			(format!("{PATH}?token="), vec![]),
			(PATH.to_owned(), vec![("authorization", "Token")]),
		]
		{
			let response = server.send(Method::GET, &uri, &headers, "").await;

			assert_eq!(response.status, StatusCode::BAD_REQUEST);
			assert_eq!(
				response.json(),
				json!({ "code": 400, "error": "You need to provide an Authorization token." })
			);
		}
	}

	#[tokio::test]
	async fn checking_a_token_counts_as_using_it()
	{
		let server = TestServer::new();

		assert_eq!(server.token_last_used_at(), None);

		server
			.send(
				Method::GET,
				PATH,
				&[("authorization", &server.authorization())],
				"",
			)
			.await;

		assert!(server.token_last_used_at().is_some());
	}

	#[tokio::test]
	async fn a_storage_failure_is_a_500_not_an_invalid_token()
	{
		let server = TestServer::new();

		server.break_database();

		let response = server
			.send(
				Method::GET,
				PATH,
				&[("authorization", &server.authorization())],
				"",
			)
			.await;

		assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
		assert_eq!(response.json()["code"], 500);
		assert_eq!(response.json().get("valid"), None);
	}
}
