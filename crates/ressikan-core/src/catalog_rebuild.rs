//! Building the catalog again from the facts.
//!
//! The catalog holds nothing of its own, and this is where that is proved
//! and used: the tables of the catalog are emptied and filled again from
//! the listens and the ratings. After a change of the rules (of the key of
//! a name, of the spelling to show, of who owns an album) this brings the
//! catalog in line with them; without such a change it must leave
//! everything as it was, and the report says whether it did.
//!
//! The facts are not touched, except for their pointers into the catalog.
//!
//! A row keeps its id if its key is still there: an artist is known by its
//! key, a track and an album by the key of the artist and their own. So a
//! rebuild without a change of the rules changes no id, and a link to a
//! track stays good.

use std::collections::HashMap;
use std::hash::Hash;

use rusqlite::Connection;
use rusqlite::TransactionBehavior;
use rusqlite::params;

use crate::catalog::ALBUM_NAME_RULE;
use crate::catalog::ARTIST_NAME_RULE;
use crate::catalog::AlbumId;
use crate::catalog::ArtistId;
use crate::catalog::MbidSource;
use crate::catalog::TRACK_NAME_RULE;
use crate::catalog::TrackId;
use crate::catalog::album_names;
use crate::catalog::canonical_mbid;
use crate::catalog::msid_text;
use crate::database::Database;
use crate::error::StorageError;
use crate::import_runs::ImportSource;
use crate::name_key::NameKey;

/// How many listens are read at a time.
const LISTENS_PER_STEP: u32 = 5_000;

/// How one table of the catalog changed in a rebuild.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatalogChange
{
	/// The number of rows before the rebuild.
	pub before: u32,

	/// The number of rows after it.
	pub after: u32,

	/// The rows that the facts need and the catalog did not have.
	pub added: u32,

	/// The rows that no fact needs.
	pub removed: u32,

	/// The rows that stayed with another content: another spelling to show,
	/// another number of listens.
	pub changed: u32,
}

impl CatalogChange
{
	/// Whether the table is as it was.
	#[must_use]
	pub const fn is_none(&self) -> bool
	{
		self.added == 0 && self.removed == 0 && self.changed == 0
	}
}

/// What a rebuild of the catalog did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatalogRebuildReport
{
	/// The number of listens that the catalog was built from.
	pub listens: u32,

	/// The number of ratings that the catalog was built from.
	pub ratings: u32,

	/// How the artists changed.
	pub artists: CatalogChange,

	/// How the albums changed.
	pub albums: CatalogChange,

	/// How the tracks changed.
	pub tracks: CatalogChange,

	/// How the MusicBrainz recording ids linked to tracks changed.
	pub recordings: CatalogChange,

	/// The listens that point to another track or album now.
	pub listens_repointed: u32,

	/// The ratings that point to another track now.
	pub ratings_repointed: u32,
}

impl CatalogRebuildReport
{
	/// Whether the catalog was already what the facts give.
	#[must_use]
	pub const fn is_unchanged(&self) -> bool
	{
		self.artists.is_none()
			&& self.albums.is_none()
			&& self.tracks.is_none()
			&& self.recordings.is_none()
			&& self.listens_repointed == 0
			&& self.ratings_repointed == 0
	}
}

