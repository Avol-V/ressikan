//! Who a request acts for.

use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::response::Response;
use ressikan_core::Authentication;
use ressikan_core::Timestamp;

use crate::http::AppState;
use crate::http::listenbrainz::error_response;
use crate::http::listenbrainz::storage_failure_response;
use crate::http::state::StorageFailure;

/// The schemes of the `Authorization` header that carry a token.
/// ListenBrainz documents `Token`; some clients send `Bearer`.
const SCHEMES: [&str; 2] = ["Token", "Bearer"];

/// What the `Authorization` header of a request holds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PresentedToken
{
	/// There is no such header.
	Missing,

	/// The header is not `Token <token>` or `Bearer <token>`.
	Malformed,

	/// The token that the header carries.
	Token(String),
}

/// Reads the token from the `Authorization` header.
pub(crate) fn token_from_headers(headers: &HeaderMap) -> PresentedToken
{
	let Some(value) = headers.get(AUTHORIZATION)
	else
	{
		return PresentedToken::Missing;
	};

	let Ok(value) = value.to_str()
	else
	{
		return PresentedToken::Malformed;
	};

	let Some((scheme, token)) = value.trim().split_once(' ')
	else
	{
		return PresentedToken::Malformed;
	};

	let token = token.trim();

	if token.is_empty()
		|| !SCHEMES
			.iter()
			.any(|known| known.eq_ignore_ascii_case(scheme))
	{
		return PresentedToken::Malformed;
	}

	PresentedToken::Token(token.to_owned())
}

/// Why a request is not let in.
#[derive(Debug)]
pub(crate) enum Refusal
{
	/// The request has no `Authorization` header.
	MissingHeader,

	/// The `Authorization` header carries no token.
	MalformedHeader,

	/// No token has this value, or the token is revoked.
	InvalidToken,

	/// The storage could not tell whether the token is valid.
	Storage(StorageFailure),
}

impl Refusal
{
	/// The answer to the client: a 401, or a 500 if it was the storage that
	/// failed. A client pauses on a 401 until its settings change, so a
	/// failure of the server must not look like one.
	pub(crate) fn into_response(self, endpoint: &str) -> Response
	{
		match self
		{
			Self::MissingHeader => error_response(
				StatusCode::UNAUTHORIZED,
				"You need to provide an Authorization header.",
			),
			Self::MalformedHeader => error_response(
				StatusCode::UNAUTHORIZED,
				"Provided Authorization header is invalid.",
			),
			Self::InvalidToken =>
			{
				error_response(StatusCode::UNAUTHORIZED, "Invalid authorization token.")
			},
			Self::Storage(failure) => storage_failure_response(&failure, endpoint),
		}
	}
}

/// Finds the user of a request by its `Authorization` header and records
/// that the token was used.
pub(crate) async fn authenticate(
	state: &AppState,
	headers: &HeaderMap,
	now: Timestamp,
) -> Result<Authentication, Refusal>
{
	let token = match token_from_headers(headers)
	{
		PresentedToken::Token(token) => token,
		PresentedToken::Missing => return Err(Refusal::MissingHeader),
		PresentedToken::Malformed => return Err(Refusal::MalformedHeader),
	};

	state
		.storage(move |database| database.authenticate(&token, now))
		.await
		.map_err(Refusal::Storage)?
		.ok_or(Refusal::InvalidToken)
}

#[cfg(test)]
mod tests
{
	use axum::http::HeaderMap;
	use axum::http::HeaderValue;
	use axum::http::header::AUTHORIZATION;

	use super::PresentedToken;
	use super::token_from_headers;

	/// Headers with the given `Authorization` value.
	fn with_authorization(value: &[u8]) -> HeaderMap
	{
		let mut headers = HeaderMap::new();

		headers.insert(AUTHORIZATION, HeaderValue::from_bytes(value).unwrap());

		headers
	}

	/// The token of an `Authorization` value.
	fn token_of(value: &str) -> PresentedToken
	{
		token_from_headers(&with_authorization(value.as_bytes()))
	}

	#[test]
	fn both_schemes_carry_a_token_in_any_case_of_letters()
	{
		let token = PresentedToken::Token("0d3b6a52-2f0c-4a45-9d4e-6f1f2a3b4c5d".to_owned());

		assert_eq!(
			token_of("Token 0d3b6a52-2f0c-4a45-9d4e-6f1f2a3b4c5d"),
			token
		);
		assert_eq!(
			token_of("token 0d3b6a52-2f0c-4a45-9d4e-6f1f2a3b4c5d"),
			token
		);
		assert_eq!(
			token_of("Bearer 0d3b6a52-2f0c-4a45-9d4e-6f1f2a3b4c5d"),
			token
		);
		assert_eq!(
			token_of("BEARER 0d3b6a52-2f0c-4a45-9d4e-6f1f2a3b4c5d"),
			token
		);
		// Spaces around the parts do not belong to the token.
		assert_eq!(
			token_of("  Token   0d3b6a52-2f0c-4a45-9d4e-6f1f2a3b4c5d  "),
			token
		);
	}

	#[test]
	fn a_missing_header_is_told_apart_from_a_malformed_one()
	{
		assert_eq!(
			token_from_headers(&HeaderMap::new()),
			PresentedToken::Missing
		);

		for value in [
			"",
			"Token",
			"Token ",
			"0d3b6a52-2f0c-4a45-9d4e-6f1f2a3b4c5d",
			"Basic bWlyYTpzZWNyZXQ=",
			"Token0d3b6a52",
		]
		{
			assert_eq!(token_of(value), PresentedToken::Malformed, "{value:?}");
		}

		assert_eq!(
			token_from_headers(&with_authorization(b"Token \xff\xfe")),
			PresentedToken::Malformed
		);
	}
}
