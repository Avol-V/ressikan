//! A raw dump of a Last.fm account: the answers of the Last.fm API saved as
//! they came, one file per page.
//!
//! ```text
//! <dump>/recent-tracks/page-00001.json …   user.getRecentTracks, newest first
//! <dump>/loved-tracks/page-00001.json …    user.getLovedTracks
//! <dump>/top-tracks/page-00001.json …      user.getTopTracks, period=overall
//! <dump>/top-albums/page-00001.json …      user.getTopAlbums, period=overall
//! <dump>/top-artists/page-00001.json …     user.getTopArtists, period=overall
//! ```
//!
//! The history and the loved tracks are what is imported. The tops are how
//! Last.fm itself groups the same scrobbles into tracks, albums and artists;
//! they are only compared with the result of the import.
//!
//! The JSON of Last.fm has its habits, and this module hides them: a list of
//! one item comes as an object instead of an array, numbers come as strings,
//! a missing value is an empty string, and the track that plays now is put
//! in front of the first page of the history without being a scrobble.

mod check;
mod import;
#[cfg(test)]
pub(crate) mod testing;

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use serde_json::Value;

use crate::error::StorageError;
use crate::name_key::NameKey;
use crate::timestamp::Timestamp;

pub use check::CountDifference;
pub use check::Counted;
pub use check::JoinedRows;
pub use check::LastfmCheckReport;
pub use check::LovedComparison;
pub use check::Respelled;
pub use check::TopComparison;
pub use import::LastfmImportReport;

/// The prefix and the extension of the name of a page file.
const PAGE_FILE_PREFIX: &str = "page-";
const PAGE_FILE_EXTENSION: &str = ".json";

/// Why a dump could not be read or imported.
#[derive(Debug, thiserror::Error)]
pub enum LastfmDumpError
{
	/// A directory or a file of the dump cannot be read.
	#[error("cannot read {}: {source}", path.display())]
	Read
	{
		/// The directory or the file.
		path: PathBuf,
		/// What the system reported.
		source: io::Error,
	},

	/// A file is not what a page of a dump looks like.
	#[error("{} is not a page of a Last.fm dump: {reason}", path.display())]
	Format
	{
		/// The file.
		path: PathBuf,
		/// What is wrong with it.
		reason: String,
	},

	/// Pages are missing, or the list changed while it was dumped. Nothing
	/// of such a dump is imported.
	#[error("the dump is not complete: {0}")]
	Incomplete(String),

	/// The storage failed.
	#[error(transparent)]
	Storage(#[from] StorageError),
}

impl From<rusqlite::Error> for LastfmDumpError
{
	fn from(error: rusqlite::Error) -> Self
	{
		Self::Storage(StorageError::Sqlite(error))
	}
}

/// One list of a dump: where its pages are and how its answers are shaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ListKind
{
	/// The directory of the list inside the dump.
	directory: &'static str,

	/// The key of the answer that holds the list.
	root: &'static str,

	/// The key of the items inside it.
	item: &'static str,
}

/// The history of scrobbles.
pub(crate) const RECENT_TRACKS: ListKind = ListKind {
	directory: "recent-tracks",
	root: "recenttracks",
	item: "track",
};

/// The loved tracks.
pub(crate) const LOVED_TRACKS: ListKind = ListKind {
	directory: "loved-tracks",
	root: "lovedtracks",
	item: "track",
};

/// The order in which the items of a list are visited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order
{
	/// From the first item of the first page to the last item of the last
	/// page.
	AsDumped,

	/// From the last item of the last page to the first item of the first
	/// page. The history and the loved tracks are dumped newest first, so
	/// this is the order of time.
	Reversed,
}

/// What a walk over a list found out about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListSummary
{
	/// The Last.fm user that the list belongs to, if the pages say.
	pub(crate) account: Option<String>,
}

/// One list of a dump, with its page files found.
#[derive(Debug)]
pub(crate) struct DumpList
{
	kind: ListKind,

	/// The page files in the order of their numbers.
	pages: Vec<PathBuf>,
}

impl DumpList
{
	/// Finds the page files of a list.
	///
	/// # Errors
	///
	/// Fails if the directory of the list cannot be read or has no pages.
	pub(crate) fn open(dump: &Path, kind: ListKind) -> Result<Self, LastfmDumpError>
	{
		let directory = dump.join(kind.directory);
		let read_error = |source| LastfmDumpError::Read {
			path: directory.clone(),
			source,
		};
		let mut pages = Vec::new();

		for entry in fs::read_dir(&directory).map_err(read_error)?
		{
			let path = entry.map_err(read_error)?.path();
			let is_page = path
				.file_name()
				.and_then(|name| name.to_str())
				.is_some_and(|name| {
					name.starts_with(PAGE_FILE_PREFIX) && name.ends_with(PAGE_FILE_EXTENSION)
				});

			if is_page
			{
				pages.push(path);
			}
		}

		if pages.is_empty()
		{
			return Err(LastfmDumpError::Incomplete(format!(
				"{} has no pages",
				directory.display()
			)));
		}

		// The numbers are padded with zeros, so the order of the names is
		// the order of the pages; the number inside each page is checked
		// when it is read.
		pages.sort();

		Ok(Self {
			kind,
			pages,
		})
	}