impl Database
{
	/// Empties the catalog and builds it again from the listens and the
	/// ratings.
	///
	/// It is one transaction: after a failure the catalog is as it was.
	///
	/// # Errors
	///
	/// Fails if the storage fails. It also fails if two listens of one user
	/// in one second, or two ratings of one user, which belonged to two
	/// tracks, belong to one track by the present rules: which of them to
	/// keep is not for a rebuild to decide.
	pub fn rebuild_catalog(&self) -> Result<CatalogRebuildReport, StorageError>
	{
		let mut connection = self.connection();
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;

		// The catalog is emptied while facts still point into it; the
		// pointers are good again before the commit, where they are checked.
		transaction.pragma_update(None, "defer_foreign_keys", true)?;

		let before = Snapshot::read(&transaction)?;

		transaction.execute_batch(
			"DELETE FROM track_recordings;
			DELETE FROM tracks;
			DELETE FROM albums;
			DELETE FROM artists;",
		)?;

		let mut builder = Builder::new(&transaction, &before);
		let (listens, listens_repointed) = builder.take_listens()?;
		let (ratings, ratings_repointed) = builder.take_ratings()?;

		builder.write_recordings()?;

		// Every row was created with the spelling of the fact that needed it
		// first; now the rule chooses among all facts.
		transaction.execute_batch(&format!(
			"UPDATE tracks SET name = {TRACK_NAME_RULE};
			UPDATE albums SET name = {ALBUM_NAME_RULE};
			UPDATE artists SET name = {ARTIST_NAME_RULE};"
		))?;

		// The commit checks the pointers by counting what this transaction
		// broke and mended. A pointer that was wrong before it is outside
		// that count, so the tables are checked as they stand as well.
		let dangling: Option<String> = transaction
			.prepare("PRAGMA foreign_key_check")?
			.query_map([], |row| row.get(0))?
			.next()
			.transpose()?;

		if let Some(table) = dangling
		{
			return Err(StorageError::DanglingReference {
				table,
			});
		}

		let after = Snapshot::read(&transaction)?;

		transaction.commit()?;

		Ok(CatalogRebuildReport {
			listens,
			ratings,
			artists: change(&before.artists, &after.artists),
			albums: change(&before.albums, &after.albums),
			tracks: change(&before.tracks, &after.tracks),
			recordings: change(&before.recordings, &after.recordings),
			listens_repointed,
			ratings_repointed,
		})
	}
}

/// The rows of the catalog by what makes each of them what it is.
#[derive(Debug, Default)]
struct Snapshot
{
	/// The key of the name; the id and the spelling.
	artists: HashMap<String, (i64, String)>,

	/// The keys of the artist and of the title; the id and the spelling.
	albums: HashMap<(String, String), (i64, String)>,

	/// The keys of the artist and of the title; the id, the spelling and
	/// the MSID.
	tracks: HashMap<(String, String), (i64, String, String)>,

	/// The id of the track, the recording id and the source; the number of
	/// listens.
	recordings: HashMap<(i64, String, String), u32>,
}

impl Snapshot
{
	/// Reads the catalog as it is.
	fn read(connection: &Connection) -> rusqlite::Result<Self>
	{
		let mut snapshot = Self::default();

		let mut statement = connection.prepare("SELECT name_key, id, name FROM artists")?;
		let mut rows = statement.query([])?;

		while let Some(row) = rows.next()?
		{
			snapshot
				.artists
				.insert(row.get(0)?, (row.get(1)?, row.get(2)?));
		}

		let mut statement = connection.prepare(
			"SELECT artists.name_key, albums.name_key, albums.id, albums.name
			FROM albums
			JOIN artists ON artists.id = albums.artist_id",
		)?;
		let mut rows = statement.query([])?;

		while let Some(row) = rows.next()?
		{
			snapshot
				.albums
				.insert((row.get(0)?, row.get(1)?), (row.get(2)?, row.get(3)?));
		}

		let mut statement = connection.prepare(
			"SELECT artists.name_key, tracks.name_key, tracks.id, tracks.name, tracks.msid
			FROM tracks
			JOIN artists ON artists.id = tracks.artist_id",
		)?;
		let mut rows = statement.query([])?;

		while let Some(row) = rows.next()?
		{
			snapshot.tracks.insert(
				(row.get(0)?, row.get(1)?),
				(row.get(2)?, row.get(3)?, row.get(4)?),
			);
		}

		let mut statement = connection.prepare(
			"SELECT track_id, recording_mbid, source, listen_count FROM track_recordings",
		)?;
		let mut rows = statement.query([])?;

		while let Some(row) = rows.next()?
		{
			snapshot
				.recordings
				.insert((row.get(0)?, row.get(1)?, row.get(2)?), row.get(3)?);
		}

		Ok(snapshot)
	}

	/// The first id that no row of a table had.
	fn next_id<Value>(rows: &HashMap<impl Eq + Hash, Value>, id_of: impl Fn(&Value) -> i64) -> i64
	{
		rows.values().map(id_of).max().unwrap_or(0) + 1
	}
}

