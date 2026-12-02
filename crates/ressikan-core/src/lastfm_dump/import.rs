//! The import of a Last.fm dump: the history becomes listens, the loved
//! tracks become ratings.
//!
//! The whole import is one transaction. A dump that is not whole (a page is
//! missing, the numbers do not add up) imports nothing at all, so there is
//! no half of a history to explain later. Importing the same dump again
//! adds nothing: a listen is known by the user, the second and the track,
//! and a rating by the user and the track.
//!
//! Last.fm does not return what a client sent in every case: for some
//! tracks the history has the artist as Last.fm corrected it. The import
//! takes the names as the history gives them; the originals cannot be told
//! from the history alone.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::TransactionBehavior;
use rusqlite::params;

use crate::database::Database;
use crate::feedback::FeedbackOutcome;
use crate::feedback::NewFeedback;
use crate::feedback::Score;
use crate::feedback::insert_imported_feedback;
use crate::import_runs::ImportRunId;
use crate::import_runs::ImportSource;
use crate::import_runs::ImportTally;
use crate::lastfm_dump::DumpList;
use crate::lastfm_dump::LOVED_TRACKS;
use crate::lastfm_dump::LastfmDumpError;
use crate::lastfm_dump::LovedTrack;
use crate::lastfm_dump::Order;
use crate::lastfm_dump::RECENT_TRACKS;
use crate::lastfm_dump::Scrobble;
use crate::listens::ListenFacts;
use crate::listens::ListenOrigin;
use crate::listens::ListenOutcome;
use crate::listens::insert_listen;
use crate::name_key::NameKey;
use crate::timestamp::Timestamp;
use crate::users::UserId;

/// What an import of a Last.fm dump did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastfmImportReport
{
	/// The run that the imported facts refer to.
	pub run_id: ImportRunId,

	/// The Last.fm user that the dump belongs to, if its pages say.
	pub account: Option<String>,

	/// How the scrobbles of the history fared.
	pub listens: ImportTally,

	/// How many scrobbles share their second with a scrobble of another
	/// track. They are all kept.
	pub listens_sharing_a_second: u32,

	/// The time of the earliest scrobble of the dump.
	pub first_listened_at: Option<Timestamp>,

	/// The time of the latest scrobble of the dump.
	pub last_listened_at: Option<Timestamp>,

	/// How the loved tracks fared.
	pub loves: ImportTally,
}

impl Database
{
	/// Imports the history and the loved tracks of a Last.fm dump for a
	/// user.
	///
	/// When this returns a report, everything is committed. After an error
	/// the database is as it was.
	///
	/// # Errors
	///
	/// Fails if the dump cannot be read, is not a dump or is not whole, if
	/// there is no such user, or if the storage fails.
	pub fn import_lastfm_dump(
		&self,
		user_id: UserId,
		dump: &Path,
		imported_at: Timestamp,
	) -> Result<LastfmImportReport, LastfmDumpError>
	{
		let history = DumpList::open(dump, RECENT_TRACKS)?;
		let loved = DumpList::open(dump, LOVED_TRACKS)?;

		let mut connection = self.connection();
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;

		// The run is written first, because the facts refer to it; its
		// numbers are filled in at the end.
		transaction.execute(
			"INSERT INTO import_runs (
				user_id, source, imported_at,
				listens_read, listens_added, listens_repeated, listens_known,
				loves_read, loves_added, loves_repeated, loves_known
			)
			VALUES (?1, ?2, ?3, 0, 0, 0, 0, 0, 0, 0, 0)",
			params![user_id, ImportSource::LastfmDump, imported_at],
		)?;

		let run_id = ImportRunId::new(transaction.last_insert_rowid());
		let history = import_history(&transaction, user_id, run_id, &history)?;
		let (loves, loved_account) = import_loved(&transaction, user_id, run_id, &loved)?;
		let account = history.account.or(loved_account);

		transaction.execute(
			"UPDATE import_runs
			SET
				source_account = ?1,
				listens_read = ?2, listens_added = ?3, listens_repeated = ?4, listens_known = ?5,
				loves_read = ?6, loves_added = ?7, loves_repeated = ?8, loves_known = ?9
			WHERE id = ?10",
			params![
				account,
				history.tally.read,
				history.tally.added,
				history.tally.repeated,
				history.tally.known,
				loves.read,
				loves.added,
				loves.repeated,
				loves.known,
				run_id,
			],
		)?;
		transaction.commit()?;

