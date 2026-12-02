//! Helpers for the tests that need a Last.fm dump: a made-up one in a
//! temporary directory, in the shapes that Last.fm answers with.

use std::fs;
use std::path::Path;

use serde_json::Value;
use serde_json::json;
use tempfile::TempDir;

use crate::lastfm_dump::ListKind;

/// The Last.fm user of the made-up dumps.
pub(crate) const ACCOUNT: &str = "mira-fm";

/// A dump in a temporary directory that is removed with this value.
pub(crate) struct TestDump
{
	directory: TempDir,
}

impl TestDump
{
	/// An empty directory: no lists yet.
	pub(crate) fn new() -> Self
	{
		Self {
			directory: tempfile::tempdir().unwrap(),
		}
	}

	/// The directory of the dump.
	pub(crate) fn path(&self) -> &Path
	{
		self.directory.path()
	}

	/// Writes a whole list as Last.fm pages it: `page_size` items a page,
	/// one page for an empty list, and a list of one item as an object.
	pub(crate) fn write_list(&self, kind: ListKind, items: &[Value], page_size: usize)
	{
		let total = items.len();

		if items.is_empty()
		{
			self.write_page(kind, 1, total, json!([]));

			return;
		}

		for (index, chunk) in items.chunks(page_size).enumerate()
		{
			let page = if chunk.len() == 1
			{
				chunk[0].clone()
			}
			else
			{
				Value::Array(chunk.to_vec())
			};

			self.write_page(kind, index + 1, total, page);
		}
	}

	/// Writes one page file with exactly these numbers and items, whether
	/// they make a whole list or not.
	pub(crate) fn write_page(&self, kind: ListKind, number: usize, total: usize, items: Value)
	{
		let document = json!({
			kind.root: {
				kind.item: items,
				"@attr": {
					"user": ACCOUNT,
					"page": number.to_string(),
					"perPage": "200",
					"totalPages": "1",
					"total": total.to_string(),
				},
			},
		});

		self.write_file(
			kind,
			&format!("page-{number:05}.json"),
			&document.to_string(),
		);
	}

	/// Writes a file into the directory of a list.
	pub(crate) fn write_file(&self, kind: ListKind, name: &str, content: &str)
	{
		let directory = self.path().join(kind.directory);

		fs::create_dir_all(&directory).unwrap();
		fs::write(directory.join(name), content).unwrap();
	}
}

/// A scrobble in the plain form of the history (`extended=0`). An empty
/// album or id is what Last.fm writes for an unknown one.
pub(crate) fn scrobble(listened_at: i64, artist: &str, track: &str, album: &str) -> Value
{
	json!({
		"artist": { "mbid": "", "#text": artist },
		"streamable": "0",
		"image": [],
		"mbid": "",
		"album": { "mbid": "", "#text": album },
		"name": track,
		"url": "https://www.last.fm/music/made-up",
		"date": { "uts": listened_at.to_string(), "#text": "made up" },
	})
}

/// The track that plays now, as Last.fm puts it in front of the history.
pub(crate) fn playing_now(artist: &str, track: &str) -> Value
{
	json!({
		"artist": { "mbid": "", "#text": artist },
		"mbid": "",
		"album": { "mbid": "", "#text": "" },
		"name": track,
		"@attr": { "nowplaying": "true" },
	})
}

/// A loved track.
pub(crate) fn loved(loved_at: i64, artist: &str, track: &str) -> Value
{
	json!({
		"artist": { "url": "https://www.last.fm/music/made-up", "name": artist, "mbid": "" },
		"date": { "uts": loved_at.to_string(), "#text": "made up" },
		"mbid": "",
		"url": "https://www.last.fm/music/made-up",
		"name": track,
		"streamable": { "fulltrack": "0", "#text": "0" },
	})
}

/// A row of the top of tracks or of albums.
pub(crate) fn top_row(artist: &str, name: &str, playcount: u64) -> Value
{
	json!({
		"artist": { "url": "https://www.last.fm/music/made-up", "name": artist, "mbid": "" },
		"mbid": "",
		"url": "https://www.last.fm/music/made-up",
		"name": name,
		"@attr": { "rank": "1" },
		"playcount": playcount.to_string(),
	})
}

/// A row of the top of artists.
pub(crate) fn top_artist(name: &str, playcount: u64) -> Value
{
	json!({
		"streamable": "0",
		"mbid": "",
		"url": "https://www.last.fm/music/made-up",
		"name": name,
		"@attr": { "rank": "1" },
		"playcount": playcount.to_string(),
	})
}