/// How a table of the catalog changed between two snapshots of it.
fn change<Key: Eq + Hash, Value: PartialEq>(
	before: &HashMap<Key, Value>,
	after: &HashMap<Key, Value>,
) -> CatalogChange
{
	let count = |rows: usize| u32::try_from(rows).unwrap_or(u32::MAX);

	CatalogChange {
		before: count(before.len()),
		after: count(after.len()),
		added: count(after.keys().filter(|key| !before.contains_key(key)).count()),
		removed: count(before.keys().filter(|key| !after.contains_key(key)).count()),
		changed: count(
			after
				.iter()
				.filter(|(key, value)| before.get(key).is_some_and(|old| old != *value))
				.count(),
		),
	}
}

/// The catalog as it grows while the facts are taken one by one.
struct Builder<'a>
{
	connection: &'a Connection,

	/// The catalog before the rebuild: a row whose key is still there keeps
	/// its id.
	before: &'a Snapshot,

	/// The new rows by their keys.
	artists: HashMap<String, ArtistId>,
	albums: HashMap<(ArtistId, String), AlbumId>,
	tracks: HashMap<(ArtistId, String), TrackId>,

	/// How many listens of a track carried a recording id from a source.
	recordings: HashMap<(TrackId, String, MbidSource), u32>,

	/// The ids for the rows that the catalog did not have. They lie above
	/// every id it had, so that they cannot meet the id of a row that is
	/// still to come back.
	next_artist_id: i64,
	next_album_id: i64,
	next_track_id: i64,
}

impl<'a> Builder<'a>
{
	/// An empty catalog that remembers the ids of the one before.
	fn new(connection: &'a Connection, before: &'a Snapshot) -> Self
	{
		Self {
			connection,
			before,
			artists: HashMap::new(),
			albums: HashMap::new(),
			tracks: HashMap::new(),
			recordings: HashMap::new(),
			next_artist_id: Snapshot::next_id(&before.artists, |(id, _)| *id),
			next_album_id: Snapshot::next_id(&before.albums, |(id, _)| *id),
			next_track_id: Snapshot::next_id(&before.tracks, |(id, ..)| *id),
		}
	}

	/// Takes every listen: finds or creates its track and its album, sets
	/// its pointers and counts its recording id. Returns the number of
	/// listens and how many of them point elsewhere now.
	fn take_listens(&mut self) -> rusqlite::Result<(u32, u32)>
	{
		/// A listen as far as the catalog depends on it.
		struct Row
		{
			id: i64,
			artist_name: String,
			track_name: String,
			album_name: Option<String>,
			album_artist_name: Option<String>,
			recording_mbid: Option<String>,
			import_source: Option<ImportSource>,
			track_id: TrackId,
			album_id: Option<AlbumId>,
		}

		let mut listens = 0;
		let mut repointed = 0;
		let mut last_id = 0;

		// The table is changed while it is read, so it is read in steps and
		// not through one open query.
		loop
		{
			let rows: Vec<Row> = self
				.connection
				.prepare_cached(
					"SELECT
						listens.id, listens.artist_name, listens.track_name, listens.album_name,
						listens.album_artist_name, listens.recording_mbid, import_runs.source,
						listens.track_id, listens.album_id
					FROM listens
					LEFT JOIN import_runs ON import_runs.id = listens.import_run_id
					WHERE listens.id > ?1
					ORDER BY listens.id
					LIMIT ?2",
				)?
				.query_map(params![last_id, LISTENS_PER_STEP], |row| {
					Ok(Row {
						id: row.get(0)?,
						artist_name: row.get(1)?,
						track_name: row.get(2)?,
						album_name: row.get(3)?,
						album_artist_name: row.get(4)?,
						recording_mbid: row.get(5)?,
						import_source: row.get(6)?,
						track_id: row.get(7)?,
						album_id: row.get(8)?,
					})
				})?
				.collect::<Result<_, _>>()?;

			let Some(last) = rows.last()
			else
			{
				break;
			};

			last_id = last.id;

			for row in rows
			{
				let (artist, track_id) = self.track(&row.artist_name, &row.track_name)?;
				let album_id = self.album(
					&artist,
					row.album_name.as_deref(),
					row.album_artist_name.as_deref(),
				)?;

				listens += 1;

				if track_id != row.track_id || album_id != row.album_id
				{
					self.connection
						.prepare_cached(
							"UPDATE listens SET track_id = ?1, album_id = ?2 WHERE id = ?3",
						)?
						.execute(params![track_id, album_id, row.id])?;

					repointed += 1;
				}

				if let Some(recording_mbid) = row.recording_mbid.as_deref().and_then(canonical_mbid)
				{
					// A listen of an import has the ids of its source; any
					// other listen was sent by a client.
					let source = row
						.import_source
						.map_or(MbidSource::Client, ImportSource::mbid_source);

					*self
						.recordings
						.entry((track_id, recording_mbid, source))
						.or_insert(0) += 1;
				}
			}
		}

		Ok((listens, repointed))
	}