	/// Visits every item of the list and checks that the pages are the
	/// pages of one whole list: numbered from 1 without gaps, agreeing on
	/// the size of the list, and holding as many items as Last.fm reported.
	///
	/// The visitor gets the file of the item and the item, and says whether
	/// the item is one of those that Last.fm counts.
	///
	/// # Errors
	///
	/// Fails if a page cannot be read, is not a page of this list, or if
	/// the list is not whole; also with whatever the visitor fails with.
	pub(crate) fn walk(
		&self,
		order: Order,
		mut visit: impl FnMut(&Path, &Value) -> Result<bool, LastfmDumpError>,
	) -> Result<ListSummary, LastfmDumpError>
	{
		let directory = self.kind.directory;
		let mut reported: Option<u64> = None;
		let mut counted: u64 = 0;
		let mut account = None;

		let indexes: Vec<usize> = match order
		{
			Order::AsDumped => (0..self.pages.len()).collect(),
			Order::Reversed => (0..self.pages.len()).rev().collect(),
		};

		for index in indexes
		{
			let path = &self.pages[index];
			let page = read_page(path, self.kind)?;

			if page.number != u64::try_from(index + 1).unwrap_or(u64::MAX)
			{
				return Err(LastfmDumpError::Incomplete(format!(
					"{} is page {} of the list, and page {} was expected there",
					path.display(),
					page.number,
					index + 1
				)));
			}

			match reported
			{
				None => reported = Some(page.total),
				Some(total) if total != page.total =>
				{
					return Err(LastfmDumpError::Incomplete(format!(
						"{directory}: the list changed while it was dumped, its pages report {total} \
						 and {} items",
						page.total
					)));
				},
				Some(_) =>
				{},
			}

			if account.is_none()
			{
				account = page.account;
			}

			let items: Box<dyn Iterator<Item = &Value>> = match order
			{
				Order::AsDumped => Box::new(page.items.iter()),
				Order::Reversed => Box::new(page.items.iter().rev()),
			};

			for item in items
			{
				if visit(path, item)?
				{
					counted += 1;
				}
			}
		}

		if reported != Some(counted)
		{
			return Err(LastfmDumpError::Incomplete(format!(
				"{directory}: Last.fm reported {} items, and the pages have {counted}",
				reported.unwrap_or(0)
			)));
		}

		Ok(ListSummary {
			account,
		})
	}
}

/// A page of a list as it was read from its file.
struct Page
{
	/// The number of the page, from 1.
	number: u64,

	/// The size of the whole list as Last.fm reported it on this page.
	total: u64,

	/// The Last.fm user that the list belongs to.
	account: Option<String>,

	/// The items of the page.
	items: Vec<Value>,
}

/// Reads and takes apart a page file.
fn read_page(path: &Path, kind: ListKind) -> Result<Page, LastfmDumpError>
{
	let format_error = |reason: String| LastfmDumpError::Format {
		path: path.to_owned(),
		reason,
	};

	let bytes = fs::read(path).map_err(|source| LastfmDumpError::Read {
		path: path.to_owned(),
		source,
	})?;
	let mut document: Value =
		serde_json::from_slice(&bytes).map_err(|error| format_error(format!("{error}")))?;

	let root = document
		.get_mut(kind.root)
		.filter(|root| root.is_object())
		.ok_or_else(|| format_error(format!("it has no object `{}`", kind.root)))?;

	let attributes = root
		.get("@attr")
		.ok_or_else(|| format_error("the list has no `@attr`".to_owned()))?;
	let number = number_of(attributes, "page")
		.ok_or_else(|| format_error("`@attr` has no number `page`".to_owned()))?;
	let total = number_of(attributes, "total")
		.ok_or_else(|| format_error("`@attr` has no number `total`".to_owned()))?;
	let account = text_of(attributes, "user").map(str::to_owned);

	// A list of one item is an object, an empty list may be absent.
	let items = match root.get_mut(kind.item).map(Value::take)
	{
		Some(Value::Array(items)) => items,
		Some(item @ Value::Object(_)) => vec![item],
		Some(Value::Null) | None => Vec::new(),
		Some(_) =>
		{
			return Err(format_error(format!(
				"`{}` is neither a list nor an object",
				kind.item
			)));
		},
	};

	Ok(Page {
		number,
		total,
		account,
		items,
	})
}

/// The text under a key, unless it is absent or empty: Last.fm writes an
/// empty string for what it does not know.
fn text_of<'a>(object: &'a Value, key: &str) -> Option<&'a str>
{
	object
		.get(key)
		.and_then(Value::as_str)
		.filter(|text| !text.is_empty())
}

