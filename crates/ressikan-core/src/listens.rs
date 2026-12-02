//! Listens: tracks that were played, as clients described them.
//!
//! A listen is a fact. Its names and ids are stored exactly as they were
//! sent and are never rewritten; the track and the album it points to are
//! derived from the names by the rules of the catalog.
//!
//! A listen is the same listen as a stored one when the user, the second and
//! the track are the same. Sending a listen again adds no row, and that is
//! not an error: a client repeats what it is not sure about. Two different
//! tracks in one second are two listens.

use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::Row;
use rusqlite::TransactionBehavior;
use rusqlite::params;
use rusqlite::types::Type;

use crate::catalog;
use crate::catalog::AlbumId;
use crate::catalog::MbidSource;
use crate::catalog::TrackId;
use crate::database::Database;
use crate::error::StorageError;
use crate::import_runs::ImportRunId;
use crate::import_runs::ImportSource;
use crate::row_id::row_id;
use crate::submissions::SubmissionId;
use crate::timestamp::Timestamp;
use crate::users::UserId;

row_id! {
	/// The id of a listen.
	ListenId
}

/// The columns of a listen for [`read_listen`].
const LISTEN_COLUMNS: &str = "
	id, user_id, listened_at, artist_name, track_name, album_name, album_artist_name,
	recording_mbid, release_mbid, artist_mbids, track_number, duration_ms, additional_info,
	submission_id, submission_item, import_run_id, track_id, album_id";

/// What a client or an import says about one listen.
///
/// Every text is kept as it was sent: it is not trimmed, not normalized and
/// not checked beyond what the storage needs. The names of the artist and
/// of the track must have more than whitespace; whoever builds this value
/// checks that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenFacts
{
	/// When the track began to play.
	pub listened_at: Timestamp,

	/// The name of the artist.
	pub artist_name: String,

	/// The title of the track.
	pub track_name: String,

	/// The title of the album, if the client knows it.
	pub album_name: Option<String>,

	/// The artist of the album, if the client names one apart from the
	/// artist of the track.
	pub album_artist_name: Option<String>,

	/// The MusicBrainz id of the recording.
	pub recording_mbid: Option<String>,

	/// The MusicBrainz id of the release.
	pub release_mbid: Option<String>,

	/// The MusicBrainz ids of the artists.
	pub artist_mbids: Vec<String>,

	/// The number of the track on the album, in the words of the client.
	pub track_number: Option<String>,

	/// The length of the track in milliseconds.
	pub duration_ms: Option<i64>,

	/// `additional_info` of a ListenBrainz listen as compact JSON.
	pub additional_info: Option<String>,
}

/// A stored listen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listen
{
	/// The id of the listen.
	pub id: ListenId,

	/// The user who listened.
	pub user_id: UserId,

	/// What the client said about the listen.
	pub facts: ListenFacts,

	/// The submission that brought the listen, if a client sent it.
	pub submission_id: Option<SubmissionId>,

	/// The position of the listen in that submission, from 0.
	pub submission_item: Option<u32>,

	/// The import that brought the listen, if one did.
	pub import_run_id: Option<ImportRunId>,

	/// The track of the catalog that the names mean.
	pub track_id: TrackId,

	/// The album of the catalog that the names mean, if they name one.
	pub album_id: Option<AlbumId>,
}

/// How the listens of a group were stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListenTally
{
	/// The listens that became new rows.
	pub added: u32,

	/// The listens that were stored already: the same user, second and
	/// track.
	pub repeated: u32,
}

/// Where a listen came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenOrigin
{
	/// An item of a submission of a client.
	Submission
	{
		/// The submission.
		id: SubmissionId,

		/// The position of the listen in the submission, from 0.
		item: u32,
	},

	/// A run of an import.
	Import
	{
		/// The run.
		run: ImportRunId,

		/// What the run reads.
		source: ImportSource,
	},
}

impl ListenOrigin
{
	/// Who vouches for the MusicBrainz ids of a listen of this origin.
	const fn mbid_source(self) -> MbidSource
	{
		match self
		{
			Self::Submission {
				..
			} => MbidSource::Client,
			Self::Import {
				source, ..
			} => source.mbid_source(),
		}
	}
}

/// What became of a listen that was handed to the storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenOutcome
{
	/// The listen is a new row.
	Added(ListenId),

	/// The listen was stored already, as the row with this id.
	Repeated(ListenId),
}

