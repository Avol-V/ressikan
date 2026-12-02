//! Opening the database file.

use std::path::Path;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;

use rusqlite::Connection;

use crate::error::StorageError;
use crate::migrations;

/// How long a statement waits for a lock held by another connection before
/// it fails. Another connection is, for example, an administrative command
/// run next to the server.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The value of `PRAGMA synchronous` for `FULL`.
const SYNCHRONOUS_FULL: i64 = 2;

/// The storage of Ressikan: one SQLite file.
///
/// It owns a single connection behind a mutex, so it can be shared between
/// threads. Its methods block; an asynchronous caller runs them on a blocking
/// thread.
#[derive(Debug)]
pub struct Database
{
	connection: Mutex<Connection>,
}

/// The settings of the connection that the guarantees of the storage rest
/// on, as SQLite reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseSettings
{
	/// `PRAGMA journal_mode`; `wal` is what [`Database::open`] asks for.
	///
	/// SQLite silently keeps another mode where a write-ahead log is not
	/// possible, for example on a file system without shared memory. That is
	/// slower, but as safe.
	pub journal_mode: String,

	/// `PRAGMA synchronous`; 2 means `FULL`.
	pub synchronous: i64,

	/// `PRAGMA foreign_keys`.
	pub foreign_keys: bool,

	/// `PRAGMA busy_timeout`.
	pub busy_timeout: Duration,
}

impl Database
{
	/// Opens the database file, creates it if it does not exist yet, and
	/// brings its schema up to date.
	///
	/// The directory of the file must exist.
	///
	/// # Errors
	///
	/// Fails if the file cannot be opened or is not a database, if a
	/// migration fails, or if the file was written by a newer version of the
	/// program.
	pub fn open(path: &Path) -> Result<Self, StorageError>
	{
		let mut connection = Connection::open(path)?;

		configure(&connection)?;
		migrations::migrate(&mut connection, migrations::MIGRATIONS)?;

		Ok(Self {
			connection: Mutex::new(connection),
		})
	}

	/// The settings of the connection, read back from SQLite.
	///
	/// # Errors
	///
	/// Fails if SQLite cannot be queried.
	pub fn settings(&self) -> Result<DatabaseSettings, StorageError>
	{
		let connection = self.connection();

		let journal_mode = connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
		let synchronous = connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
		let foreign_keys = connection.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
		let busy_timeout_milliseconds: u32 =
			connection.pragma_query_value(None, "busy_timeout", |row| row.get(0))?;

		Ok(DatabaseSettings {
			journal_mode,
			synchronous,
			foreign_keys,
			busy_timeout: Duration::from_millis(u64::from(busy_timeout_milliseconds)),
		})
	}

	/// The version of the schema: the number of migrations applied to the
	/// file.
	///
	/// # Errors
	///
	/// Fails if SQLite cannot be queried.
	pub fn schema_version(&self) -> Result<i64, StorageError>
	{
		Ok(migrations::schema_version(&self.connection())?)
	}

	/// Checks that the database answers a query on its tables.
	///
	/// # Errors
	///
	/// Fails if the file cannot be read or does not have the schema.
	pub fn ping(&self) -> Result<(), StorageError>
	{
		self.connection()
			.query_row("SELECT count(*) FROM users", [], |row| row.get::<_, i64>(0))?;

		Ok(())
	}

	/// Locks the connection for one operation.
	pub(crate) fn connection(&self) -> MutexGuard<'_, Connection>
	{
		// A panic while the lock was held leaves the connection usable: a
		// transaction that was not finished is rolled back when it is dropped
		// during unwinding. So a poisoned lock is taken as a healthy one.
		self.connection
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
	}
}