	/// Takes every rating: finds or creates its track and sets its pointer.
	/// Returns the number of ratings and how many of them point elsewhere
	/// now.
	fn take_ratings(&mut self) -> rusqlite::Result<(u32, u32)>
	{
		let rows: Vec<(i64, String, String, TrackId)> = self
			.connection
			.prepare("SELECT id, artist_name, track_name, track_id FROM feedback ORDER BY id")?
			.query_map([], |row| {
				Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
			})?
			.collect::<Result<_, _>>()?;

		let mut ratings = 0;
		let mut repointed = 0;

		for (id, artist_name, track_name, stored_track_id) in rows
		{
			let (_, track_id) = self.track(&artist_name, &track_name)?;

			ratings += 1;

			if track_id != stored_track_id
			{
				self.connection
					.prepare_cached("UPDATE feedback SET track_id = ?1 WHERE id = ?2")?
					.execute(params![track_id, id])?;

				repointed += 1;
			}
		}

		Ok((ratings, repointed))
	}

	/// Writes the counted recording ids.
	fn write_recordings(&self) -> rusqlite::Result<()>
	{
		let mut statement = self.connection.prepare(
			"INSERT INTO track_recordings (track_id, recording_mbid, source, listen_count)
			VALUES (?1, ?2, ?3, ?4)",
		)?;

		for ((track_id, recording_mbid, source), listen_count) in &self.recordings
		{
			statement.execute(params![track_id, recording_mbid, source, listen_count])?;
		}

		Ok(())
	}

	/// The artist with this name, created if this is the first fact that
	/// names it.
	fn artist(&mut self, name: &str, key: NameKey) -> rusqlite::Result<Owner>
	{
		if let Some(&id) = self.artists.get(key.as_str())
		{
			return Ok(Owner {
				id,
				key,
			});
		}

		let id = match self.before.artists.get(key.as_str())
		{
			Some((id, _)) => *id,
			None => take_next(&mut self.next_artist_id),
		};

		self.connection
			.prepare_cached("INSERT INTO artists (id, name, name_key) VALUES (?1, ?2, ?3)")?
			.execute(params![id, name, key])?;

		let id = ArtistId::new(id);

		self.artists.insert(key.as_str().to_owned(), id);

		Ok(Owner {
			id,
			key,
		})
	}

	/// The artist and the track with these names, created if this is the
	/// first fact that names them.
	fn track(&mut self, artist_name: &str, track_name: &str) -> rusqlite::Result<(Owner, TrackId)>
	{
		let artist = self.artist(artist_name, NameKey::of(artist_name))?;
		let track_key = NameKey::of(track_name);
		let new_key = (artist.id, track_key.as_str().to_owned());

		if let Some(&id) = self.tracks.get(&new_key)
		{
			return Ok((artist, id));
		}

		let old_key = (
			artist.key.as_str().to_owned(),
			track_key.as_str().to_owned(),
		);
		let id = match self.before.tracks.get(&old_key)
		{
			Some((id, ..)) => *id,
			None => take_next(&mut self.next_track_id),
		};

		self.connection
			.prepare_cached(
				"INSERT INTO tracks (id, artist_id, name, name_key, msid) VALUES (?1, ?2, ?3, ?4, ?5)",
			)?
			.execute(params![
				id,
				artist.id,
				track_name,
				track_key,
				msid_text(&artist.key, &track_key),
			])?;

		let id = TrackId::new(id);

		self.tracks.insert(new_key, id);

		Ok((artist, id))
	}

