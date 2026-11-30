//! Requests that no route takes.

use axum::extract::Request;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::http::AppState;
use crate::http::listenbrainz;

/// The beginning of the paths of all APIs.
const API_PREFIX: &str = "/apis/";

/// Answers a request to an address that the server does not have.
///
/// Under the API paths the answer has the form of the protocol, because the
/// one who asks is a program; a request to an unknown ListenBrainz endpoint
/// is also recorded, see [`listenbrainz::unknown`].
pub(crate) async fn not_found(State(state): State<AppState>, request: Request) -> Response
{
	let path = request.uri().path();

	if path.starts_with(listenbrainz::PREFIX)
	{
		return listenbrainz::unknown::handle(state, request).await;
	}

	if path.starts_with(API_PREFIX)
	{
		tracing::warn!(method = %request.method(), path, "a request to an unknown API");

		return listenbrainz::error_response(StatusCode::NOT_FOUND, "This API is not implemented.");
	}

	(StatusCode::NOT_FOUND, "Not found\n").into_response()
}

/// Answers a request with a method that the address does not take, for
/// example a `GET` of `submit-listens`.
pub(crate) async fn method_not_allowed(request: Request) -> Response
{
	if request.uri().path().starts_with(API_PREFIX)
	{
		return listenbrainz::error_response(
			StatusCode::METHOD_NOT_ALLOWED,
			"The method is not allowed for this endpoint.",
		);
	}

	(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed\n").into_response()
}

#[cfg(test)]
mod tests
{
	use axum::http::Method;
	use axum::http::StatusCode;
	use serde_json::json;

	use crate::http::testing::TestServer;

	#[tokio::test]
	async fn an_unknown_page_is_a_plain_404()
	{
		let server = TestServer::new();
		let response = server.send(Method::GET, "/no-such-page", &[], "").await;

		assert_eq!(response.status, StatusCode::NOT_FOUND);
		assert_eq!(response.body, "Not found\n");
	}

	#[tokio::test]
	async fn an_unknown_api_is_a_404_in_json()
	{
		let server = TestServer::new();
		let response = server
			.send(
				Method::POST,
				"/apis/audioscrobbler/2.0/",
				&[],
				"method=track.scrobble",
			)
			.await;

		assert_eq!(response.status, StatusCode::NOT_FOUND);
		assert_eq!(
			response.json(),
			json!({ "code": 404, "error": "This API is not implemented." })
		);
		assert_eq!(server.submission_count(), 0);
	}

	#[tokio::test]
	async fn a_wrong_method_is_a_405()
	{
		let server = TestServer::new();

		let response = server
			.send(Method::GET, "/apis/listenbrainz/1/submit-listens", &[], "")
			.await;

		assert_eq!(response.status, StatusCode::METHOD_NOT_ALLOWED);
		assert_eq!(
			response.json(),
			json!({ "code": 405, "error": "The method is not allowed for this endpoint." })
		);

		let response = server.send(Method::POST, "/healthz", &[], "").await;

		assert_eq!(response.status, StatusCode::METHOD_NOT_ALLOWED);
		assert_eq!(response.body, "Method not allowed\n");
	}
}