		Ok(LastfmImportReport {
			run_id,
			account,
			listens: history.tally,
			listens_sharing_a_second: history.sharing_a_second,
			first_listened_at: history.first_listened_at,
			last_listened_at: history.last_listened_at,
			loves,
		})
	}
}

/// What the import of the history did.
struct HistoryImport
{
	tally: ImportTally,
	sharing_a_second: u32,
	first_listened_at: Option<Timestamp>,
	last_listened_at: Option<Timestamp>,
	account: Option<String>,
}

/// Stores the scrobbles of the history as listens, the oldest first.
fn import_history(
	connection: &Connection,
	user_id: UserId,
	run_id: ImportRunId,
	history: &DumpList,
) -> Result<HistoryImport, LastfmDumpError>
{
	let origin = ListenOrigin::Import {
		run: run_id,
		source: ImportSource::LastfmDump,
	};
	let mut tally = ImportTally::default();
	// The listens that this run added: a scrobble that meets one of them
	// repeats a scrobble of the dump, and one that meets any other listen
	// was in the database before.
	let mut added = HashSet::new();
	let mut shared_seconds = SharedSeconds::default();
	let mut first_listened_at: Option<Timestamp> = None;
	let mut last_listened_at: Option<Timestamp> = None;

	let summary = history.walk(Order::Reversed, |path, item| {
		let scrobble = Scrobble::read(item).map_err(|reason| LastfmDumpError::Format {
			path: path.to_owned(),
			reason,
		})?;

		// The track that plays now is not a scrobble, and Last.fm does not
		// count it.
		let Some(scrobble) = scrobble
		else
		{
			return Ok(false);
		};

		tally.read += 1;
		shared_seconds.note(&scrobble);
		first_listened_at = Some(first_listened_at.map_or(scrobble.listened_at, |first| {
			first.min(scrobble.listened_at)
		}));
		last_listened_at = Some(
			last_listened_at.map_or(scrobble.listened_at, |last| last.max(scrobble.listened_at)),
		);

		let facts = ListenFacts {
			listened_at: scrobble.listened_at,
			artist_name: scrobble.artist_name,
			track_name: scrobble.track_name,
			album_name: scrobble.album_name,
			// Last.fm does not return the album artist of a scrobble.
			album_artist_name: None,
			recording_mbid: scrobble.track_mbid,
			release_mbid: scrobble.album_mbid,
			artist_mbids: scrobble.artist_mbid.into_iter().collect(),
			track_number: None,
			duration_ms: None,
			additional_info: None,
		};

		match insert_listen(connection, user_id, &facts, origin)?
		{
			ListenOutcome::Added(id) =>
			{
				tally.added += 1;
				added.insert(id);
			},
			ListenOutcome::Repeated(id) if added.contains(&id) => tally.repeated += 1,
			ListenOutcome::Repeated(_) => tally.known += 1,
		}

		Ok(true)
	})?;

	Ok(HistoryImport {
		tally,
		sharing_a_second: shared_seconds.finish(),
		first_listened_at,
		last_listened_at,
		account: summary.account,
	})
}

/// Stores the loved tracks as ratings, the oldest first. Returns the tally
/// and the Last.fm user of the list.
fn import_loved(
	connection: &Connection,
	user_id: UserId,
	run_id: ImportRunId,
	loved: &DumpList,
) -> Result<(ImportTally, Option<String>), LastfmDumpError>
{
	let mut tally = ImportTally::default();
	let mut added = HashSet::new();

	let summary = loved.walk(Order::Reversed, |path, item| {
		let loved_track = LovedTrack::read(item).map_err(|reason| LastfmDumpError::Format {
			path: path.to_owned(),
			reason,
		})?;

		tally.read += 1;

		let feedback = NewFeedback {
			score: Score::Loved,
			rated_at: loved_track.loved_at,
			artist_name: &loved_track.artist_name,
			track_name: &loved_track.track_name,
			recording_mbid: loved_track.track_mbid.as_deref(),
			import_run_id: run_id,
		};

		match insert_imported_feedback(connection, user_id, &feedback)?
		{
			FeedbackOutcome::Added(id) =>
			{
				tally.added += 1;
				added.insert(id);
			},
			FeedbackOutcome::Known(id) if added.contains(&id) => tally.repeated += 1,
			FeedbackOutcome::Known(_) => tally.known += 1,
		}

		Ok(true)
	})?;

	Ok((tally, summary.account))
}

