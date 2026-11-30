//! Reading the body of a request.

use std::error::Error;

use axum::body::Body;
use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::http::header::CONTENT_LENGTH;
use http_body_util::LengthLimitError;

/// Why the body of a request was not read.
#[derive(Debug)]
pub(crate) enum BodyError
{
	/// The body is larger than the limit.
	TooLarge,

	/// The connection failed before the whole body arrived.
	Unreadable(axum::Error),
}

/// Reads the whole body of a request as bytes, up to a limit.
///
/// A body whose declared length is over the limit is refused before
/// anything is read; a body without a declared length is cut off as soon as
/// it passes the limit.
pub(crate) async fn read_limited(
	body: Body,
	headers: &HeaderMap,
	limit: usize,
) -> Result<Bytes, BodyError>
{
	let declared_length = headers
		.get(CONTENT_LENGTH)
		.and_then(|value| value.to_str().ok())
		.and_then(|value| value.parse::<u64>().ok());

	if declared_length
		.is_some_and(|length| usize::try_from(length).map_or(true, |length| length > limit))
	{
		return Err(BodyError::TooLarge);
	}

	axum::body::to_bytes(body, limit).await.map_err(|error| {
		if is_length_limit(&error)
		{
			BodyError::TooLarge
		}
		else
		{
			BodyError::Unreadable(error)
		}
	})
}

/// Whether reading stopped because the body passed the limit.
fn is_length_limit(error: &axum::Error) -> bool
{
	let mut source = error.source();

	while let Some(current) = source
	{
		if current.is::<LengthLimitError>()
		{
			return true;
		}

		source = current.source();
	}

	false
}

/// The value of a header as text, if there is one.
///
/// Bytes that are not valid UTF-8 are replaced: a header is kept for
/// diagnostics, it is not data.
pub(crate) fn header_text(headers: &HeaderMap, name: axum::http::HeaderName) -> Option<String>
{
	headers
		.get(name)
		.map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
}

#[cfg(test)]
mod tests
{
	use axum::body::Body;
	use axum::http::HeaderMap;
	use axum::http::HeaderValue;
	use axum::http::header::CONTENT_LENGTH;
	use axum::http::header::USER_AGENT;

	use super::BodyError;
	use super::header_text;
	use super::read_limited;

	/// Headers that declare the given length of the body.
	fn with_length(length: &'static str) -> HeaderMap
	{
		let mut headers = HeaderMap::new();

		headers.insert(CONTENT_LENGTH, HeaderValue::from_static(length));

		headers
	}

	#[tokio::test]
	async fn a_body_within_the_limit_is_read_whole()
	{
		assert_eq!(
			read_limited(Body::from("12345"), &with_length("5"), 5)
				.await
				.unwrap(),
			"12345"
		);
		assert_eq!(
			read_limited(Body::empty(), &HeaderMap::new(), 5)
				.await
				.unwrap(),
			""
		);
	}

	#[tokio::test]
	async fn a_declared_length_over_the_limit_is_refused()
	{
		assert!(matches!(
			read_limited(Body::from("123456"), &with_length("6"), 5).await,
			Err(BodyError::TooLarge)
		));
		// The largest length that can be declared; nothing is read.
		assert!(matches!(
			read_limited(Body::empty(), &with_length("18446744073709551615"), 5).await,
			Err(BodyError::TooLarge)
		));
	}

	#[tokio::test]
	async fn the_real_length_counts_whatever_is_declared()
	{
		// No declared length, as with chunked transfer.
		assert!(matches!(
			read_limited(Body::from("123456"), &HeaderMap::new(), 5).await,
			Err(BodyError::TooLarge)
		));
		// A declared length that understates the body.
		assert!(matches!(
			read_limited(Body::from("123456"), &with_length("3"), 5).await,
			Err(BodyError::TooLarge)
		));
		assert_eq!(
			read_limited(Body::from("12345"), &HeaderMap::new(), 5)
				.await
				.unwrap(),
			"12345"
		);
	}

	#[test]
	fn a_header_is_read_as_text()
	{
		let mut headers = HeaderMap::new();

		assert_eq!(header_text(&headers, USER_AGENT), None);

		headers.insert(USER_AGENT, HeaderValue::from_static("test-player/1.0"));

		assert_eq!(
			header_text(&headers, USER_AGENT),
			Some("test-player/1.0".to_owned())
		);

		headers.insert(USER_AGENT, HeaderValue::from_bytes(b"player \xff").unwrap());

		assert_eq!(
			header_text(&headers, USER_AGENT),
			Some("player \u{fffd}".to_owned())
		);
	}
}
