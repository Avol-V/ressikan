//! The catalog: artists, albums, tracks and the MusicBrainz ids linked to
//! tracks.
//!
//! The catalog is derived from the facts (listens and ratings) and holds
//! nothing of its own. This module is the rule of that derivation:
//!
//! - an artist is the key of a name ([`NameKey`]);
//! - a track is an artist and the key of a title; the album is not a part of
//!   it;
//! - an album is the artist of the album and the key of a title. The artist
//!   is the album artist if the fact names one, and the artist of the track
//!   otherwise;
//! - a MusicBrainz recording id that a listen carries is linked to the track
//!   of the listen. The link never creates or merges tracks;
//! - the spelling that a row shows is the most frequent one among the
//!   listens, and the one played later if two are equally frequent.
//!
//! The same rule works in two ways. A new fact is added to the catalog at
//! once, by the functions of this module that take the names of one fact.
//! `Database::rebuild_catalog` empties the catalog and derives it from all
//! facts again; both ways must give the same catalog.

use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::Row;
use rusqlite::params;
use rusqlite::types::FromSql;
use rusqlite::types::FromSqlError;
use rusqlite::types::FromSqlResult;
use rusqlite::types::ToSql;
use rusqlite::types::ToSqlOutput;
use rusqlite::types::Type;
use rusqlite::types::ValueRef;
use uuid::Uuid;

use crate::database::Database;
use crate::error::StorageError;
use crate::error::UnknownName;
use crate::msid::recording_msid;
use crate::name_key::NameKey;
use crate::row_id::row_id;

row_id! {
	/// The id of an artist.
	ArtistId
}

row_id! {
	/// The id of an album.
	AlbumId
}

row_id! {
	/// The id of a track.
	TrackId
}

/// The spelling of a track to show, as an SQL expression for a row of
/// `tracks`: the most frequent spelling among its listens, and the one
/// played later among equally frequent ones. A track that nobody has
/// listened to takes the spelling of its ratings.
pub(crate) const TRACK_NAME_RULE: &str = "coalesce(
	(
		SELECT listens.track_name
		FROM listens
		WHERE listens.track_id = tracks.id
		GROUP BY listens.track_name
		ORDER BY count(*) DESC, max(listens.listened_at) DESC, listens.track_name
		LIMIT 1
	),
	(
		SELECT feedback.track_name
		FROM feedback
		WHERE feedback.track_id = tracks.id
		GROUP BY feedback.track_name
		ORDER BY count(*) DESC, max(feedback.rated_at) DESC, feedback.track_name
		LIMIT 1
	),
	tracks.name
)";

/// The spelling of an artist to show, as an SQL expression for a row of
/// `artists`: the most frequent spelling among the listens of its tracks.
/// An artist that has only albums takes the spelling of the album artist of
/// their listens, and an artist that has only rated tracks the spelling of
/// the ratings.
pub(crate) const ARTIST_NAME_RULE: &str = "coalesce(
	(
		SELECT listens.artist_name
		FROM listens
		JOIN tracks ON tracks.id = listens.track_id
		WHERE tracks.artist_id = artists.id
		GROUP BY listens.artist_name
		ORDER BY count(*) DESC, max(listens.listened_at) DESC, listens.artist_name
		LIMIT 1
	),
	(
		SELECT listens.album_artist_name
		FROM listens
		JOIN albums ON albums.id = listens.album_id
		WHERE albums.artist_id = artists.id AND listens.album_artist_name IS NOT NULL
		GROUP BY listens.album_artist_name
		ORDER BY count(*) DESC, max(listens.listened_at) DESC, listens.album_artist_name
		LIMIT 1
	),
	(
		SELECT feedback.artist_name
		FROM feedback
		JOIN tracks ON tracks.id = feedback.track_id
		WHERE tracks.artist_id = artists.id
		GROUP BY feedback.artist_name
		ORDER BY count(*) DESC, max(feedback.rated_at) DESC, feedback.artist_name
		LIMIT 1
	),
	artists.name
)";