/// Counts the scrobbles that share their second with a scrobble of another
/// track. The scrobbles come in the order of time, so those of one second
/// come one after another.
#[derive(Default)]
struct SharedSeconds
{
	/// The second of the scrobbles seen last.
	second: Option<Timestamp>,

	/// The different tracks of that second, as pairs of keys.
	tracks: Vec<(NameKey, NameKey)>,

	/// The count over the seconds that are closed.
	scrobbles: u32,
}

impl SharedSeconds
{
	/// Takes the next scrobble.
	fn note(&mut self, scrobble: &Scrobble)
	{
		if self.second != Some(scrobble.listened_at)
		{
			self.close_second();
			self.second = Some(scrobble.listened_at);
		}

		let track = (
			NameKey::of(&scrobble.artist_name),
			NameKey::of(&scrobble.track_name),
		);

		if !self.tracks.contains(&track)
		{
			self.tracks.push(track);
		}
	}

	/// The count after the last scrobble.
	fn finish(mut self) -> u32
	{
		self.close_second();

		self.scrobbles
	}

	/// Adds the second seen last to the count, if several tracks share it.
	fn close_second(&mut self)
	{
		if self.tracks.len() > 1
		{
			self.scrobbles += u32::try_from(self.tracks.len()).unwrap_or(u32::MAX);
		}

		self.tracks.clear();
	}
}

#[cfg(test)]
mod tests
{
	use std::path::Path;

	use serde_json::Value;
	use serde_json::json;

	use super::LastfmImportReport;
	use crate::catalog::CatalogSize;
	use crate::catalog::MbidSource;
	use crate::catalog::TrackRecording;
	use crate::database::Database;
	use crate::feedback::Feedback;
	use crate::feedback::Score;
	use crate::import_runs::ImportRun;
	use crate::import_runs::ImportSource;
	use crate::import_runs::ImportTally;
	use crate::lastfm_dump::LOVED_TRACKS;
	use crate::lastfm_dump::LastfmDumpError;
	use crate::lastfm_dump::RECENT_TRACKS;
	use crate::lastfm_dump::testing::ACCOUNT;
	use crate::lastfm_dump::testing::TestDump;
	use crate::lastfm_dump::testing::loved;
	use crate::lastfm_dump::testing::playing_now;
	use crate::lastfm_dump::testing::scrobble;
	use crate::listens::Listen;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;
	use crate::users::User;
	use crate::users::UserId;

	/// When the imports of the tests run.
	const IMPORTED_AT: Timestamp = Timestamp::from_seconds(9_000);

	/// A recording id in the form of MusicBrainz.
	const RECORDING: &str = "5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b";

	/// Writes a history, whole or spoiled, into a dump.
	type WriteHistory<'a> = Box<dyn Fn(&TestDump) + 'a>;

	/// A history of four scrobbles, newest first as Last.fm gives it, and
	/// two loved tracks.
	fn small_dump() -> TestDump
	{
		let dump = TestDump::new();

		dump.write_list(
			RECENT_TRACKS,
			&[
				scrobble(4_000, "Mira K.", "Ночь", "Гавань"),
				scrobble(3_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
				scrobble(2_000, "Les Lanternes", "Marée basse", ""),
				scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
			],
			200,
		);
		dump.write_list(
			LOVED_TRACKS,
			&[
				loved(3_500, "The Paper Lanterns", "Harbour Lights"),
				loved(2_500, "Les Lanternes", "Marée basse"),
			],
			200,
		);

		dump
	}

	/// Imports a dump for a user.
	fn import(database: &Database, user: &User, dump: &Path) -> LastfmImportReport
	{
		database
			.import_lastfm_dump(user.id, dump, IMPORTED_AT)
			.unwrap()
	}

	/// All listens of a user, the oldest first.
	fn listens(database: &Database, user_id: UserId) -> Vec<Listen>
	{
		let mut listens = database.recent_listens(user_id, u32::MAX).unwrap();

		listens.reverse();

		listens
	}

	/// The ratings of a user as (artist, title, time), the oldest first.
	fn loves(database: &Database, user_id: UserId) -> Vec<(String, String, i64)>
	{
		let mut loves: Vec<_> = database
			.feedback_of_user(user_id)
			.unwrap()
			.into_iter()
			.map(|feedback: Feedback| {
				assert_eq!(feedback.score, Score::Loved);

				(
					feedback.artist_name,
					feedback.track_name,
					feedback.rated_at.as_seconds(),
				)
			})
			.collect();

		loves.reverse();

		loves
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

	/// The number of rows of a table.
	fn row_count(database: &Database, table: &str) -> i64
	{
		database
			.connection()
			.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
				row.get(0)
			})
			.unwrap()
	}

