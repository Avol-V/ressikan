//! Helpers for the tests of the handlers.
//!
//! The tests call the router directly, without a socket, on a database in a
//! temporary directory.

use std::path::PathBuf;

use axum::Router;
use axum::body::Body;
use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use ressikan_core::Database;
use ressikan_core::Listen;
use ressikan_core::Submission;
use ressikan_core::SubmissionId;
use ressikan_core::Timestamp;
use ressikan_core::TokenId;
use ressikan_core::UserId;
use ressikan_core::UserName;
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

use crate::http::AppState;
use crate::http::router;

/// The name of the database file inside the temporary directory.
const FILE_NAME: &str = "ressikan.db";

/// A server on a fresh database with the user `Mira` and one token.
pub(crate) struct TestServer
{
	/// The token of the user, in clear text.
	pub(crate) token: String,

	/// The id of the user.
	pub(crate) user_id: UserId,

	/// The id of the token.
	pub(crate) token_id: TokenId,

	state: AppState,
	router: Router,
	directory: TempDir,
}

/// The answer of the server to a test request.
pub(crate) struct TestResponse
{
	/// The HTTP status.
	pub(crate) status: StatusCode,

	headers: HeaderMap,

	/// The whole body.
	pub(crate) body: Bytes,
}

impl TestResponse
{
	/// The value of a header, if the answer has it.
	pub(crate) fn header(&self, name: &str) -> Option<&str>
	{
		self.headers.get(name).and_then(|value| value.to_str().ok())
	}

	/// The body as text.
	pub(crate) fn text(&self) -> String
	{
		String::from_utf8(self.body.to_vec()).expect("the body of the response is UTF-8")
	}

	/// The body as JSON.
	pub(crate) fn json(&self) -> Value
	{
		serde_json::from_slice(&self.body).expect("the body of the response is JSON")
	}
}

impl TestServer
{
	/// Creates the database, the user, the token and the router.
	pub(crate) fn new() -> Self
	{
		let directory = tempfile::tempdir().unwrap();
		let database = Database::open(&directory.path().join(FILE_NAME)).unwrap();
		let user = database
			.create_user(
				&UserName::parse("Mira").unwrap(),
				Timestamp::from_seconds(1_000),
			)
			.unwrap();
		let created = database
			.create_token(user.id, "test player", Timestamp::from_seconds(2_000))
			.unwrap();
		let state = AppState::new(database);

		Self {
			token: created.secret.expose().to_owned(),
			user_id: user.id,
			token_id: created.token.id,
			router: router(state.clone()),
			state,
			directory,
		}
	}

	/// The value of the `Authorization` header with the token.
	pub(crate) fn authorization(&self) -> String
	{
		format!("Token {}", self.token)
	}

	/// Sends a request to the router and reads the whole answer.
	pub(crate) async fn send(
		&self,
		method: Method,
		uri: &str,
		headers: &[(&str, &str)],
		body: impl Into<Body>,
	) -> TestResponse
	{
		let mut request = Request::builder().method(method).uri(uri);

		for (name, value) in headers
		{
			request = request.header(*name, *value);
		}

		let response = self
			.router
			.clone()
			.oneshot(request.body(body.into()).unwrap())
			.await
			.unwrap();
		let status = response.status();
		let headers = response.headers().clone();
		let body = axum::body::to_bytes(response.into_body(), usize::MAX)
			.await
			.unwrap();

		TestResponse {
			status,
			headers,
			body,
		}
	}

	/// The number of stored submissions.
	pub(crate) fn submission_count(&self) -> u32
	{
		self.state.database().submission_summary().unwrap().count
	}

	/// The stored submission with the given id.
	pub(crate) fn submission(&self, id: i64) -> Submission
	{
		self.state
			.database()
			.submission(SubmissionId::new(id))
			.unwrap()
			.expect("the submission is stored")
	}

	/// The listens that the submission with the given id brought.
	pub(crate) fn listens_of_submission(&self, id: i64) -> Vec<Listen>
	{
		self.state
			.database()
			.listens_of_submission(SubmissionId::new(id))
			.unwrap()
	}

	/// All listens of the user, the latest first.
	pub(crate) fn listens(&self) -> Vec<Listen>
	{
		self.state
			.database()
			.recent_listens(self.user_id, u32::MAX)
			.unwrap()
	}

	/// When the token was last used.
	pub(crate) fn token_last_used_at(&self) -> Option<Timestamp>
	{
		self.state.database().list_tokens().unwrap()[0].last_used_at
	}

	/// Revokes the token.
	pub(crate) fn revoke_token(&self)
	{
		assert!(
			self.state
				.database()
				.revoke_token(self.token_id, Timestamp::from_seconds(3_000))
				.unwrap()
		);
	}

	/// Makes every write of a submission fail, while tokens can still be
	/// checked: the table is dropped behind the back of the server.
	pub(crate) fn break_submissions(&self)
	{
		self.execute_behind_the_back("DROP TABLE submissions");
	}

	/// Makes every write of a listen fail, while a body can still be
	/// written: the table is dropped behind the back of the server.
	pub(crate) fn break_listens(&self)
	{
		self.execute_behind_the_back("DROP TABLE listens");
	}

	/// Makes every operation on the storage fail.
	pub(crate) fn break_database(&self)
	{
		self.execute_behind_the_back(
			"DROP TABLE submissions; DROP TABLE api_tokens; DROP TABLE users",
		);
	}

	/// Runs SQL on the database file through another connection.
	fn execute_behind_the_back(&self, sql: &str)
	{
		// A plain connection does not enforce foreign keys, so the tables
		// can be dropped in any state.
		rusqlite::Connection::open(self.path())
			.unwrap()
			.execute_batch(sql)
			.unwrap();
	}

	/// The path of the database file.
	fn path(&self) -> PathBuf
	{
		self.directory.path().join(FILE_NAME)
	}
}