/// The spelling of an album to show, as an SQL expression for a row of
/// `albums`: the most frequent spelling among its listens, and the one
/// played later among equally frequent ones.
pub(crate) const ALBUM_NAME_RULE: &str = "coalesce(
	(
		SELECT listens.album_name
		FROM listens
		WHERE listens.album_id = albums.id
		GROUP BY listens.album_name
		ORDER BY count(*) DESC, max(listens.listened_at) DESC, listens.album_name
		LIMIT 1
	),
	albums.name
)";

/// Who linked a MusicBrainz id to a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MbidSource
{
	/// The id came in a submission of a client, so from the tags of the
	/// file that was played.
	Client,

	/// The id came from an import of Last.fm. Last.fm gives different ids
	/// for one scrobble from one answer to another, so this is a hint.
	Lastfm,
}

impl MbidSource
{
	/// The name of the source as the database stores it.
	#[must_use]
	pub const fn as_str(self) -> &'static str
	{
		match self
		{
			Self::Client => "client",
			Self::Lastfm => "lastfm",
		}
	}

	/// The source with the given stored name.
	#[must_use]
	pub fn from_name(name: &str) -> Option<Self>
	{
		match name
		{
			"client" => Some(Self::Client),
			"lastfm" => Some(Self::Lastfm),
			_ => None,
		}
	}
}

impl ToSql for MbidSource
{
	fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>>
	{
		Ok(ToSqlOutput::from(self.as_str()))
	}
}

impl FromSql for MbidSource
{
	fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self>
	{
		let name = value.as_str()?;

		Self::from_name(name).ok_or_else(|| {
			FromSqlError::other(UnknownName {
				kind: "source of a MusicBrainz id",
				name: name.to_owned(),
			})
		})
	}
}

/// An artist of the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artist
{
	/// The id of the artist.
	pub id: ArtistId,

	/// The spelling to show.
	pub name: String,
}

/// A track of the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track
{
	/// The id of the track.
	pub id: TrackId,

	/// The artist of the track.
	pub artist: Artist,

	/// The spelling of the title to show.
	pub name: String,

	/// The id of the track for the clients of the ListenBrainz API.
	pub msid: Uuid,
}

/// An album of the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album
{
	/// The id of the album.
	pub id: AlbumId,

	/// The artist of the album: the album artist if listens name one, the
	/// artist of the tracks otherwise.
	pub artist: Artist,

	/// The spelling of the title to show.
	pub name: String,
}

/// A MusicBrainz recording id linked to a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRecording
{
	/// The id, in lower case with hyphens.
	pub recording_mbid: String,

	/// Who linked the id to the track.
	pub source: MbidSource,

	/// How many listens of the track carried the id from this source.
	pub listen_count: u32,
}

/// The size of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogSize
{
	/// The number of artists.
	pub artists: u32,

	/// The number of albums.
	pub albums: u32,

	/// The number of tracks.
	pub tracks: u32,
}

impl Database
{
	/// Reads a track of the catalog.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn track(&self, id: TrackId) -> Result<Option<Track>, StorageError>
	{
		let track = self
			.connection()
			.query_row(
				"SELECT tracks.id, artists.id, artists.name, tracks.name, tracks.msid
				FROM tracks
				JOIN artists ON artists.id = tracks.artist_id
				WHERE tracks.id = ?1",
				[id],
				read_track,
			)
			.optional()?;

		Ok(track)
	}

	/// Reads an album of the catalog.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn album(&self, id: AlbumId) -> Result<Option<Album>, StorageError>
	{
		let album = self
			.connection()
			.query_row(
				"SELECT albums.id, artists.id, artists.name, albums.name
				FROM albums
				JOIN artists ON artists.id = albums.artist_id
				WHERE albums.id = ?1",
				[id],
				|row| {
					Ok(Album {
						id: row.get(0)?,
						artist: Artist {
							id: row.get(1)?,
							name: row.get(2)?,
						},
						name: row.get(3)?,
					})
				},
			)
			.optional()?;

		Ok(album)
	}

	/// The MusicBrainz recording ids linked to a track, the most played
	/// first.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn track_recordings(&self, id: TrackId) -> Result<Vec<TrackRecording>, StorageError>
	{
		let connection = self.connection();
		let mut statement = connection.prepare(
			"SELECT recording_mbid, source, listen_count
			FROM track_recordings
			WHERE track_id = ?1
			ORDER BY listen_count DESC, recording_mbid, source",
		)?;

		let recordings = statement
			.query_map([id], |row| {
				Ok(TrackRecording {
					recording_mbid: row.get(0)?,
					source: row.get(1)?,
					listen_count: row.get(2)?,
				})
			})?
			.collect::<Result<_, _>>()?;

		Ok(recordings)
	}