impl Database
{
	/// Stores the listens that a stored submission carries, in the order of
	/// its items, and marks the submission as parsed.
	///
	/// All of it is one transaction: after a failure neither a listen nor
	/// the mark is there. Doing it again adds nothing.
	///
	/// # Errors
	///
	/// Fails if there is no such submission or if the storage fails.
	pub fn record_listens_of_submission(
		&self,
		submission_id: SubmissionId,
		listens: &[ListenFacts],
		parsed_at: Timestamp,
	) -> Result<ListenTally, StorageError>
	{
		let mut connection = self.connection();
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;

		let user_id: UserId = transaction.query_row(
			"SELECT user_id FROM submissions WHERE id = ?1",
			[submission_id],
			|row| row.get(0),
		)?;
		let tally = insert_submitted_listens(&transaction, user_id, submission_id, listens)?;

		transaction.execute(
			"UPDATE submissions SET parsed_at = ?1 WHERE id = ?2",
			params![parsed_at, submission_id],
		)?;
		transaction.commit()?;

		Ok(tally)
	}

	/// The latest listens of a user, the latest first, at most `limit` of
	/// them.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn recent_listens(&self, user_id: UserId, limit: u32) -> Result<Vec<Listen>, StorageError>
	{
		let connection = self.connection();
		let mut statement = connection.prepare(&format!(
			"SELECT {LISTEN_COLUMNS}
			FROM listens
			WHERE user_id = ?1
			ORDER BY listened_at DESC, id DESC
			LIMIT ?2"
		))?;

		let listens = statement
			.query_map(params![user_id, limit], read_listen)?
			.collect::<Result<_, _>>()?;

		Ok(listens)
	}

	/// The listens that a submission brought, in the order of its items.
	///
	/// A listen that repeated a stored one is not among them: it added no
	/// row.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn listens_of_submission(
		&self,
		submission_id: SubmissionId,
	) -> Result<Vec<Listen>, StorageError>
	{
		let connection = self.connection();
		let mut statement = connection.prepare(&format!(
			"SELECT {LISTEN_COLUMNS}
			FROM listens
			WHERE submission_id = ?1
			ORDER BY submission_item"
		))?;

		let listens = statement
			.query_map([submission_id], read_listen)?
			.collect::<Result<_, _>>()?;

		Ok(listens)
	}
}

/// Stores the listens of a submission in the order of its items.
pub(crate) fn insert_submitted_listens(
	connection: &Connection,
	user_id: UserId,
	submission_id: SubmissionId,
	listens: &[ListenFacts],
) -> rusqlite::Result<ListenTally>
{
	let mut tally = ListenTally::default();

	for (index, facts) in listens.iter().enumerate()
	{
		let origin = ListenOrigin::Submission {
			id: submission_id,
			// A submission has at most a thousand items.
			item: u32::try_from(index).unwrap_or(u32::MAX),
		};

		match insert_listen(connection, user_id, facts, origin)?
		{
			ListenOutcome::Added(_) => tally.added += 1,
			ListenOutcome::Repeated(_) => tally.repeated += 1,
		}
	}

	Ok(tally)
}

/// Stores a listen, unless the same listen is stored already, and brings
/// the catalog in step with it.
///
/// It is a part of a transaction of the caller.
pub(crate) fn insert_listen(
	connection: &Connection,
	user_id: UserId,
	facts: &ListenFacts,
	origin: ListenOrigin,
) -> rusqlite::Result<ListenOutcome>
{
	let entries = catalog::resolve_track(connection, &facts.artist_name, &facts.track_name)?;

	// A track that was created just now has no listens yet.
	if !entries.track.created
	{
		let stored = connection
			.prepare_cached(
				"SELECT id FROM listens WHERE user_id = ?1 AND listened_at = ?2 AND track_id = ?3",
			)?
			.query_row(
				params![user_id, facts.listened_at, entries.track.id],
				|row| row.get(0),
			)
			.optional()?;

		if let Some(id) = stored
		{
			return Ok(ListenOutcome::Repeated(id));
		}
	}

	// The album is looked up only now: a repeated listen with another
	// spelling of the album must not leave an album without listens.
	let album = catalog::resolve_album(
		connection,
		&entries.artist,
		facts.album_name.as_deref(),
		facts.album_artist_name.as_deref(),
	)?;

	let artist_mbids = if facts.artist_mbids.is_empty()
	{
		None
	}
	else
	{
		Some(
			serde_json::to_string(&facts.artist_mbids)
				.map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?,
		)
	};
	let (submission_id, submission_item, import_run_id) = match origin
	{
		ListenOrigin::Submission {
			id,
			item,
		} => (Some(id), Some(item), None),
		ListenOrigin::Import {
			run, ..
		} => (None, None, Some(run)),
	};

	connection
		.prepare_cached(
			"INSERT INTO listens (
				user_id, listened_at, artist_name, track_name, album_name, album_artist_name,
				recording_mbid, release_mbid, artist_mbids, track_number, duration_ms,
				additional_info, submission_id, submission_item, import_run_id, track_id, album_id
			)
			VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
		)?
		.execute(params![
			user_id,
			facts.listened_at,
			facts.artist_name,
			facts.track_name,
			facts.album_name,
			facts.album_artist_name,
			facts.recording_mbid,
			facts.release_mbid,
			artist_mbids,
			facts.track_number,
			facts.duration_ms,
			facts.additional_info,
			submission_id,
			submission_item,
			import_run_id,
			entries.track.id,
			album.as_ref().map(|album| album.album.id),
		])?;

	let id = ListenId::new(connection.last_insert_rowid());

	if let Some(recording_mbid) = &facts.recording_mbid
	{
		catalog::link_recording(
			connection,
			entries.track.id,
			recording_mbid,
			origin.mbid_source(),
		)?;
	}

	// A spelling that the catalog does not show may have become the most
	// frequent one with this listen. The spelling that it shows already
	// cannot have lost its place.
	if entries.track.name != facts.track_name
	{
		catalog::refresh_track_name(connection, entries.track.id)?;
	}

	if entries.artist.name != facts.artist_name
	{
		catalog::refresh_artist_name(connection, entries.artist.id)?;
	}

	if let Some(album) = album
	{
		if Some(album.album.name.as_str()) != facts.album_name.as_deref()
		{
			catalog::refresh_album_name(connection, album.album.id)?;
		}

		// The artist of the track is spelled by its tracks, whatever the
		// album artist of the same key looks like.
		if let Some(album_artist) = album.album_artist
			&& album_artist.id != entries.artist.id
			&& Some(album_artist.name.as_str()) != facts.album_artist_name.as_deref()
		{
			catalog::refresh_artist_name(connection, album_artist.id)?;
		}
	}

	Ok(ListenOutcome::Added(id))
}