	/// The album that these names of a fact mean, created with its artist
	/// if this is the first fact that names it. `None` if they name no
	/// album.
	fn album(
		&mut self,
		track_artist: &Owner,
		album_name: Option<&str>,
		album_artist_name: Option<&str>,
	) -> rusqlite::Result<Option<AlbumId>>
	{
		let Some(names) = album_names(album_name, album_artist_name)
		else
		{
			return Ok(None);
		};

		let album_artist = match names.album_artist
		{
			Some((name, key)) => Some(self.artist(name, key)?),
			None => None,
		};
		let owner = album_artist.as_ref().unwrap_or(track_artist);
		let new_key = (owner.id, names.album_key.as_str().to_owned());

		if let Some(&id) = self.albums.get(&new_key)
		{
			return Ok(Some(id));
		}

		let old_key = (
			owner.key.as_str().to_owned(),
			names.album_key.as_str().to_owned(),
		);
		let id = match self.before.albums.get(&old_key)
		{
			Some((id, _)) => *id,
			None => take_next(&mut self.next_album_id),
		};

		self.connection
			.prepare_cached(
				"INSERT INTO albums (id, artist_id, name, name_key) VALUES (?1, ?2, ?3, ?4)",
			)?
			.execute(params![id, owner.id, names.album_name, names.album_key])?;

		let id = AlbumId::new(id);

		self.albums.insert(new_key, id);

		Ok(Some(id))
	}
}

/// An artist of the new catalog with its key at hand: the owner of tracks
/// and albums.
struct Owner
{
	id: ArtistId,
	key: NameKey,
}

/// Takes the next free id of a table.
fn take_next(next_id: &mut i64) -> i64
{
	let id = *next_id;

	*next_id += 1;

	id
}

#[cfg(test)]
mod tests
{
	use rusqlite::Connection;
	use serde_json::Value;
	use serde_json::json;

	use super::CatalogChange;
	use super::CatalogRebuildReport;
	use crate::database::Database;
	use crate::error::StorageError;
	use crate::lastfm_dump::testing::TestDump;
	use crate::lastfm_dump::testing::loved;
	use crate::lastfm_dump::testing::scrobble;
	use crate::listenbrainz::ReceivedListens;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;

	/// A recording id in the form of MusicBrainz.
	const RECORDING: &str = "5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b";

	/// Another recording id.
	const OTHER_RECORDING: &str = "8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f";

	/// An item of a ListenBrainz batch.
	fn item(
		listened_at: i64,
		artist: &str,
		track: &str,
		album: Option<&str>,
		details: Value,
	) -> Value
	{
		json!({
			"listened_at": listened_at,
			"track_metadata": {
				"artist_name": artist,
				"track_name": track,
				"release_name": album,
				"additional_info": details,
			},
		})
	}

	/// A database whose catalog was built fact by fact from a little of
	/// everything: listens of a client and of an import, several spellings
	/// of one name, albums with and without an album artist, recording ids
	/// from both sources, repeated listens, and loved tracks, one of which
	/// was never played.
	fn database_with_facts() -> TestDatabase
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");