	/// How many artists, albums and tracks the catalog has.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn catalog_size(&self) -> Result<CatalogSize, StorageError>
	{
		let size = self.connection().query_row(
			"SELECT
				(SELECT count(*) FROM artists),
				(SELECT count(*) FROM albums),
				(SELECT count(*) FROM tracks)",
			[],
			|row| {
				Ok(CatalogSize {
					artists: row.get(0)?,
					albums: row.get(1)?,
					tracks: row.get(2)?,
				})
			},
		)?;

		Ok(size)
	}
}

/// Reads a track from a row with the columns in the order of
/// [`Database::track`].
fn read_track(row: &Row<'_>) -> rusqlite::Result<Track>
{
	/// The position of the `msid` column.
	const MSID_COLUMN: usize = 4;

	let msid: String = row.get(MSID_COLUMN)?;
	let msid = Uuid::try_parse(&msid).map_err(|error| {
		rusqlite::Error::FromSqlConversionFailure(MSID_COLUMN, Type::Text, Box::new(error))
	})?;

	Ok(Track {
		id: row.get(0)?,
		artist: Artist {
			id: row.get(1)?,
			name: row.get(2)?,
		},
		name: row.get(3)?,
		msid,
	})
}

/// A row of the catalog that a fact refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry<Id>
{
	/// The id of the row.
	pub(crate) id: Id,

	/// The spelling that the row shows now.
	pub(crate) name: String,

	/// Whether the row was created for the fact at hand.
	pub(crate) created: bool,
}

/// The artist and the track of a fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackEntries
{
	/// The artist of the track.
	pub(crate) artist: Entry<ArtistId>,

	/// The track.
	pub(crate) track: Entry<TrackId>,
}

/// The album of a fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AlbumEntries
{
	/// The album.
	pub(crate) album: Entry<AlbumId>,

	/// The artist of the album, if the fact names one. Without it the album
	/// belongs to the artist of the track.
	pub(crate) album_artist: Option<Entry<ArtistId>>,
}

/// What the names of a fact say about its album.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AlbumNames<'a>
{
	/// The title of the album as it was sent.
	pub(crate) album_name: &'a str,

	/// The key of the title.
	pub(crate) album_key: NameKey,

	/// The album artist as it was sent, with its key. `None`: the fact names
	/// none, and the album belongs to the artist of the track.
	pub(crate) album_artist: Option<(&'a str, NameKey)>,
}

/// Reads the album out of the names of a fact.
///
/// A title of nothing but whitespace is no album, and an album artist of
/// nothing but whitespace is no album artist.
pub(crate) fn album_names<'a>(
	album_name: Option<&'a str>,
	album_artist_name: Option<&'a str>,
) -> Option<AlbumNames<'a>>
{
	let album_name = album_name?;
	let album_key = NameKey::of(album_name);

	if album_key.is_empty()
	{
		return None;
	}

	let album_artist = album_artist_name
		.map(|name| (name, NameKey::of(name)))
		.filter(|(_, key)| !key.is_empty());

	Some(AlbumNames {
		album_name,
		album_key,
		album_artist,
	})
}

/// Finds the artist and the track that the names of a fact mean, and
/// creates what does not exist yet.
pub(crate) fn resolve_track(
	connection: &Connection,
	artist_name: &str,
	track_name: &str,
) -> rusqlite::Result<TrackEntries>
{
	let artist_key = NameKey::of(artist_name);
	let track_key = NameKey::of(track_name);
	let artist = find_or_create_artist(connection, artist_name, &artist_key)?;

	// A new artist has no tracks to look among.
	let existing = if artist.created
	{
		None
	}
	else
	{
		connection
			.prepare_cached("SELECT id, name FROM tracks WHERE artist_id = ?1 AND name_key = ?2")?
			.query_row(params![artist.id, track_key], |row| {
				Ok(Entry {
					id: row.get(0)?,
					name: row.get(1)?,
					created: false,
				})
			})
			.optional()?
	};

	let track = match existing
	{
		Some(track) => track,
		None =>
		{
			connection
				.prepare_cached(
					"INSERT INTO tracks (artist_id, name, name_key, msid) VALUES (?1, ?2, ?3, ?4)",
				)?
				.execute(params![
					artist.id,
					track_name,
					track_key,
					msid_text(&artist_key, &track_key),
				])?;

			Entry {
				id: TrackId::new(connection.last_insert_rowid()),
				name: track_name.to_owned(),
				created: true,
			}
		},
	};

	Ok(TrackEntries {
		artist,
		track,
	})
}

/// Finds the album that the names of a fact mean, and creates it and its
/// artist if they do not exist yet. `None` if the fact names no album.
pub(crate) fn resolve_album(
	connection: &Connection,
	track_artist: &Entry<ArtistId>,
	album_name: Option<&str>,
	album_artist_name: Option<&str>,
) -> rusqlite::Result<Option<AlbumEntries>>
{
	let Some(names) = album_names(album_name, album_artist_name)
	else
	{
		return Ok(None);
	};

	let album_artist = match &names.album_artist
	{
		Some((name, key)) => Some(find_or_create_artist(connection, name, key)?),
		None => None,
	};
	let owner = album_artist
		.as_ref()
		.map_or(track_artist.id, |artist| artist.id);

	let existing = connection
		.prepare_cached("SELECT id, name FROM albums WHERE artist_id = ?1 AND name_key = ?2")?
		.query_row(params![owner, names.album_key], |row| {
			Ok(Entry {
				id: row.get(0)?,
				name: row.get(1)?,
				created: false,
			})
		})
		.optional()?;

	let album = match existing
	{
		Some(album) => album,
		None =>
		{
			connection
				.prepare_cached(
					"INSERT INTO albums (artist_id, name, name_key) VALUES (?1, ?2, ?3)",
				)?
				.execute(params![owner, names.album_name, names.album_key])?;

			Entry {
				id: AlbumId::new(connection.last_insert_rowid()),
				name: names.album_name.to_owned(),
				created: true,
			}
		},
	};

	Ok(Some(AlbumEntries {
		album,
		album_artist,
	}))
}

/// Finds the artist with the key, and creates it with the given spelling if
/// it does not exist yet.
fn find_or_create_artist(
	connection: &Connection,
	name: &str,
	key: &NameKey,
) -> rusqlite::Result<Entry<ArtistId>>
{
	let existing = connection
		.prepare_cached("SELECT id, name FROM artists WHERE name_key = ?1")?
		.query_row([key], |row| {
			Ok(Entry {
				id: row.get(0)?,
				name: row.get(1)?,
				created: false,
			})
		})
		.optional()?;

	if let Some(artist) = existing
	{
		return Ok(artist);
	}

	connection
		.prepare_cached("INSERT INTO artists (name, name_key) VALUES (?1, ?2)")?
		.execute(params![name, key])?;

	Ok(Entry {
		id: ArtistId::new(connection.last_insert_rowid()),
		name: name.to_owned(),
		created: true,
	})
}

/// The MSID of a track as the database stores it.
pub(crate) fn msid_text(artist_key: &NameKey, track_key: &NameKey) -> String
{
	recording_msid(artist_key, track_key)
		.hyphenated()
		.to_string()
}

/// Sets the spelling of a track by the rule, after a fact with another
/// spelling was added.
pub(crate) fn refresh_track_name(connection: &Connection, id: TrackId) -> rusqlite::Result<()>
{
	connection
		.prepare_cached(&format!(
			"UPDATE tracks SET name = {TRACK_NAME_RULE} WHERE id = ?1"
		))?
		.execute([id])?;

	Ok(())
}

/// Sets the spelling of an artist by the rule, after a fact with another
/// spelling was added.
pub(crate) fn refresh_artist_name(connection: &Connection, id: ArtistId) -> rusqlite::Result<()>
{
	connection
		.prepare_cached(&format!(
			"UPDATE artists SET name = {ARTIST_NAME_RULE} WHERE id = ?1"
		))?
		.execute([id])?;

	Ok(())
}

/// Sets the spelling of an album by the rule, after a fact with another
/// spelling was added.
pub(crate) fn refresh_album_name(connection: &Connection, id: AlbumId) -> rusqlite::Result<()>
{
	connection
		.prepare_cached(&format!(
			"UPDATE albums SET name = {ALBUM_NAME_RULE} WHERE id = ?1"
		))?
		.execute([id])?;

	Ok(())
}

/// Notes that one more listen of the track carried the MusicBrainz
/// recording id.
///
/// A text that is not an id is left alone: it stays on the listen as it was
/// sent, and links nothing.
pub(crate) fn link_recording(
	connection: &Connection,
	track_id: TrackId,
	recording_mbid: &str,
	source: MbidSource,
) -> rusqlite::Result<()>
{
	let Some(recording_mbid) = canonical_mbid(recording_mbid)
	else
	{
		return Ok(());
	};

	connection
		.prepare_cached(
			"INSERT INTO track_recordings (track_id, recording_mbid, source, listen_count)
			VALUES (?1, ?2, ?3, 1)
			ON CONFLICT (track_id, recording_mbid, source)
			DO UPDATE SET listen_count = listen_count + 1",
		)?
		.execute(params![track_id, recording_mbid, source])?;

	Ok(())
}

/// The canonical text of a MusicBrainz id: lower case with hyphens. `None`
/// if the text is not a UUID, or is the UUID of all zeros that some taggers
/// write for "no id".
pub(crate) fn canonical_mbid(text: &str) -> Option<String>
{
	Uuid::try_parse(text.trim())
		.ok()
		.filter(|id| !id.is_nil())
		.map(|id| id.hyphenated().to_string())
}

#[cfg(test)]
mod tests
{
	use super::MbidSource;
	use super::album_names;
	use super::canonical_mbid;

	#[test]
	fn names_of_sources_are_stable()
	{
		for source in [MbidSource::Client, MbidSource::Lastfm]
		{
			assert_eq!(MbidSource::from_name(source.as_str()), Some(source));
		}

		assert_eq!(MbidSource::Client.as_str(), "client");
		assert_eq!(MbidSource::Lastfm.as_str(), "lastfm");
		assert_eq!(MbidSource::from_name("Client"), None);
	}

	#[test]
	fn an_id_is_brought_to_one_form()
	{
		let canonical = Some("5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b".to_owned());

		assert_eq!(
			canonical_mbid("5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b"),
			canonical
		);
		assert_eq!(
			canonical_mbid("5B1F7B0E-6A0D-4A2E-9F0B-2D1C3E4F5A6B"),
			canonical
		);
		assert_eq!(
			canonical_mbid(" 5b1f7b0e6a0d4a2e9f0b2d1c3e4f5a6b "),
			canonical
		);
	}

	#[test]
	fn what_is_not_an_id_links_nothing()
	{
		assert_eq!(canonical_mbid(""), None);
		assert_eq!(canonical_mbid("not an id"), None);
		assert_eq!(canonical_mbid("5b1f7b0e-6a0d-4a2e-9f0b"), None);
		assert_eq!(canonical_mbid("00000000-0000-0000-0000-000000000000"), None);
	}

	#[test]
	fn a_blank_title_is_no_album()
	{
		assert_eq!(album_names(None, None), None);
		assert_eq!(album_names(None, Some("Various Artists")), None);
		assert_eq!(album_names(Some(""), None), None);
		assert_eq!(album_names(Some(" \t"), Some("Various Artists")), None);
	}

	#[test]
	fn a_blank_album_artist_is_no_album_artist()
	{
		let without = album_names(Some("Low Tide"), None).unwrap();

		assert_eq!(without.album_name, "Low Tide");
		assert_eq!(without.album_key.as_str(), "low tide");
		assert_eq!(without.album_artist, None);

		assert_eq!(
			album_names(Some("Low Tide"), Some("  "))
				.unwrap()
				.album_artist,
			None
		);

		let with = album_names(Some("Low Tide"), Some("Various  Artists")).unwrap();
		let (name, key) = with.album_artist.unwrap();

		assert_eq!(name, "Various  Artists");
		assert_eq!(key.as_str(), "various artists");
	}
}