/// The number under a key: Last.fm writes numbers as strings, but not
/// everywhere.
fn number_of(object: &Value, key: &str) -> Option<u64>
{
	match object.get(key)?
	{
		Value::String(text) => text.parse().ok(),
		Value::Number(number) => number.as_u64(),
		_ => None,
	}
}

/// A name that must be there: a text with more than whitespace.
fn required_name<'a>(name: Option<&'a str>, what: &str) -> Result<&'a str, String>
{
	name.filter(|name| !NameKey::of(name).is_empty())
		.ok_or_else(|| format!("an item has no {what}"))
}

/// The time of an item: `date.uts`, seconds since the Unix epoch.
fn time_of(item: &Value) -> Result<Timestamp, String>
{
	item.get("date")
		.and_then(|date| number_of(date, "uts"))
		.and_then(|seconds| i64::try_from(seconds).ok())
		.filter(|&seconds| seconds > 0)
		.map(Timestamp::from_seconds)
		.ok_or_else(|| "an item has no time (`date.uts`)".to_owned())
}

/// A scrobble of the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scrobble
{
	/// When the track began to play.
	pub(crate) listened_at: Timestamp,

	/// The name of the artist.
	pub(crate) artist_name: String,

	/// The MusicBrainz id of the artist. Only the plain form of the history
	/// (`extended=0`) has it.
	pub(crate) artist_mbid: Option<String>,

	/// The title of the track.
	pub(crate) track_name: String,

	/// The MusicBrainz id that Last.fm gives for the track.
	pub(crate) track_mbid: Option<String>,

	/// The title of the album.
	pub(crate) album_name: Option<String>,

	/// The MusicBrainz id of the album.
	pub(crate) album_mbid: Option<String>,
}

impl Scrobble
{
	/// Reads an item of the history. `None` for the track that plays now:
	/// it stands in the list, but it is not a scrobble.
	///
	/// # Errors
	///
	/// Fails with the reason if the item has no time, no artist or no
	/// title.
	pub(crate) fn read(item: &Value) -> Result<Option<Self>, String>
	{
		let plays_now = item
			.get("@attr")
			.and_then(|attributes| text_of(attributes, "nowplaying"))
			== Some("true");

		if plays_now
		{
			return Ok(None);
		}

		let artist = item.get("artist").unwrap_or(&Value::Null);
		let album = item.get("album").unwrap_or(&Value::Null);
		// The plain form of the history names the artist in `#text`, the
		// extended one in `name`.
		let artist_name = text_of(artist, "#text").or_else(|| text_of(artist, "name"));

		Ok(Some(Self {
			listened_at: time_of(item)?,
			artist_name: required_name(artist_name, "artist")?.to_owned(),
			artist_mbid: text_of(artist, "mbid").map(str::to_owned),
			track_name: required_name(text_of(item, "name"), "title")?.to_owned(),
			track_mbid: text_of(item, "mbid").map(str::to_owned),
			album_name: text_of(album, "#text").map(str::to_owned),
			album_mbid: text_of(album, "mbid").map(str::to_owned),
		}))
	}
}

/// A loved track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LovedTrack
{
	/// When the track was loved.
	pub(crate) loved_at: Timestamp,

	/// The name of the artist.
	pub(crate) artist_name: String,

	/// The title of the track.
	pub(crate) track_name: String,

	/// The MusicBrainz id that Last.fm gives for the track.
	pub(crate) track_mbid: Option<String>,
}

impl LovedTrack
{
	/// Reads an item of the loved tracks.
	///
	/// # Errors
	///
	/// Fails with the reason if the item has no time, no artist or no
	/// title.
	pub(crate) fn read(item: &Value) -> Result<Self, String>
	{
		let artist = item.get("artist").unwrap_or(&Value::Null);

		Ok(Self {
			loved_at: time_of(item)?,
			artist_name: required_name(text_of(artist, "name"), "artist")?.to_owned(),
			track_name: required_name(text_of(item, "name"), "title")?.to_owned(),
			track_mbid: text_of(item, "mbid").map(str::to_owned),
		})
	}
}