	#[test]
	fn the_history_becomes_listens_and_the_loved_tracks_become_ratings()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = small_dump();

		let report = import(test.database(), &user, dump.path());

		assert_eq!(
			report.listens,
			ImportTally {
				read: 4,
				added: 4,
				repeated: 0,
				known: 0,
			}
		);
		assert_eq!(
			report.loves,
			ImportTally {
				read: 2,
				added: 2,
				repeated: 0,
				known: 0,
			}
		);
		assert_eq!(report.account.as_deref(), Some(ACCOUNT));
		assert_eq!(report.listens_sharing_a_second, 0);
		assert_eq!(
			report.first_listened_at,
			Some(Timestamp::from_seconds(1_000))
		);
		assert_eq!(
			report.last_listened_at,
			Some(Timestamp::from_seconds(4_000))
		);

		// The listens are stored the oldest first, with the names of the
		// dump and with the run as their origin.
		let stored = listens(test.database(), user.id);

		assert_eq!(
			stored
				.iter()
				.map(|listen| {
					(
						listen.facts.listened_at.as_seconds(),
						listen.facts.artist_name.as_str(),
						listen.facts.track_name.as_str(),
						listen.facts.album_name.as_deref(),
					)
				})
				.collect::<Vec<_>>(),
			[
				(
					1_000,
					"The Paper Lanterns",
					"Harbour Lights",
					Some("Low Tide")
				),
				(2_000, "Les Lanternes", "Marée basse", None),
				(
					3_000,
					"The Paper Lanterns",
					"Harbour Lights",
					Some("Low Tide")
				),
				(4_000, "Mira K.", "Ночь", Some("Гавань")),
			]
		);
		assert!(stored.windows(2).all(|pair| pair[0].id < pair[1].id));
		assert!(stored.iter().all(|listen| {
			listen.import_run_id == Some(report.run_id)
				&& listen.submission_id.is_none()
				&& listen.submission_item.is_none()
		}));
		assert_eq!(stored[0].track_id, stored[2].track_id);
		assert_eq!(stored[0].album_id, stored[2].album_id);
		assert_eq!(stored[1].album_id, None);

		assert_eq!(
			loves(test.database(), user.id),
			[
				("Les Lanternes".to_owned(), "Marée basse".to_owned(), 2_500),
				(
					"The Paper Lanterns".to_owned(),
					"Harbour Lights".to_owned(),
					3_500
				),
			]
		);
		assert_eq!(catalog_size(test.database()), (3, 2, 3));