/// Reads a listen from a row with the columns of [`LISTEN_COLUMNS`].
fn read_listen(row: &Row<'_>) -> rusqlite::Result<Listen>
{
	/// The position of the `artist_mbids` column.
	const ARTIST_MBIDS_COLUMN: usize = 9;

	let artist_mbids: Option<String> = row.get(ARTIST_MBIDS_COLUMN)?;
	let artist_mbids = match artist_mbids
	{
		None => Vec::new(),
		Some(text) => serde_json::from_str(&text).map_err(|error| {
			rusqlite::Error::FromSqlConversionFailure(
				ARTIST_MBIDS_COLUMN,
				Type::Text,
				Box::new(error),
			)
		})?,
	};

	Ok(Listen {
		id: row.get(0)?,
		user_id: row.get(1)?,
		facts: ListenFacts {
			listened_at: row.get(2)?,
			artist_name: row.get(3)?,
			track_name: row.get(4)?,
			album_name: row.get(5)?,
			album_artist_name: row.get(6)?,
			recording_mbid: row.get(7)?,
			release_mbid: row.get(8)?,
			artist_mbids,
			track_number: row.get(10)?,
			duration_ms: row.get(11)?,
			additional_info: row.get(12)?,
		},
		submission_id: row.get(13)?,
		submission_item: row.get(14)?,
		import_run_id: row.get(15)?,
		track_id: row.get(16)?,
		album_id: row.get(17)?,
	})
}

#[cfg(test)]
mod tests
{
	use super::Listen;
	use super::ListenFacts;
	use super::ListenTally;
	use crate::catalog::CatalogSize;
	use crate::catalog::MbidSource;
	use crate::catalog::TrackRecording;
	use crate::database::Database;
	use crate::error::StorageError;
	use crate::msid::recording_msid;
	use crate::name_key::NameKey;
	use crate::submissions::SubmissionId;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;

	/// When the listens of the tests are marked as parsed.
	const PARSED_AT: Timestamp = Timestamp::from_seconds(4_000);

	/// A recording id in the form of MusicBrainz.
	const RECORDING: &str = "5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b";

	/// Another recording id.
	const OTHER_RECORDING: &str = "8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f";

	/// A listen with made-up names and nothing else.
	fn listen(listened_at: i64, artist_name: &str, track_name: &str) -> ListenFacts
	{
		ListenFacts {
			listened_at: Timestamp::from_seconds(listened_at),
			artist_name: artist_name.to_owned(),
			track_name: track_name.to_owned(),
			album_name: None,
			album_artist_name: None,
			recording_mbid: None,
			release_mbid: None,
			artist_mbids: Vec::new(),
			track_number: None,
			duration_ms: None,
			additional_info: None,
		}
	}

	/// The same listen on an album.
	fn on_album(facts: ListenFacts, album_name: &str) -> ListenFacts
	{
		ListenFacts {
			album_name: Some(album_name.to_owned()),
			..facts
		}
	}

	/// The same listen with an album artist.
	fn by_album_artist(facts: ListenFacts, album_artist_name: &str) -> ListenFacts
	{
		ListenFacts {
			album_artist_name: Some(album_artist_name.to_owned()),
			..facts
		}
	}

	/// The same listen with a recording id.
	fn with_recording(facts: ListenFacts, recording_mbid: &str) -> ListenFacts
	{
		ListenFacts {
			recording_mbid: Some(recording_mbid.to_owned()),
			..facts
		}
	}

	/// Stores listens as the items of the submission.
	fn record(
		database: &Database,
		submission_id: SubmissionId,
		listens: &[ListenFacts],
	) -> ListenTally
	{
		database
			.record_listens_of_submission(submission_id, listens, PARSED_AT)
			.unwrap()
	}

	/// The stored listens of the submission.
	fn stored(database: &Database, submission_id: SubmissionId) -> Vec<Listen>
	{
		database.listens_of_submission(submission_id).unwrap()
	}

	/// The size of the catalog as (artists, albums, tracks).
	fn catalog_size(database: &Database) -> (u32, u32, u32)
	{
		let CatalogSize {
			artists,
			albums,
			tracks,
		} = database.catalog_size().unwrap();

		(artists, albums, tracks)
	}

	/// The names that the catalog shows for a stored listen: artist, track,
	/// and the artist and the title of the album.
	fn shown(database: &Database, listen: &Listen) -> (String, String, Option<(String, String)>)
	{
		let track = database.track(listen.track_id).unwrap().unwrap();
		let album = listen
			.album_id
			.map(|id| database.album(id).unwrap().unwrap())
			.map(|album| (album.artist.name, album.name));

		(track.artist.name, track.name, album)
	}

	#[test]
	fn a_listen_is_read_back_as_it_was_sent()
	{
		let test = TestDatabase::new();
		let (user, submission_id) = test.user_with_submission("mira");

		let facts = ListenFacts {
			listened_at: Timestamp::from_seconds(1_796_049_531),
			// Nothing is trimmed or normalized: not the spaces, not the
			// decomposed letter, not the case of the ids.
			artist_name: " The Paper  Lanterns".to_owned(),
			track_name: "Cafe\u{301} at Night (feat. Mira K.)".to_owned(),
			album_name: Some("Low Tide ".to_owned()),
			album_artist_name: Some("Various Artists".to_owned()),
			recording_mbid: Some("5B1F7B0E-6A0D-4A2E-9F0B-2D1C3E4F5A6B".to_owned()),
			release_mbid: Some("not an id at all".to_owned()),
			artist_mbids: vec![
				"1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d".to_owned(),
				"second".to_owned(),
			],
			track_number: Some("3/12".to_owned()),
			duration_ms: Some(215_347),
			additional_info: Some(r#"{"media_player":"MPD","tracknumber":"3/12"}"#.to_owned()),
		};

		let tally = record(test.database(), submission_id, std::slice::from_ref(&facts));

		assert_eq!(
			tally,
			ListenTally {
				added: 1,
				repeated: 0,
			}
		);

		let listens = stored(test.database(), submission_id);

		assert_eq!(listens.len(), 1);
		assert_eq!(listens[0].facts, facts);
		assert_eq!(listens[0].user_id, user.id);
		assert_eq!(listens[0].submission_id, Some(submission_id));
		assert_eq!(listens[0].submission_item, Some(0));
		assert!(listens[0].album_id.is_some());

		// The submission is marked as parsed in the same transaction.
		assert_eq!(
			test.database()
				.submission(submission_id)
				.unwrap()
				.unwrap()
				.parsed_at,
			Some(PARSED_AT)
		);
	}

	#[test]
	fn a_listen_brings_its_artist_track_and_album_into_the_catalog()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		record(
			test.database(),
			submission_id,
			&[on_album(
				listen(1_000, "The Paper Lanterns", "Harbour Lights"),
				"Low Tide",
			)],
		);

		let listens = stored(test.database(), submission_id);
		let track = test.database().track(listens[0].track_id).unwrap().unwrap();

		assert_eq!(catalog_size(test.database()), (1, 1, 1));
		assert_eq!(track.artist.name, "The Paper Lanterns");
		assert_eq!(track.name, "Harbour Lights");
		assert_eq!(
			track.msid,
			recording_msid(
				&NameKey::of("The Paper Lanterns"),
				&NameKey::of("Harbour Lights")
			)
		);
		assert_eq!(
			shown(test.database(), &listens[0]).2,
			Some(("The Paper Lanterns".to_owned(), "Low Tide".to_owned()))
		);
	}

	#[test]
	fn the_items_of_a_submission_keep_their_order()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		// Not in the order of time: a file is sent as it is.
		let listens = [
			listen(3_000, "Les Lanternes", "Marée basse"),
			listen(1_000, "The Paper Lanterns", "Harbour Lights"),
			listen(2_000, "Mira K.", "Ночь"),
		];

		record(test.database(), submission_id, &listens);

		let stored = stored(test.database(), submission_id);

		assert_eq!(
			stored
				.iter()
				.map(|listen| listen.submission_item)
				.collect::<Vec<_>>(),
			[Some(0), Some(1), Some(2)]
		);
		assert_eq!(
			stored
				.into_iter()
				.map(|listen| listen.facts)
				.collect::<Vec<_>>(),
			listens
		);
	}

	#[test]
	fn the_same_listen_again_adds_nothing()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");
		let facts = listen(1_000, "The Paper Lanterns", "Harbour Lights");

		// Twice in one submission, and then the whole submission again.
		let first = record(
			test.database(),
			submission_id,
			&[facts.clone(), facts.clone()],
		);
		let second = record(test.database(), submission_id, &[facts.clone(), facts]);

		assert_eq!(
			first,
			ListenTally {
				added: 1,
				repeated: 1,
			}
		);
		assert_eq!(
			second,
			ListenTally {
				added: 0,
				repeated: 2,
			}
		);
		assert_eq!(stored(test.database(), submission_id).len(), 1);
		assert_eq!(catalog_size(test.database()), (1, 0, 1));
	}

	#[test]
	fn a_listen_with_another_spelling_of_the_same_track_in_the_same_second_is_the_same_listen()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		let tally = record(
			test.database(),
			submission_id,
			&[
				listen(1_000, "The Paper Lanterns", "Harbour Lights"),
				listen(1_000, "the paper lanterns", "HARBOUR  LIGHTS"),
			],
		);

		assert_eq!(
			tally,
			ListenTally {
				added: 1,
				repeated: 1,
			}
		);

		// The listen stays as the first submission gave it.
		let listens = stored(test.database(), submission_id);

		assert_eq!(listens.len(), 1);
		assert_eq!(listens[0].facts.artist_name, "The Paper Lanterns");
	}

	#[test]
	fn two_tracks_in_one_second_are_two_listens()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		let tally = record(
			test.database(),
			submission_id,
			&[
				listen(1_000, "The Paper Lanterns", "Harbour Lights"),
				listen(1_000, "Les Lanternes", "Marée basse"),
			],
		);

		assert_eq!(tally.added, 2);
		assert_eq!(stored(test.database(), submission_id).len(), 2);
	}

	#[test]
	fn the_same_track_at_another_time_or_of_another_user_is_another_listen()
	{
		let test = TestDatabase::new();
		let (_, first_submission) = test.user_with_submission("mira");
		let (_, second_submission) = test.user_with_submission("oleg");
		let facts = listen(1_000, "The Paper Lanterns", "Harbour Lights");

		record(
			test.database(),
			first_submission,
			&[
				facts.clone(),
				listen(1_001, "The Paper Lanterns", "Harbour Lights"),
			],
		);

		let tally = record(test.database(), second_submission, &[facts]);

		assert_eq!(tally.added, 1);
		assert_eq!(stored(test.database(), first_submission).len(), 2);
		assert_eq!(stored(test.database(), second_submission).len(), 1);
		// One track for both users.
		assert_eq!(catalog_size(test.database()), (1, 0, 1));
	}

	#[test]
	fn names_that_differ_in_case_form_and_spaces_are_one_track()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		let listens = [
			listen(1_000, "Caf\u{e9} Noir", "Mar\u{e9}e basse"),
			listen(2_000, "CAFE\u{301} NOIR", "mare\u{301}e BASSE"),
			listen(3_000, " caf\u{e9}  noir ", "Mar\u{e9}e\u{a0}basse"),
		];

		record(test.database(), submission_id, &listens);

		let stored = stored(test.database(), submission_id);

		assert_eq!(catalog_size(test.database()), (1, 0, 1));
		assert_eq!(stored.len(), 3);
		assert!(
			stored
				.iter()
				.all(|listen| listen.track_id == stored[0].track_id)
		);

		// Every listen keeps its own spelling.
		assert_eq!(
			stored
				.into_iter()
				.map(|listen| listen.facts)
				.collect::<Vec<_>>(),
			listens
		);
	}

	#[test]
	fn names_that_only_look_alike_are_different_tracks()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		// The known cases that other servers merge. All carry one recording
		// id, as if a tagger had matched them to one recording.
		let titles = [
			"Harbour Lights",
			"Harbour Lights (feat. Mira K.)",
			"Harbour Lights (Acoustic) (feat. Mira K.)",
			"Harbour Lights - Remastered 2011",
			"Lumiere",
			"Lumi\u{e8}re",
		];
		let listens: Vec<ListenFacts> = titles
			.iter()
			.zip(1_000..)
			.map(|(title, second)| {
				with_recording(listen(second, "The Paper Lanterns", title), RECORDING)
			})
			.collect();

		record(test.database(), submission_id, &listens);

		assert_eq!(catalog_size(test.database()), (1, 0, 6));

		// The id is linked to every one of them, and merges none.
		for listen in stored(test.database(), submission_id)
		{
			assert_eq!(
				test.database().track_recordings(listen.track_id).unwrap(),
				[TrackRecording {
					recording_mbid: RECORDING.to_owned(),
					source: MbidSource::Client,
					listen_count: 1,
				}]
			);
		}
	}

	#[test]
	fn an_artist_with_a_guest_is_another_artist()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		record(
			test.database(),
			submission_id,
			&[
				listen(1_000, "The Paper Lanterns", "Harbour Lights"),
				listen(2_000, "The Paper Lanterns feat. Mira K.", "Harbour Lights"),
				listen(3_000, "Paper Lanterns", "Harbour Lights"),
			],
		);

		assert_eq!(catalog_size(test.database()), (3, 0, 3));
	}

	#[test]
	fn the_album_is_not_a_part_of_the_track()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		record(
			test.database(),
			submission_id,
			&[
				on_album(
					listen(1_000, "The Paper Lanterns", "Harbour Lights"),
					"Low Tide",
				),
				on_album(
					listen(2_000, "The Paper Lanterns", "Harbour Lights"),
					"The Singles",
				),
				listen(3_000, "The Paper Lanterns", "Harbour Lights"),
			],
		);

		let listens = stored(test.database(), submission_id);

		assert_eq!(catalog_size(test.database()), (1, 2, 1));
		assert_eq!(listens[0].track_id, listens[1].track_id);
		assert_eq!(listens[0].track_id, listens[2].track_id);
		assert_ne!(listens[0].album_id, listens[1].album_id);
		assert_eq!(listens[2].album_id, None);
	}

	#[test]
	fn without_an_album_artist_an_album_belongs_to_the_artist_of_the_track()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		record(
			test.database(),
			submission_id,
			&[
				on_album(
					listen(1_000, "The Paper Lanterns", "Harbour Lights"),
					"Night Drive (Soundtrack)",
				),
				on_album(
					listen(2_000, "Les Lanternes", "Marée basse"),
					"Night Drive (Soundtrack)",
				),
			],
		);

		let listens = stored(test.database(), submission_id);

		// The compilation falls apart into one album per artist.
		assert_eq!(catalog_size(test.database()), (2, 2, 2));
		assert_eq!(
			shown(test.database(), &listens[0]).2.unwrap().0,
			"The Paper Lanterns"
		);
		assert_eq!(
			shown(test.database(), &listens[1]).2.unwrap().0,
			"Les Lanternes"
		);
	}

	#[test]
	fn with_an_album_artist_an_album_belongs_to_it()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");
		let compilation = |facts| {
			by_album_artist(
				on_album(facts, "Night Drive (Soundtrack)"),
				"Various Artists",
			)
		};

		record(
			test.database(),
			submission_id,
			&[
				compilation(listen(1_000, "The Paper Lanterns", "Harbour Lights")),
				compilation(listen(2_000, "Les Lanternes", "Marée basse")),
				// The same title without an album artist is another album.
				on_album(
					listen(3_000, "Les Lanternes", "Marée basse"),
					"Night Drive (Soundtrack)",
				),
				// A blank album artist is none.
				by_album_artist(
					on_album(
						listen(4_000, "Les Lanternes", "Marée basse"),
						"Night Drive (Soundtrack)",
					),
					" ",
				),
			],
		);

		let listens = stored(test.database(), submission_id);

		// Two artists of tracks and the album artist.
		assert_eq!(catalog_size(test.database()), (3, 2, 2));
		assert_eq!(listens[0].album_id, listens[1].album_id);
		assert_ne!(listens[1].album_id, listens[2].album_id);
		assert_eq!(listens[2].album_id, listens[3].album_id);
		assert_eq!(
			shown(test.database(), &listens[0]).2,
			Some((
				"Various Artists".to_owned(),
				"Night Drive (Soundtrack)".to_owned()
			))
		);
		assert_eq!(
			shown(test.database(), &listens[2]).2.unwrap().0,
			"Les Lanternes"
		);
	}

	#[test]
	fn a_blank_album_is_no_album()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		record(
			test.database(),
			submission_id,
			&[by_album_artist(
				on_album(listen(1_000, "The Paper Lanterns", "Harbour Lights"), "  "),
				"Various Artists",
			)],
		);

		let listens = stored(test.database(), submission_id);

		assert_eq!(listens[0].album_id, None);
		// The listen still says what was sent.
		assert_eq!(listens[0].facts.album_name.as_deref(), Some("  "));
		// And no artist was made for an album that is not there.
		assert_eq!(catalog_size(test.database()), (1, 0, 1));
	}

	#[test]
	fn a_repeated_listen_leaves_nothing_behind_in_the_catalog()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");
		let facts = listen(1_000, "The Paper Lanterns", "Harbour Lights");

		record(
			test.database(),
			submission_id,
			&[on_album(facts.clone(), "Low Tide")],
		);

		// The same listen as another source describes it: another album and
		// an album artist. It adds no listen, so it must add no album and no
		// artist either.
		let tally = record(
			test.database(),
			submission_id,
			&[by_album_artist(
				on_album(facts, "Low Tide (Deluxe)"),
				"Various Artists",
			)],
		);

		assert_eq!(tally.repeated, 1);
		assert_eq!(catalog_size(test.database()), (1, 1, 1));
		assert_eq!(
			stored(test.database(), submission_id)[0]
				.facts
				.album_name
				.as_deref(),
			Some("Low Tide")
		);
	}

	#[test]
	fn the_most_frequent_spelling_is_shown()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");
		let spelled = |second, artist: &str, track: &str, album: &str| {
			on_album(listen(second, artist, track), album)
		};

		// The first spelling is shown while it is the only one.
		record(
			test.database(),
			submission_id,
			&[spelled(
				1_000,
				"THE PAPER LANTERNS",
				"harbour lights",
				"LOW TIDE",
			)],
		);

		let first = stored(test.database(), submission_id).remove(0);

		assert_eq!(
			shown(test.database(), &first),
			(
				"THE PAPER LANTERNS".to_owned(),
				"harbour lights".to_owned(),
				Some(("THE PAPER LANTERNS".to_owned(), "LOW TIDE".to_owned()))
			)
		);

		// One listen against one: the later one wins.
		record(
			test.database(),
			submission_id,
			&[spelled(
				2_000,
				"The Paper Lanterns",
				"Harbour Lights",
				"Low Tide",
			)],
		);

		assert_eq!(
			shown(test.database(), &first),
			(
				"The Paper Lanterns".to_owned(),
				"Harbour Lights".to_owned(),
				Some(("The Paper Lanterns".to_owned(), "Low Tide".to_owned()))
			)
		);

		// Two against one: the more frequent one wins, although the other
		// is played later.
		record(
			test.database(),
			submission_id,
			&[
				spelled(3_000, "THE PAPER LANTERNS", "harbour lights", "LOW TIDE"),
				spelled(4_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
				spelled(5_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
				spelled(6_000, "THE PAPER LANTERNS", "harbour lights", "LOW TIDE"),
			],
		);

		// Three against three now: the one played last.
		assert_eq!(
			shown(test.database(), &first),
			(
				"THE PAPER LANTERNS".to_owned(),
				"harbour lights".to_owned(),
				Some(("THE PAPER LANTERNS".to_owned(), "LOW TIDE".to_owned()))
			)
		);

		record(
			test.database(),
			submission_id,
			&[spelled(
				500,
				"The Paper Lanterns",
				"Harbour Lights",
				"Low Tide",
			)],
		);

		// Four against three, and the fourth is the oldest of all.
		assert_eq!(
			shown(test.database(), &first),
			(
				"The Paper Lanterns".to_owned(),
				"Harbour Lights".to_owned(),
				Some(("The Paper Lanterns".to_owned(), "Low Tide".to_owned()))
			)
		);
		assert_eq!(catalog_size(test.database()), (1, 1, 1));
	}

	#[test]
	fn an_artist_is_spelled_by_its_tracks_and_not_by_its_albums()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");
		let compilation = |second, album_artist: &str| {
			by_album_artist(
				on_album(
					listen(second, "The Paper Lanterns", "Harbour Lights"),
					"Night Drive",
				),
				album_artist,
			)
		};

		// An artist that has only albums is spelled as the album artist of
		// their listens, by the same rule of the most frequent.
		record(
			test.database(),
			submission_id,
			&[
				compilation(1_000, "VARIOUS ARTISTS"),
				compilation(2_000, "Various Artists"),
				compilation(3_000, "Various Artists"),
			],
		);

		let first = stored(test.database(), submission_id).remove(0);

		assert_eq!(
			shown(test.database(), &first).2.unwrap().0,
			"Various Artists"
		);

		// As soon as the artist has a track of its own, the listens of its
		// tracks spell it, however many albums say otherwise.
		record(
			test.database(),
			submission_id,
			&[listen(4_000, "various artists", "Untitled")],
		);

		assert_eq!(
			shown(test.database(), &first).2.unwrap().0,
			"various artists"
		);

		record(
			test.database(),
			submission_id,
			&[compilation(5_000, "Various Artists")],
		);

		assert_eq!(
			shown(test.database(), &first).2.unwrap().0,
			"various artists"
		);
		assert_eq!(catalog_size(test.database()), (2, 1, 2));
	}

	#[test]
	fn an_album_artist_that_is_the_artist_of_the_track_does_not_respell_it()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		record(
			test.database(),
			submission_id,
			&[
				by_album_artist(
					on_album(
						listen(1_000, "The Paper Lanterns", "Harbour Lights"),
						"Low Tide",
					),
					"THE PAPER LANTERNS",
				),
				by_album_artist(
					on_album(
						listen(2_000, "The Paper Lanterns", "Marée basse"),
						"Low Tide",
					),
					"THE PAPER LANTERNS",
				),
			],
		);

		let listens = stored(test.database(), submission_id);

		assert_eq!(catalog_size(test.database()), (1, 1, 2));
		assert_eq!(listens[0].album_id, listens[1].album_id);
		assert_eq!(
			shown(test.database(), &listens[0]),
			(
				"The Paper Lanterns".to_owned(),
				"Harbour Lights".to_owned(),
				Some(("The Paper Lanterns".to_owned(), "Low Tide".to_owned()))
			)
		);
	}

	#[test]
	fn recording_ids_are_linked_to_the_track_and_counted()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");
		let played = |second, recording_mbid: &str| {
			with_recording(
				listen(second, "The Paper Lanterns", "Harbour Lights"),
				recording_mbid,
			)
		};

		record(
			test.database(),
			submission_id,
			&[
				// A studio and a live recording under one title.
				played(1_000, RECORDING),
				played(2_000, OTHER_RECORDING),
				// The same id in another form is the same id.
				played(3_000, &RECORDING.to_uppercase()),
				played(4_000, &RECORDING.replace('-', "")),
				// What is not an id links nothing.
				played(5_000, "not an id"),
				played(6_000, ""),
				listen(7_000, "The Paper Lanterns", "Harbour Lights"),
				// A repeated listen is not counted twice.
				played(1_000, RECORDING),
			],
		);

		let listens = stored(test.database(), submission_id);

		assert_eq!(catalog_size(test.database()), (1, 0, 1));
		assert_eq!(listens.len(), 7);
		assert_eq!(
			test.database()
				.track_recordings(listens[0].track_id)
				.unwrap(),
			[
				TrackRecording {
					recording_mbid: RECORDING.to_owned(),
					source: MbidSource::Client,
					listen_count: 3,
				},
				TrackRecording {
					recording_mbid: OTHER_RECORDING.to_owned(),
					source: MbidSource::Client,
					listen_count: 1,
				},
			]
		);

		// The listens keep the ids as they were sent.
		assert_eq!(
			listens[2].facts.recording_mbid,
			Some(RECORDING.to_uppercase())
		);
		assert_eq!(
			listens[4].facts.recording_mbid.as_deref(),
			Some("not an id")
		);
		assert_eq!(listens[5].facts.recording_mbid.as_deref(), Some(""));
	}

	#[test]
	fn a_failure_in_the_middle_leaves_nothing_of_the_submission()
	{
		let test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");

		// A name of nothing but whitespace names no artist; the schema
		// refuses it.
		let result = test.database().record_listens_of_submission(
			submission_id,
			&[
				listen(1_000, "The Paper Lanterns", "Harbour Lights"),
				listen(2_000, " ", "Marée basse"),
			],
			PARSED_AT,
		);

		assert!(matches!(result, Err(StorageError::Sqlite(_))));
		assert_eq!(stored(test.database(), submission_id), []);
		assert_eq!(catalog_size(test.database()), (0, 0, 0));
		assert_eq!(
			test.database()
				.submission(submission_id)
				.unwrap()
				.unwrap()
				.parsed_at,
			None
		);
	}

	#[test]
	fn listens_of_an_unknown_submission_are_refused()
	{
		let test = TestDatabase::new();

		let result = test.database().record_listens_of_submission(
			SubmissionId::new(7),
			&[listen(1_000, "The Paper Lanterns", "Harbour Lights")],
			PARSED_AT,
		);

		assert!(matches!(result, Err(StorageError::Sqlite(_))));
		assert_eq!(catalog_size(test.database()), (0, 0, 0));
	}

	#[test]
	fn listens_and_the_catalog_are_there_after_a_restart()
	{
		let mut test = TestDatabase::new();
		let (_, submission_id) = test.user_with_submission("mira");
		let facts = with_recording(
			on_album(
				listen(1_000, "The Paper Lanterns", "Harbour Lights"),
				"Low Tide",
			),
			RECORDING,
		);

		record(test.database(), submission_id, std::slice::from_ref(&facts));

		let before = stored(test.database(), submission_id);

		test.reopen();

		assert_eq!(stored(test.database(), submission_id), before);
		assert_eq!(catalog_size(test.database()), (1, 1, 1));
		// Sent again after the restart, it is still the same listen.
		assert_eq!(record(test.database(), submission_id, &[facts]).repeated, 1);
	}
}