		let dump = TestDump::new();
		let mut with_id = scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "Low Tide");

		with_id["mbid"] = json!(RECORDING);

		dump.write_list(
			crate::lastfm_dump::RECENT_TRACKS,
			&[
				scrobble(4_000, "Caf\u{e9} Noir", "Mar\u{e9}e basse", "Night Drive"),
				scrobble(3_000, "THE PAPER LANTERNS", "harbour lights", "LOW TIDE"),
				scrobble(2_000, "Cafe\u{301}  Noir", "Mar\u{e9}e Basse", ""),
				with_id,
			],
			200,
		);
		dump.write_list(
			crate::lastfm_dump::LOVED_TRACKS,
			&[
				loved(4_500, "Mira K.", "Ночь"),
				loved(3_500, "the paper lanterns", "HARBOUR LIGHTS"),
			],
			200,
		);
		test.database()
			.import_lastfm_dump(user.id, dump.path(), Timestamp::from_seconds(9_000))
			.unwrap();

		let compilation = json!({ "release_artist_name": "Various Artists" });
		let body = json!({
			"listen_type": "import",
			"payload": [
				item(5_000, "The Paper Lanterns", "Harbour Lights", Some("Night Drive"), compilation.clone()),
				item(6_000, "Caf\u{e9} Noir", "Mar\u{e9}e basse", Some("Night Drive"), compilation),
				item(7_000, "The Paper Lanterns", "Harbour Lights", Some("Low Tide"), json!({ "recording_mbid": RECORDING })),
				item(8_000, "The Paper Lanterns", "Harbour Lights", Some("Low Tide"), json!({ "recording_mbid": OTHER_RECORDING })),
				item(9_000, "The Paper Lanterns", "Harbour Lights (feat. Mira K.)", None, json!({ "recording_mbid": RECORDING.to_uppercase() })),
				// A listen that the import has brought already.
				item(3_000, "The Paper Lanterns", "Harbour Lights", Some("The Singles"), json!({ "recording_mbid": "not an id" })),
				item(9_500, "various artists", "Untitled", None, json!(null)),
			],
		})
		.to_string();

		test.database()
			.receive_listens(&ReceivedListens {
				received_at: Timestamp::from_seconds(9_600),
				user_id: user.id,
				token_id: created.token.id,
				content_type: None,
				user_agent: None,
				body: body.as_bytes(),
			})
			.unwrap();

		test
	}

	/// The rows that a query gives, each as one text.
	fn rows(connection: &Connection, sql: &str) -> Vec<String>
	{
		connection
			.prepare(sql)
			.unwrap()
			.query_map([], |row| row.get(0))
			.unwrap()
			.collect::<Result<_, _>>()
			.unwrap()
	}

	/// Everything that a rebuild may touch, and the facts that it must not:
	/// every row of the catalog with its id, and every fact with its
	/// pointers.
	fn everything(database: &Database) -> Vec<Vec<String>>
	{
		let connection = database.connection();

		[
			"SELECT id || '|' || name || '|' || name_key FROM artists ORDER BY id",
			"SELECT id || '|' || artist_id || '|' || name || '|' || name_key FROM albums ORDER BY id",
			"SELECT id || '|' || artist_id || '|' || name || '|' || name_key || '|' || msid
			FROM tracks ORDER BY id",
			"SELECT track_id || '|' || recording_mbid || '|' || source || '|' || listen_count
			FROM track_recordings ORDER BY track_id, recording_mbid, source",
			"SELECT
				id || '|' || listened_at || '|' || artist_name || '|' || track_name || '|'
				|| coalesce(album_name, '-') || '|' || coalesce(album_artist_name, '-') || '|'
				|| coalesce(recording_mbid, '-') || '|' || track_id || '|' || coalesce(album_id, '-')
			FROM listens ORDER BY id",
			"SELECT
				id || '|' || rated_at || '|' || artist_name || '|' || track_name || '|' || track_id
			FROM feedback ORDER BY id",
			"SELECT id || '|' || artist_name || '|' || track_name FROM feedback_events ORDER BY id",
		]
		.map(|sql| rows(&connection, sql))
		.to_vec()
	}

	/// A connection to the file that enforces nothing: for spoiling the
	/// catalog behind the back of the storage.
	fn careless_connection(test: &TestDatabase) -> Connection
	{
		let connection = Connection::open(test.path()).unwrap();

		connection
			.pragma_update(None, "foreign_keys", false)
			.unwrap();

		connection
	}

	/// A change of a table by its numbers.
	fn changed(before: u32, after: u32, added: u32, removed: u32, changed: u32) -> CatalogChange
	{
		CatalogChange {
			before,
			after,
			added,
			removed,
			changed,
		}
	}

	#[test]
	fn the_facts_of_the_tests_make_a_catalog_worth_rebuilding()
	{
		let test = database_with_facts();
		let connection = test.database().connection();

		// The artists with the spellings that the rule shows.
		assert_eq!(
			rows(&connection, "SELECT name FROM artists ORDER BY name_key"),
			[
				"Caf\u{e9} Noir",
				"Mira K.",
				"The Paper Lanterns",
				"various artists"
			]
		);
		assert_eq!(
			rows(
				&connection,
				"SELECT artists.name || ' / ' || albums.name
				FROM albums JOIN artists ON artists.id = albums.artist_id
				ORDER BY artists.name_key, albums.name_key"
			),
			[
				"Caf\u{e9} Noir / Night Drive",
				"The Paper Lanterns / Low Tide",
				"various artists / Night Drive",
			]
		);
		assert_eq!(
			rows(
				&connection,
				"SELECT artists.name || ' / ' || tracks.name
				FROM tracks JOIN artists ON artists.id = tracks.artist_id
				ORDER BY artists.name_key, tracks.name_key"
			),
			[
				"Caf\u{e9} Noir / Mar\u{e9}e basse",
				"Mira K. / Ночь",
				"The Paper Lanterns / Harbour Lights",
				"The Paper Lanterns / Harbour Lights (feat. Mira K.)",
				"various artists / Untitled",
			]
		);
		assert_eq!(
			rows(
				&connection,
				"SELECT tracks.name || ' ' || source || ' ' || listen_count
				FROM track_recordings JOIN tracks ON tracks.id = track_id
				ORDER BY tracks.name_key, source, recording_mbid"
			),
			[
				"Harbour Lights client 1",
				"Harbour Lights client 1",
				"Harbour Lights lastfm 1",
				"Harbour Lights (feat. Mira K.) client 1",
			]
		);
		assert_eq!(
			rows(&connection, "SELECT cast(count(*) AS TEXT) FROM listens"),
			["10"]
		);
		assert_eq!(
			rows(&connection, "SELECT cast(count(*) AS TEXT) FROM feedback"),
			["2"]
		);
	}

	#[test]
	fn a_catalog_in_step_with_its_facts_is_rebuilt_into_itself()
	{
		let test = database_with_facts();
		let before = everything(test.database());

		let report = test.database().rebuild_catalog().unwrap();

		assert!(report.is_unchanged(), "{report:?}");
		assert_eq!(
			report,
			CatalogRebuildReport {
				listens: 10,
				ratings: 2,
				artists: changed(4, 4, 0, 0, 0),
				albums: changed(3, 3, 0, 0, 0),
				tracks: changed(5, 5, 0, 0, 0),
				recordings: changed(4, 4, 0, 0, 0),
				listens_repointed: 0,
				ratings_repointed: 0,
			}
		);
		// Not a row and not an id has changed.
		assert_eq!(everything(test.database()), before);

		// And once more, to be sure that a rebuild leaves a catalog that a
		// rebuild accepts.
		assert!(test.database().rebuild_catalog().unwrap().is_unchanged());
		assert_eq!(everything(test.database()), before);
	}

	#[test]
	fn a_spoiled_catalog_is_brought_back_from_the_facts()
	{
		let mut test = database_with_facts();
		let before = everything(test.database());

		test.close();
		careless_connection(&test)
			.execute_batch(
				"-- Spellings that no rule would choose.
				UPDATE artists SET name = 'WRONG' WHERE name_key = 'the paper lanterns';
				UPDATE albums SET name = 'WRONG' WHERE name_key = 'low tide';
				UPDATE tracks SET name = 'WRONG', msid = 'wrong' WHERE name_key = 'harbour lights';
				-- Rows that no fact needs.
				INSERT INTO artists (name, name_key) VALUES ('Nobody', 'nobody');
				INSERT INTO albums (artist_id, name, name_key)
				SELECT id, 'Nothing', 'nothing' FROM artists WHERE name_key = 'nobody';
				INSERT INTO tracks (artist_id, name, name_key, msid)
				SELECT id, 'Never', 'never', 'none' FROM artists WHERE name_key = 'nobody';
				-- Links that are lost, miscounted and made up.
				DELETE FROM track_recordings WHERE source = 'lastfm';
				UPDATE track_recordings SET listen_count = 99 WHERE source = 'client';
				INSERT INTO track_recordings (track_id, recording_mbid, source, listen_count)
				SELECT id, '00000000-0000-4000-8000-000000000001', 'client', 5
				FROM tracks WHERE name_key = 'never';
				-- Facts that point to the wrong rows.
				UPDATE listens
				SET track_id = (SELECT id FROM tracks WHERE name_key = 'never'), album_id = NULL
				WHERE listened_at = 1000;
				UPDATE listens
				SET album_id = (SELECT id FROM albums WHERE name_key = 'nothing')
				WHERE listened_at = 9000;
				UPDATE feedback
				SET track_id = (SELECT id FROM tracks WHERE name_key = 'never')
				WHERE track_name = 'Ночь';",
			)
			.unwrap();
		test.reopen();

		assert_ne!(everything(test.database()), before);

		let report = test.database().rebuild_catalog().unwrap();

		assert!(!report.is_unchanged());
		assert_eq!(
			report,
			CatalogRebuildReport {
				listens: 10,
				ratings: 2,
				artists: changed(5, 4, 0, 1, 1),
				albums: changed(4, 3, 0, 1, 1),
				tracks: changed(6, 5, 0, 1, 1),
				// One link came back, one made-up link is gone, and three
				// are counted again.
				recordings: changed(4, 4, 1, 1, 3),
				listens_repointed: 2,
				ratings_repointed: 1,
			}
		);
		assert_eq!(everything(test.database()), before);
	}

	#[test]
	fn a_row_that_the_catalog_lost_comes_back_and_the_others_keep_their_ids()
	{
		let mut test = database_with_facts();
		let before = everything(test.database());
		let ids = |test: &TestDatabase, table: &str| {
			rows(
				&test.database().connection(),
				&format!("SELECT name_key || '=' || id FROM {table} ORDER BY name_key"),
			)
		};
		let tracks_before = ids(&test, "tracks");
		let artists_before = ids(&test, "artists");

		// A track and an artist vanish; the facts still point at them.
		test.close();
		careless_connection(&test)
			.execute_batch(
				"DELETE FROM tracks WHERE name_key = 'marée basse';
				DELETE FROM artists WHERE name_key = 'mira k.';",
			)
			.unwrap();
		test.reopen();

		let report = test.database().rebuild_catalog().unwrap();

		// The track of the lost artist counts as lost too: without its
		// artist nobody can tell which track the row was.
		assert_eq!(report.tracks, changed(3, 5, 2, 0, 0));
		assert_eq!(report.artists, changed(3, 4, 1, 0, 0));
		assert_eq!(report.listens_repointed, 3);
		assert_eq!(report.ratings_repointed, 1);

		let tracks_after = ids(&test, "tracks");
		let artists_after = ids(&test, "artists");

		// The same rows are there again.
		assert_eq!(tracks_after.len(), tracks_before.len());
		assert_eq!(artists_after.len(), artists_before.len());

		for (before, after) in tracks_before.iter().zip(&tracks_after)
		{
			// The lost rows got ids that no row had, in the order in which
			// the facts asked for them.
			if before.starts_with("marée basse=")
			{
				assert_ne!(before, after);
				assert_eq!(after, "marée basse=6");
			}
			else if before.starts_with("ночь=")
			{
				assert_ne!(before, after);
				assert_eq!(after, "ночь=7");
			}
			else
			{
				assert_eq!(before, after);
			}
		}

		for (before, after) in artists_before.iter().zip(&artists_after)
		{
			if before.starts_with("mira k.=")
			{
				assert_eq!(after, "mira k.=5");
			}
			else
			{
				assert_eq!(before, after);
			}
		}

		// The facts were not touched, apart from their pointers.
		let facts = |everything: &[Vec<String>]| {
			everything[4]
				.iter()
				.map(|listen| listen.rsplitn(3, '|').last().unwrap().to_owned())
				.collect::<Vec<_>>()
		};

		assert_eq!(facts(&everything(test.database())), facts(&before));
		assert_eq!(everything(test.database())[6], before[6]);
	}

	#[test]
	fn a_rebuild_that_fails_leaves_the_catalog_as_it_was()
	{
		let test = database_with_facts();

		// The catalog is spoiled, and the rebuild cannot write the links of
		// recordings.
		test.database()
			.connection()
			.execute_batch(
				"UPDATE artists SET name = 'WRONG';
				CREATE TRIGGER refuse_recordings BEFORE INSERT ON track_recordings
				BEGIN
					SELECT raise(ABORT, 'no links today');
				END;",
			)
			.unwrap();

		let before = everything(test.database());

		assert!(matches!(
			test.database().rebuild_catalog(),
			Err(StorageError::Sqlite(_))
		));
		assert_eq!(everything(test.database()), before);

		// Without the obstacle the rebuild works on the same file.
		test.database()
			.connection()
			.execute_batch("DROP TRIGGER refuse_recordings")
			.unwrap();

		assert_eq!(
			test.database().rebuild_catalog().unwrap().artists,
			changed(4, 4, 0, 0, 4)
		);
	}

	#[test]
	fn an_empty_database_is_rebuilt_into_an_empty_catalog()
	{
		let test = TestDatabase::new();

		assert_eq!(
			test.database().rebuild_catalog().unwrap(),
			CatalogRebuildReport::default()
		);
	}
}
