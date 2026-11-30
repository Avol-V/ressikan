//! `GET /`: the home page.
//!
//! For now it only shows that the server receives data: how many requests
//! are stored and when the last one came.

use askama::Template;
use axum::extract::State;
use axum::response::Response;
use ressikan_core::Database;

use crate::http::AppState;
use crate::http::pages::Moment;
use crate::http::pages::render;
use crate::http::pages::unavailable;

/// The data of the home page.
#[derive(Template)]
#[template(path = "home.html")]
struct HomePage
{
	/// The version of the server, for the footer.
	version: &'static str,

	/// How many requests are stored.
	submission_count: u32,

	/// When the last request arrived, if there was one.
	last_received: Option<Moment>,
}

/// Shows the home page.
pub(crate) async fn show(State(state): State<AppState>) -> Response
{
	match state.storage(Database::submission_summary).await
	{
		Ok(summary) => render(&HomePage {
			version: env!("CARGO_PKG_VERSION"),
			submission_count: summary.count,
			last_received: summary.last_received_at.map(Moment::from),
		}),
		Err(failure) =>
		{
			tracing::error!(error = %failure, "cannot read the summary for the home page");

			unavailable()
		},
	}
}

#[cfg(test)]
mod tests
{
	use axum::http::Method;
	use axum::http::StatusCode;

	use crate::http::testing::TestServer;

	/// A valid body for `submit-listens`.
	const LISTEN: &str = r#"{"listen_type":"single","payload":[{"listened_at":1796049531,"track_metadata":{"artist_name":"The Paper Lanterns","track_name":"Harbour Lights"}}]}"#;

	#[tokio::test]
	async fn an_empty_server_says_that_nothing_has_come()
	{
		let server = TestServer::new();
		let response = server.send(Method::GET, "/", &[], "").await;
		let html = response.text();

		assert_eq!(response.status, StatusCode::OK);
		assert_eq!(
			response.header("content-type"),
			Some("text/html; charset=utf-8")
		);
		assert!(html.starts_with("<!DOCTYPE html>\n<html lang=\"en\">"));
		assert!(html.contains("<title>Ressikan</title>"));
		assert!(html.contains("<dd>0</dd>"));
		assert!(html.contains("<dd>nothing yet</dd>"));
		assert!(!html.contains("<time"));
		assert!(html.contains(concat!("<p>Ressikan ", env!("CARGO_PKG_VERSION"), "</p>")));
		assert!(html.contains(r#"<link rel="stylesheet" href="/static/css/site.css">"#));
		assert!(html.contains(r#"<script type="module" src="/static/js/main.js"></script>"#));
	}

	#[tokio::test]
	async fn stored_submissions_are_counted_and_the_last_one_is_dated()
	{
		let server = TestServer::new();

		for _ in 0..3
		{
			server
				.send(
					Method::POST,
					"/apis/listenbrainz/1/submit-listens",
					&[("authorization", &server.authorization())],
					LISTEN,
				)
				.await;
		}

		let html = server.send(Method::GET, "/", &[], "").await.text();
		let last = server.submission(3).received_at.to_rfc3339();

		assert!(html.contains("<dd>3</dd>"));
		assert!(html.contains(&format!(
			r#"<dd><time datetime="{last}" data-local-time>{} {} UTC</time></dd>"#,
			&last[..10],
			&last[11..16],
		)));
		assert!(!html.contains("nothing yet"));
	}

	#[tokio::test]
	async fn a_storage_failure_is_a_500()
	{
		let server = TestServer::new();

		server.break_database();

		let response = server.send(Method::GET, "/", &[], "").await;

		assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
		assert!(!response.text().contains("<html"));
	}
}
