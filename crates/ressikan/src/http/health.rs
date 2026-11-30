//! `GET /healthz`: whether the server can do its work.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use ressikan_core::Database;
use serde_json::json;

use crate::http::AppState;

/// Answers 200 if the database answers, and 503 otherwise.
///
/// This is what a container health check or a monitor polls.
pub(crate) async fn check(State(state): State<AppState>) -> Response
{
	match state.storage(Database::ping).await
	{
		Ok(()) => (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response(),
		Err(failure) =>
		{
			tracing::error!(error = %failure, "the health check cannot read the database");

			(
				StatusCode::SERVICE_UNAVAILABLE,
				Json(json!({ "status": "unavailable" })),
			)
				.into_response()
		},
	}
}

#[cfg(test)]
mod tests
{
	use axum::http::Method;
	use axum::http::StatusCode;
	use serde_json::json;

	use crate::http::testing::TestServer;

	#[tokio::test]
	async fn a_working_server_is_healthy()
	{
		let server = TestServer::new();
		let response = server.send(Method::GET, "/healthz", &[], "").await;

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(response.json(), json!({ "status": "ok" }));
	}

	#[tokio::test]
	async fn a_server_that_cannot_read_its_database_is_not()
	{
		let server = TestServer::new();

		server.break_database();

		let response = server.send(Method::GET, "/healthz", &[], "").await;

		assert_eq!(response.status, StatusCode::SERVICE_UNAVAILABLE);
		assert_eq!(response.json(), json!({ "status": "unavailable" }));
	}
}
