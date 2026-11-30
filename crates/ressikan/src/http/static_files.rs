//! `GET /static/…`: the files that the browser loads: styles and scripts.
//!
//! The files live in `crates/ressikan/static/` and are sent exactly as they
//! are there; nothing is built or bundled. A release build carries them
//! inside the binary. A debug build reads them from the disk on every
//! request, so an edit shows up after a reload of the page.
//!
//! Tests of the scripts and type declarations lie next to the scripts, but
//! they are not for the browser and are left out.

use axum::extract::Path;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use axum::http::header::CONTENT_TYPE;
use axum::http::header::ETAG;
use axum::http::header::IF_NONE_MATCH;
use axum::http::header::X_CONTENT_TYPE_OPTIONS;
use axum::response::IntoResponse;
use axum::response::Response;
use rust_embed::RustEmbed;

/// The route of the static files.
pub(crate) const ROUTE: &str = "/static/{*path}";

/// How many bytes of the hash of a file make its entity tag. Sixteen bytes
/// are plenty to tell two versions of one file apart.
const ETAG_HASH_LENGTH: usize = 16;

/// The files of `crates/ressikan/static/`.
#[derive(RustEmbed)]
#[folder = "static/"]
#[exclude = "*.test.js"]
#[exclude = "*.d.ts"]
struct StaticFiles;