/// Sets what every connection to the database must have.
fn configure(connection: &Connection) -> Result<(), StorageError>
{
	connection.busy_timeout(BUSY_TIMEOUT)?;

	// A write-ahead log: readers do not block the writer, and a commit is one
	// append. The pragma answers with the mode that is now in effect; it is
	// not checked here, see `DatabaseSettings::journal_mode`.
	connection
		.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;

	// With a write-ahead log the default would be enough to keep the file
	// intact, but the last commits could vanish on a power loss, after the
	// client has been told that its listen is stored. `FULL` syncs the log on
	// every commit.
	connection.pragma_update(None, "synchronous", SYNCHRONOUS_FULL)?;

	// Off by default in SQLite, and it does not persist in the file.
	connection.pragma_update(None, "foreign_keys", true)?;

	Ok(())
}

#[cfg(test)]
mod tests
{
	use std::time::Duration;

	use rusqlite::Connection;

	use super::Database;
	use crate::error::StorageError;
	use crate::listens::ListenFacts;
	use crate::migrations::MIGRATIONS;
	use crate::migrations::migrate;
	use crate::submissions::SubmissionId;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;
	use crate::users::UserName;

	/// Every object of the schema with its SQL, in a stable order.
	fn schema_of(database: &Database) -> Vec<(String, String)>
	{
		let connection = database.connection();
		let mut statement = connection
			.prepare("SELECT name, coalesce(sql, '') FROM sqlite_schema ORDER BY name")
			.unwrap();

		statement
			.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
			.unwrap()
			.collect::<Result<_, _>>()
			.unwrap()
	}

	#[test]
	fn a_new_file_gets_the_whole_schema()
	{
		let test = TestDatabase::new();
		let tables: Vec<String> = schema_of(test.database())
			.into_iter()
			.map(|(name, _)| name)
			.filter(|name| !name.starts_with("sqlite_"))
			.collect();

		assert!(test.path().exists());
		assert_eq!(
			tables,
			[
				"albums",
				"api_tokens",
				"artists",
				"feedback",
				"feedback_events",
				"feedback_identity",
				"feedback_track",
				"import_runs",
				"listens",
				"listens_album",
				"listens_identity",
				"listens_submission",
				"listens_track",
				"submissions",
				"submissions_received_at",
				"track_recordings",
				"track_recordings_mbid",
				"tracks",
				"users",
			]
		);
		assert_eq!(
			test.database().schema_version().unwrap(),
			i64::try_from(MIGRATIONS.len()).unwrap()
		);
	}

	#[test]
	fn opening_again_changes_nothing()
	{
		let mut test = TestDatabase::new();
		let schema = schema_of(test.database());
		let version = test.database().schema_version().unwrap();

		test.reopen();

		assert_eq!(schema_of(test.database()), schema);
		assert_eq!(test.database().schema_version().unwrap(), version);
	}

	#[test]
	fn a_database_of_the_first_release_is_brought_up_to_date_with_its_data()
	{
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("ressikan.db");
		let body = br#"{"listen_type":"single","payload":[]}"#;

		// The file as release 0.1.0 leaves it: the first migration only, with
		// a user, a token and a submission.
		{
			let mut connection = Connection::open(&path).unwrap();

			migrate(&mut connection, &MIGRATIONS[..1]).unwrap();
			connection
				.execute_batch(
					"INSERT INTO users (id, name, name_key, created_at)
					VALUES (1, 'Mira', 'mira', 1000);
					INSERT INTO api_tokens (
						id, user_id, client_name, token_sha256, token_md5, token_prefix, created_at
					)
					VALUES (1, 1, 'test player', 'sha', 'md5', '5b1f7b0e', 2000);",
				)
				.unwrap();
			connection
				.execute(
					"INSERT INTO submissions (
						id, received_at, user_id, token_id, protocol, method, listen_type,
						item_count, body, status
					)
					VALUES (1, 3000, 1, 1, 'listenbrainz', 'submit-listens', 'single', 0, ?1, 'accepted')",
					[body.as_slice()],
				)
				.unwrap();
		}

		let database = Database::open(&path).unwrap();

		assert_eq!(
			database.schema_version().unwrap(),
			i64::try_from(MIGRATIONS.len()).unwrap()
		);
		assert_eq!(database.find_user("mira").unwrap().unwrap().name, "Mira");

