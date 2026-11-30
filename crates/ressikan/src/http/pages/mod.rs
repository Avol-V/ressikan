//! The pages of the web interface.
//!
//! A page is a complete HTML document rendered on the server from an askama
//! template (`crates/ressikan/templates/`). Templates are compiled into the
//! binary, so a mistake in one is a compile error.

pub(crate) mod home;

use askama::Template;
use axum::http::StatusCode;
use axum::response::Html;
use axum::response::IntoResponse;
use axum::response::Response;
use ressikan_core::Timestamp;

/// Renders a template into an HTML answer.
pub(crate) fn render(template: &impl Template) -> Response
{
	match template.render()
	{
		Ok(html) => Html(html).into_response(),
		Err(error) =>
		{
			tracing::error!(%error, "cannot render a page");

			unavailable()
		},
	}
}

/// The answer when a page cannot be shown because of a failure of the
/// server.
pub(crate) fn unavailable() -> Response
{
	(
		StatusCode::INTERNAL_SERVER_ERROR,
		"The page cannot be shown: the server failed. Try again later.\n",
	)
		.into_response()
}

/// A point in time prepared for a `<time>` element.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Moment
{
	/// The value of the `datetime` attribute: the time in the form of
	/// RFC 3339.
	pub(crate) datetime: String,

	/// The text of the element: the time in UTC, to the minute. A script
	/// replaces it with the local time of the reader.
	pub(crate) text: String,
}

impl From<Timestamp> for Moment
{
	fn from(timestamp: Timestamp) -> Self
	{
		let datetime = timestamp.to_rfc3339();
		// `2026-11-30T17:03:48Z` becomes `2026-11-30 17:03 UTC`.
		let text = match (datetime.get(..10), datetime.get(11..16))
		{
			(Some(date), Some(time)) => format!("{date} {time} UTC"),
			// A year of more than four digits; the full form will do.
			_ => datetime.clone(),
		};

		Self {
			datetime,
			text,
		}
	}
}

#[cfg(test)]
mod tests
{
	use ressikan_core::Timestamp;

	use super::Moment;

	#[test]
	fn a_moment_has_a_machine_form_and_a_text_in_utc()
	{
		assert_eq!(
			Moment::from(Timestamp::from_seconds(1_796_058_228)),
			Moment {
				datetime: "2026-11-30T17:03:48Z".to_owned(),
				text: "2026-11-30 17:03 UTC".to_owned(),
			}
		);
	}
}