/// Sends a static file.
///
/// The browser is told to ask again every time (`no-cache`), and the entity
/// tag lets the answer be a short 304 when the file has not changed. So a
/// new version of the server never leaves old styles or scripts in use.
pub(crate) async fn serve(Path(path): Path<String>, headers: HeaderMap) -> Response
{
	let Some(file) = find(&path)
	else
	{
		return (StatusCode::NOT_FOUND, "Not found\n").into_response();
	};

	let etag = entity_tag(&file.metadata.sha256_hash());
	let Ok(etag_value) = HeaderValue::from_str(&etag)
	else
	{
		// The tag is quotes and hex digits, so this cannot happen.
		return (StatusCode::INTERNAL_SERVER_ERROR, "Internal error\n").into_response();
	};
	let caching = [
		(ETAG, etag_value),
		(CACHE_CONTROL, HeaderValue::from_static("no-cache")),
	];

	if headers
		.get(IF_NONE_MATCH)
		.and_then(|value| value.to_str().ok())
		.is_some_and(|condition| matches_entity_tag(condition, &etag))
	{
		return (StatusCode::NOT_MODIFIED, caching).into_response();
	}

	(
		caching,
		[
			(CONTENT_TYPE, HeaderValue::from_static(content_type(&path))),
			// The declared type is the type; the browser must not guess.
			(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
		],
		file.data,
	)
		.into_response()
}

/// Finds a file by its path inside the static folder.
fn find(path: &str) -> Option<rust_embed::EmbeddedFile>
{
	// A debug build reads from the disk, so a path must not be able to
	// leave the folder.
	let is_plain = path
		.split('/')
		.all(|segment| !segment.is_empty() && segment != "." && segment != "..")
		&& !path.contains('\\');

	if !is_plain
	{
		return None;
	}

	StaticFiles::get(path)
}

/// The entity tag of a file with the given hash of its content.
fn entity_tag(hash: &[u8; 32]) -> String
{
	let mut tag = String::with_capacity(ETAG_HASH_LENGTH * 2 + 2);

	tag.push('"');

	for byte in &hash[..ETAG_HASH_LENGTH]
	{
		tag.push_str(&format!("{byte:02x}"));
	}

	tag.push('"');

	tag
}

/// Whether the condition of an `If-None-Match` header holds for a file with
/// this entity tag: the header lists the tag, or it is `*`.
fn matches_entity_tag(condition: &str, etag: &str) -> bool
{
	condition
		.split(',')
		.map(str::trim)
		// A weak tag matches too: the comparison of `If-None-Match` is weak.
		.map(|candidate| candidate.strip_prefix("W/").unwrap_or(candidate))
		.any(|candidate| candidate == "*" || candidate == etag)
}

/// The media type of a file by the extension of its name.
fn content_type(path: &str) -> &'static str
{
	match path.rsplit_once('.').map(|(_, extension)| extension)
	{
		Some("css") => "text/css; charset=utf-8",
		Some("js") => "text/javascript; charset=utf-8",
		_ => "application/octet-stream",
	}
}

#[cfg(test)]
mod tests
{
	use axum::http::Method;
	use axum::http::StatusCode;

	use super::content_type;
	use super::entity_tag;
	use super::matches_entity_tag;
	use crate::http::testing::TestServer;

	#[test]
	fn the_entity_tag_is_a_quoted_part_of_the_hash()
	{
		let mut hash = [0_u8; 32];

		hash[0] = 0xab;
		hash[15] = 0x01;
		hash[16] = 0xff;

		assert_eq!(entity_tag(&hash), "\"ab000000000000000000000000000001\"");
	}

	#[test]
	fn a_condition_matches_its_tag_in_a_list_or_as_a_star()
	{
		assert!(matches_entity_tag("\"abc\"", "\"abc\""));
		assert!(matches_entity_tag("W/\"abc\"", "\"abc\""));
		assert!(matches_entity_tag(
			"\"old\", \"abc\" , \"other\"",
			"\"abc\""
		));
		assert!(matches_entity_tag("*", "\"abc\""));
		assert!(!matches_entity_tag("\"old\"", "\"abc\""));
		assert!(!matches_entity_tag("abc", "\"abc\""));
		assert!(!matches_entity_tag("", "\"abc\""));
	}

	#[test]
	fn the_media_type_follows_the_extension()
	{
		assert_eq!(content_type("css/site.css"), "text/css; charset=utf-8");
		assert_eq!(content_type("js/main.js"), "text/javascript; charset=utf-8");
		assert_eq!(content_type("js/data.bin"), "application/octet-stream");
		assert_eq!(content_type("no-extension"), "application/octet-stream");
	}

	#[tokio::test]
	async fn styles_and_scripts_are_served_with_their_types()
	{
		let server = TestServer::new();

		let styles = server
			.send(Method::GET, "/static/css/site.css", &[], "")
			.await;

		assert_eq!(styles.status, StatusCode::OK);
		assert_eq!(
			styles.header("content-type"),
			Some("text/css; charset=utf-8")
		);
		assert_eq!(styles.header("cache-control"), Some("no-cache"));
		assert_eq!(styles.header("x-content-type-options"), Some("nosniff"));
		assert!(styles.text().contains("light-dark("));

		let script = server
			.send(Method::GET, "/static/js/main.js", &[], "")
			.await;

		assert_eq!(script.status, StatusCode::OK);
		assert_eq!(
			script.header("content-type"),
			Some("text/javascript; charset=utf-8")
		);
		assert!(script.text().contains("localizeTimeElements"));

		// The module that the entry point imports is there too.
		let module = server
			.send(Method::GET, "/static/js/localize-time-elements.js", &[], "")
			.await;

		assert_eq!(module.status, StatusCode::OK);
	}

	#[tokio::test]
	async fn an_unchanged_file_is_answered_with_a_304()
	{
		let server = TestServer::new();

		let first = server
			.send(Method::GET, "/static/css/site.css", &[], "")
			.await;
		let etag = first.header("etag").unwrap().to_owned();

		assert!(etag.starts_with('"') && etag.ends_with('"') && etag.len() == 34);

		let second = server
			.send(
				Method::GET,
				"/static/css/site.css",
				&[("if-none-match", &etag)],
				"",
			)
			.await;

		assert_eq!(second.status, StatusCode::NOT_MODIFIED);
		assert_eq!(second.header("etag"), Some(etag.as_str()));
		assert_eq!(second.header("cache-control"), Some("no-cache"));
		assert!(second.body.is_empty());

		let other = server
			.send(
				Method::GET,
				"/static/css/site.css",
				&[("if-none-match", "\"00000000000000000000000000000000\"")],
				"",
			)
			.await;

		assert_eq!(other.status, StatusCode::OK);
		assert_eq!(other.body, first.body);
	}

	#[tokio::test]
	async fn different_files_have_different_tags()
	{
		let server = TestServer::new();

		let styles = server
			.send(Method::GET, "/static/css/site.css", &[], "")
			.await;
		let script = server
			.send(Method::GET, "/static/js/main.js", &[], "")
			.await;

		assert_ne!(styles.header("etag"), script.header("etag"));
	}

	#[tokio::test]
	async fn what_is_not_for_the_browser_is_not_served()
	{
		let server = TestServer::new();

		for path in [
			"/static/js/format-local-time.test.js",
			"/static/js/localize-time-elements.test.js",
			"/static/js/no-such-file.js",
			"/static/css",
			"/static/css/",
			"/static/",
			"/static/../Cargo.toml",
			"/static/css/../../Cargo.toml",
			"/static/css/..%2F..%2FCargo.toml",
			"/static//css/site.css",
			"/static/css\\site.css",
		]
		{
			let response = server.send(Method::GET, path, &[], "").await;

			assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
		}
	}

	#[tokio::test]
	async fn a_static_file_cannot_be_written()
	{
		let server = TestServer::new();
		let response = server
			.send(Method::POST, "/static/css/site.css", &[], "body {}")
			.await;

		assert_eq!(response.status, StatusCode::METHOD_NOT_ALLOWED);
	}
}