		let submission = database.submission(SubmissionId::new(1)).unwrap().unwrap();

		assert_eq!(submission.body, body);
		assert_eq!(submission.parsed_at, None);

		// The old rows work with the new tables.
		let tally = database
			.record_listens_of_submission(
				submission.id,
				&[ListenFacts {
					listened_at: Timestamp::from_seconds(2_500),
					artist_name: "The Paper Lanterns".to_owned(),
					track_name: "Harbour Lights".to_owned(),
					album_name: None,
					album_artist_name: None,
					recording_mbid: None,
					release_mbid: None,
					artist_mbids: Vec::new(),
					track_number: None,
					duration_ms: None,
					additional_info: None,
				}],
				Timestamp::from_seconds(4_000),
			)
			.unwrap();

		assert_eq!(tally.added, 1);
	}

	#[test]
	fn the_connection_has_the_settings_the_storage_relies_on()
	{
		let test = TestDatabase::new();
		let settings = test.database().settings().unwrap();

		assert_eq!(settings.journal_mode, "wal");
		assert_eq!(settings.synchronous, 2);
		assert!(settings.foreign_keys);
		assert_eq!(settings.busy_timeout, Duration::from_secs(5));
	}

	#[test]
	fn the_settings_are_set_again_on_every_opening()
	{
		let mut test = TestDatabase::new();

		test.reopen();

		let settings = test.database().settings().unwrap();

		assert_eq!(settings.journal_mode, "wal");
		assert_eq!(settings.synchronous, 2);
		assert!(settings.foreign_keys);
	}

	#[test]
	fn a_file_from_a_newer_version_is_refused_and_left_alone()
	{
		let mut test = TestDatabase::new();
		let newer_version = test.database().schema_version().unwrap() + 1;

		test.close();

		{
			let connection = Connection::open(test.path()).unwrap();

			connection
				.pragma_update(None, "user_version", newer_version)
				.unwrap();
		}

		let error = Database::open(&test.path()).unwrap_err();

		assert!(matches!(
			error,
			StorageError::UnsupportedSchemaVersion { found, .. } if found == newer_version
		));

		let connection = Connection::open(test.path()).unwrap();
		let version: i64 = connection
			.pragma_query_value(None, "user_version", |row| row.get(0))
			.unwrap();

		assert_eq!(version, newer_version);
	}

	#[test]
	fn a_file_that_is_not_a_database_is_refused()
	{
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("not-a-database.db");

		std::fs::write(
			&path,
			"This is a text file, and a long enough one to look like no database.",
		)
		.unwrap();

		assert!(matches!(
			Database::open(&path),
			Err(StorageError::Sqlite(_))
		));
	}

	#[test]
	fn a_database_without_its_tables_does_not_answer_the_ping()
	{
		let test = TestDatabase::new();

		test.database().ping().unwrap();

		test.database()
			.connection()
			.execute_batch("DROP TABLE submissions; DROP TABLE api_tokens; DROP TABLE users")
			.unwrap();

		assert!(matches!(
			test.database().ping(),
			Err(StorageError::Sqlite(_))
		));
	}

	#[test]
	fn two_connections_to_one_file_see_each_other()
	{
		// An administrative command opens the file while the server has it
		// open.
		let test = TestDatabase::new();
		let server = test.database();
		let command = Database::open(&test.path()).unwrap();

		let created_by_command = command
			.create_user(
				&UserName::parse("mira").unwrap(),
				Timestamp::from_seconds(1_000),
			)
			.unwrap();

		assert_eq!(server.find_user("mira").unwrap(), Some(created_by_command));

		let created_by_server = server
			.create_user(
				&UserName::parse("oleg").unwrap(),
				Timestamp::from_seconds(2_000),
			)
			.unwrap();

		assert_eq!(command.find_user("oleg").unwrap(), Some(created_by_server));
	}
}