		// The run is on record with the same numbers.
		assert_eq!(
			test.database().import_run(report.run_id).unwrap(),
			Some(ImportRun {
				id: report.run_id,
				user_id: user.id,
				source: ImportSource::LastfmDump,
				source_account: Some(ACCOUNT.to_owned()),
				imported_at: IMPORTED_AT,
				listens: report.listens,
				loves: report.loves,
			})
		);
		// Every rating is in the journal.
		assert_eq!(row_count(test.database(), "feedback_events"), 2);
	}

	#[test]
	fn importing_again_adds_nothing()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = small_dump();

		import(test.database(), &user, dump.path());

		let listens_before = listens(test.database(), user.id);
		let loves_before = test.database().feedback_of_user(user.id).unwrap();
		let catalog_before = catalog_size(test.database());

		let report = import(test.database(), &user, dump.path());

		assert_eq!(
			report.listens,
			ImportTally {
				read: 4,
				added: 0,
				repeated: 0,
				known: 4,
			}
		);
		assert_eq!(
			report.loves,
			ImportTally {
				read: 2,
				added: 0,
				repeated: 0,
				known: 2,
			}
		);
		assert_eq!(listens(test.database(), user.id), listens_before);
		assert_eq!(
			test.database().feedback_of_user(user.id).unwrap(),
			loves_before
		);
		assert_eq!(catalog_size(test.database()), catalog_before);
		assert_eq!(row_count(test.database(), "feedback_events"), 2);
		assert_eq!(row_count(test.database(), "track_recordings"), 0);
		// The second run is on record too, with nothing added.
		assert_eq!(row_count(test.database(), "import_runs"), 2);
	}

	#[test]
	fn pages_are_read_as_one_list_whatever_their_number()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();

		// Seven scrobbles in pages of three: the last page has one item,
		// and Last.fm writes a list of one item as an object.
		let history: Vec<Value> = (1..=7)
			.rev()
			.map(|number| {
				scrobble(
					number * 1_000,
					"The Paper Lanterns",
					&format!("Part {number}"),
					"Low Tide",
				)
			})
			.collect();

		dump.write_list(RECENT_TRACKS, &history, 3);
		dump.write_list(
			LOVED_TRACKS,
			&[loved(500, "The Paper Lanterns", "Part 3")],
			3,
		);

		let report = import(test.database(), &user, dump.path());

		assert_eq!(report.listens.added, 7);
		assert_eq!(report.loves.added, 1);
		assert_eq!(
			listens(test.database(), user.id)
				.iter()
				.map(|listen| listen.facts.track_name.clone())
				.collect::<Vec<_>>(),
			[
				"Part 1", "Part 2", "Part 3", "Part 4", "Part 5", "Part 6", "Part 7"
			]
		);
	}

	#[test]
	fn the_track_that_plays_now_is_not_a_listen()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();

		// Last.fm puts it in front of the first page and does not count it.
		dump.write_page(
			RECENT_TRACKS,
			1,
			2,
			json!([
				playing_now("Mira K.", "Ночь"),
				scrobble(2_000, "Les Lanternes", "Marée basse", ""),
				scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
			]),
		);
		dump.write_list(LOVED_TRACKS, &[], 200);

		let report = import(test.database(), &user, dump.path());

		assert_eq!(report.listens.read, 2);
		assert_eq!(report.listens.added, 2);
		assert_eq!(report.loves, ImportTally::default());
		assert_eq!(catalog_size(test.database()), (2, 1, 2));
	}

	#[test]
	fn ids_of_lastfm_are_kept_and_marked_as_its_own()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();
		let mut with_ids = scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "Low Tide");

		with_ids["mbid"] = json!(RECORDING);
		with_ids["artist"]["mbid"] = json!("1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d");
		with_ids["album"]["mbid"] = json!("8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f");

		let mut loved_with_id = loved(1_500, "The Paper Lanterns", "Harbour Lights");

		loved_with_id["mbid"] = json!(RECORDING);

		dump.write_list(RECENT_TRACKS, &[with_ids], 200);
		dump.write_list(LOVED_TRACKS, &[loved_with_id], 200);

		import(test.database(), &user, dump.path());

		let stored = listens(test.database(), user.id);

		assert_eq!(stored[0].facts.recording_mbid.as_deref(), Some(RECORDING));
		assert_eq!(
			stored[0].facts.release_mbid.as_deref(),
			Some("8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f")
		);
		assert_eq!(
			stored[0].facts.artist_mbids,
			["1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d"]
		);
		assert_eq!(
			test.database()
				.track_recordings(stored[0].track_id)
				.unwrap(),
			[TrackRecording {
				recording_mbid: RECORDING.to_owned(),
				source: MbidSource::Lastfm,
				listen_count: 1,
			}]
		);
		assert_eq!(
			test.database().feedback_of_user(user.id).unwrap()[0]
				.recording_mbid
				.as_deref(),
			Some(RECORDING)
		);
	}

	#[test]
	fn the_extended_form_of_the_history_is_read_too()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();
		let mut extended = scrobble(1_000, "", "Harbour Lights", "Low Tide");

		// `extended=1` names the artist in `name` and has no id for it.
		extended["artist"] = json!({ "name": "The Paper Lanterns", "mbid": "", "url": "" });
		extended["loved"] = json!("1");

		dump.write_list(RECENT_TRACKS, &[extended], 200);
		dump.write_list(LOVED_TRACKS, &[], 200);

		import(test.database(), &user, dump.path());

		let stored = listens(test.database(), user.id);

		assert_eq!(stored[0].facts.artist_name, "The Paper Lanterns");
		assert!(stored[0].facts.artist_mbids.is_empty());
	}

	#[test]
	fn scrobbles_of_one_second_are_kept_unless_they_are_one_track()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();

		dump.write_list(
			RECENT_TRACKS,
			&[
				scrobble(3_000, "Mira K.", "Ночь", ""),
				// Two different tracks in one second: both are listens.
				scrobble(2_000, "Les Lanternes", "Marée basse", ""),
				scrobble(2_000, "The Paper Lanterns", "Harbour Lights", ""),
				// The same track twice in one second: one listen. The list is
				// read from its end, so the last line is the one that stays.
				scrobble(1_000, "the paper lanterns", "HARBOUR LIGHTS", "Low Tide"),
				scrobble(1_000, "The Paper Lanterns", "Harbour Lights", ""),
			],
			200,
		);
		dump.write_list(LOVED_TRACKS, &[], 200);

		let report = import(test.database(), &user, dump.path());

		assert_eq!(
			report.listens,
			ImportTally {
				read: 5,
				added: 4,
				repeated: 1,
				known: 0,
			}
		);
		assert_eq!(report.listens_sharing_a_second, 2);
		assert_eq!(
			listens(test.database(), user.id)
				.iter()
				.map(|listen| listen.facts.listened_at.as_seconds())
				.collect::<Vec<_>>(),
			[1_000, 2_000, 2_000, 3_000]
		);
		// The repeated scrobble with an album left no album behind.
		assert_eq!(catalog_size(test.database()), (3, 0, 3));
	}

	#[test]
	fn loves_stay_apart_or_together_as_the_tracks_do()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();

		dump.write_list(
			RECENT_TRACKS,
			&[scrobble(1_000, "The Paper Lanterns", "Lumiere", "")],
			200,
		);
		dump.write_list(
			LOVED_TRACKS,
			&[
				// The same track in another case: the same love.
				loved(6_000, "THE PAPER LANTERNS", "LUMIERE"),
				// Tracks that only look alike: loves of their own. None of
				// the three was ever played.
				loved(
					5_000,
					"The Paper Lanterns",
					"Harbour Lights (feat. Mira K.)",
				),
				loved(4_000, "The Paper Lanterns", "Harbour Lights"),
				loved(3_000, "The Paper Lanterns", "Lumi\u{e8}re"),
				loved(2_000, "The Paper Lanterns", "Lumiere"),
			],
			200,
		);

		let report = import(test.database(), &user, dump.path());

		assert_eq!(
			report.loves,
			ImportTally {
				read: 5,
				added: 4,
				repeated: 1,
				known: 0,
			}
		);
		assert_eq!(
			loves(test.database(), user.id),
			[
				("The Paper Lanterns".to_owned(), "Lumiere".to_owned(), 2_000),
				(
					"The Paper Lanterns".to_owned(),
					"Lumi\u{e8}re".to_owned(),
					3_000
				),
				(
					"The Paper Lanterns".to_owned(),
					"Harbour Lights".to_owned(),
					4_000
				),
				(
					"The Paper Lanterns".to_owned(),
					"Harbour Lights (feat. Mira K.)".to_owned(),
					5_000
				),
			]
		);
		// A loved track is in the catalog even if it was never played.
		assert_eq!(catalog_size(test.database()), (1, 0, 4));
	}

	#[test]
	fn a_love_spells_a_track_only_until_it_is_played()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();

		dump.write_list(
			RECENT_TRACKS,
			&[scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "")],
			200,
		);
		dump.write_list(
			LOVED_TRACKS,
			&[
				loved(3_000, "les lanternes", "MARÉE BASSE"),
				loved(2_000, "THE PAPER LANTERNS", "HARBOUR LIGHTS"),
			],
			200,
		);

		import(test.database(), &user, dump.path());

		let shown: Vec<(String, String)> = test
			.database()
			.feedback_of_user(user.id)
			.unwrap()
			.into_iter()
			.map(|feedback| {
				let track = test.database().track(feedback.track_id).unwrap().unwrap();

				(track.artist.name, track.name)
			})
			.collect();

		assert_eq!(
			shown,
			[
				// Never played: spelled as it was loved.
				("les lanternes".to_owned(), "MARÉE BASSE".to_owned()),
				// Played: spelled as it was played.
				("The Paper Lanterns".to_owned(), "Harbour Lights".to_owned()),
			]
		);
	}

	#[test]
	fn a_dump_that_is_not_whole_imports_nothing()
	{
		let scrobbles = [
			scrobble(3_000, "Mira K.", "Ночь", ""),
			scrobble(2_000, "Les Lanternes", "Marée basse", ""),
			scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
		];

		// Each case spoils the history in its own way; the loved tracks are
		// fine in all of them.
		let cases: [(&str, WriteHistory<'_>); 5] = [
			(
				"a page in the middle is missing",
				Box::new(|dump| {
					dump.write_page(RECENT_TRACKS, 1, 3, json!([scrobbles[0]]));
					dump.write_page(RECENT_TRACKS, 3, 3, json!([scrobbles[2]]));
				}),
			),
			(
				"the last page is missing",
				Box::new(|dump| {
					dump.write_page(RECENT_TRACKS, 1, 3, json!([scrobbles[0], scrobbles[1]]));
				}),
			),
			(
				"the list grew while it was dumped",
				Box::new(|dump| {
					dump.write_page(RECENT_TRACKS, 1, 3, json!([scrobbles[0], scrobbles[1]]));
					dump.write_page(RECENT_TRACKS, 2, 2, json!([scrobbles[2]]));
				}),
			),
			(
				"there are more items than Last.fm reported",
				Box::new(|dump| {
					dump.write_page(RECENT_TRACKS, 1, 2, json!(scrobbles));
				}),
			),
			(
				"the directory has no pages",
				Box::new(|dump| {
					dump.write_file(RECENT_TRACKS, "notes.txt", "not a page");
				}),
			),
		];

		for (case, write_history) in cases
		{
			let test = TestDatabase::new();
			let user = test.user("mira");
			let dump = TestDump::new();

			write_history(&dump);
			dump.write_list(
				LOVED_TRACKS,
				&[loved(1_500, "The Paper Lanterns", "Harbour Lights")],
				200,
			);

			let result = test
				.database()
				.import_lastfm_dump(user.id, dump.path(), IMPORTED_AT);

			assert!(
				matches!(result, Err(LastfmDumpError::Incomplete(_))),
				"{case}: {result:?}"
			);

			for table in [
				"listens",
				"feedback",
				"feedback_events",
				"import_runs",
				"artists",
				"albums",
				"tracks",
			]
			{
				assert_eq!(row_count(test.database(), table), 0, "{case}: {table}");
			}
		}
	}

	#[test]
	fn a_spoiled_list_of_loved_tracks_takes_the_history_back_with_it()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = small_dump();

		// One loved track of two is there.
		dump.write_page(
			LOVED_TRACKS,
			1,
			2,
			json!([loved(1_500, "The Paper Lanterns", "Harbour Lights")]),
		);

		let result = test
			.database()
			.import_lastfm_dump(user.id, dump.path(), IMPORTED_AT);

		assert!(matches!(result, Err(LastfmDumpError::Incomplete(_))));
		assert_eq!(row_count(test.database(), "listens"), 0);
		assert_eq!(row_count(test.database(), "import_runs"), 0);
		assert_eq!(catalog_size(test.database()), (0, 0, 0));
	}

	#[test]
	fn what_is_not_a_dump_is_refused_with_the_file_named()
	{
		let good = scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "");
		let mut without_time = good.clone();
		let mut without_artist = good.clone();
		let mut without_title = good.clone();

		without_time.as_object_mut().unwrap().remove("date");
		without_artist["artist"]["#text"] = json!(" ");
		without_title["name"] = json!("");

		let cases: [(&str, WriteHistory<'_>); 6] = [
			(
				"not JSON",
				Box::new(|dump| dump.write_file(RECENT_TRACKS, "page-00001.json", "<html>")),
			),
			(
				"another answer of the API",
				Box::new(|dump| {
					dump.write_file(
						RECENT_TRACKS,
						"page-00001.json",
						r#"{"error":10,"message":"Invalid API key"}"#,
					);
				}),
			),
			(
				"a list without its numbers",
				Box::new(|dump| {
					dump.write_file(
						RECENT_TRACKS,
						"page-00001.json",
						r#"{"recenttracks":{"track":[]}}"#,
					);
				}),
			),
			(
				"a scrobble without a time",
				Box::new(|dump| dump.write_page(RECENT_TRACKS, 1, 1, json!([without_time]))),
			),
			(
				"a scrobble without an artist",
				Box::new(|dump| dump.write_page(RECENT_TRACKS, 1, 1, json!([without_artist]))),
			),
			(
				"a scrobble without a title",
				Box::new(|dump| dump.write_page(RECENT_TRACKS, 1, 1, json!([without_title]))),
			),
		];

		for (case, write_history) in cases
		{
			let test = TestDatabase::new();
			let user = test.user("mira");
			let dump = TestDump::new();

			write_history(&dump);
			dump.write_list(LOVED_TRACKS, &[], 200);

			let result = test
				.database()
				.import_lastfm_dump(user.id, dump.path(), IMPORTED_AT);

			match result
			{
				Err(LastfmDumpError::Format {
					path, ..
				}) => assert!(path.ends_with("recent-tracks/page-00001.json"), "{case}"),
				other => panic!("{case}: {other:?}"),
			}

			assert_eq!(row_count(test.database(), "listens"), 0, "{case}");
			assert_eq!(row_count(test.database(), "import_runs"), 0, "{case}");
		}
	}

	#[test]
	fn a_directory_that_is_not_there_is_reported()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();

		// No lists at all, and then the history without the loved tracks.
		assert!(matches!(
			test.database()
				.import_lastfm_dump(user.id, dump.path(), IMPORTED_AT),
			Err(LastfmDumpError::Read { path, .. }) if path.ends_with("recent-tracks")
		));

		dump.write_list(RECENT_TRACKS, &[], 200);

		assert!(matches!(
			test.database()
				.import_lastfm_dump(user.id, dump.path(), IMPORTED_AT),
			Err(LastfmDumpError::Read { path, .. }) if path.ends_with("loved-tracks")
		));
		assert_eq!(row_count(test.database(), "import_runs"), 0);
	}

	#[test]
	fn an_empty_account_is_imported_as_nothing()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = TestDump::new();

		dump.write_list(RECENT_TRACKS, &[], 200);
		dump.write_list(LOVED_TRACKS, &[], 200);

		let report = import(test.database(), &user, dump.path());

		assert_eq!(report.listens, ImportTally::default());
		assert_eq!(report.loves, ImportTally::default());
		assert_eq!(report.first_listened_at, None);
		assert_eq!(catalog_size(test.database()), (0, 0, 0));
	}

	#[test]
	fn an_import_for_an_unknown_user_is_refused()
	{
		let test = TestDatabase::new();
		let dump = small_dump();

		let result = test
			.database()
			.import_lastfm_dump(UserId::new(7), dump.path(), IMPORTED_AT);

		assert!(matches!(result, Err(LastfmDumpError::Storage(_))));
		assert_eq!(row_count(test.database(), "import_runs"), 0);
	}

	#[test]
	fn listens_of_a_client_and_of_an_import_meet_as_one()
	{
		let test = TestDatabase::new();
		let (user, submission_id) = test.user_with_submission("mira");

		// A client has sent one of the scrobbles before the import.
		let sent_by_client = crate::listens::ListenFacts {
			listened_at: Timestamp::from_seconds(3_000),
			artist_name: "the paper lanterns".to_owned(),
			track_name: "harbour lights".to_owned(),
			album_name: None,
			album_artist_name: None,
			recording_mbid: None,
			release_mbid: None,
			artist_mbids: Vec::new(),
			track_number: None,
			duration_ms: None,
			additional_info: None,
		};

		test.database()
			.record_listens_of_submission(submission_id, &[sent_by_client], IMPORTED_AT)
			.unwrap();

		let report = import(test.database(), &user, small_dump().path());

		assert_eq!(
			report.listens,
			ImportTally {
				read: 4,
				added: 3,
				repeated: 0,
				known: 1,
			}
		);

		// The listen stays as the client gave it.
		let stored = listens(test.database(), user.id);

		assert_eq!(stored.len(), 4);
		assert_eq!(stored[2].facts.artist_name, "the paper lanterns");
		assert_eq!(stored[2].submission_id, Some(submission_id));
		assert_eq!(stored[2].import_run_id, None);
	}
}
