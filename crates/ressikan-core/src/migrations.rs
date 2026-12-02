//! Schema migrations.
//!
//! The version of the schema is kept in `PRAGMA user_version` of the database
//! file: version N means that the first N migrations of [`MIGRATIONS`] are
//! applied. A migration that has reached a real database is never edited
//! again; a change of the schema is a new migration.
//!
//! The runner is our own and small on purpose. All it has to do is to run the
//! missing SQL in one transaction, and to refuse a file it does not
//! understand.

use rusqlite::Connection;
use rusqlite::TransactionBehavior;

use crate::error::StorageError;

/// One step of the schema.
pub(crate) struct Migration
{
	/// The name of the file with the SQL, without the extension.
	pub(crate) name: &'static str,

	/// The statements of the migration. They run inside a transaction, so
	/// they must not begin or commit one themselves.
	pub(crate) sql: &'static str,
}

/// All migrations in the order they are applied.
pub(crate) const MIGRATIONS: &[Migration] = &[
	Migration {
		name: "001_initial",
		sql: include_str!("../migrations/001_initial.sql"),
	},
	Migration {
		name: "002_listens_and_catalog",
		sql: include_str!("../migrations/002_listens_and_catalog.sql"),
	},
];

/// Applies the migrations that the database does not have yet.
///
/// All of them run in one transaction: after a failure the database is
/// exactly as it was.
pub(crate) fn migrate(
	connection: &mut Connection,
	migrations: &[Migration],
) -> Result<(), StorageError>
{
	let supported = version_after(migrations.len());

	// The usual start: the schema is current, and no write lock is needed.
	if schema_version(connection)? == supported
	{
		return Ok(());
	}

	// The version is read again under the write lock: another process (an
	// administrative command started next to the server) may have migrated
	// the file while this one was waiting for the lock.
	let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
	let found = schema_version(&transaction)?;

	let applied = usize::try_from(found)
		.ok()
		.filter(|&applied| applied <= migrations.len())
		.ok_or(StorageError::UnsupportedSchemaVersion {
			found,
			supported,
		})?;

	for migration in &migrations[applied..]
	{
		transaction
			.execute_batch(migration.sql)
			.map_err(|source| StorageError::Migration {
				name: migration.name,
				source,
			})?;
	}

	transaction.pragma_update(None, "user_version", supported)?;
	transaction.commit()?;

	Ok(())
}

/// The version of the schema recorded in the database file.
pub(crate) fn schema_version(connection: &Connection) -> rusqlite::Result<i64>
{
	connection.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// The version of a schema that has the given number of migrations applied.
fn version_after(migration_count: usize) -> i64
{
	i64::try_from(migration_count).expect("the number of migrations is far below the range of i64")
}

#[cfg(test)]
mod tests
{
	use rusqlite::Connection;

	use super::MIGRATIONS;
	use super::Migration;
	use super::migrate;
	use super::schema_version;
	use crate::error::StorageError;

	const CREATE_FIRST: Migration = Migration {
		name: "001_first",
		sql: "CREATE TABLE first (value TEXT) STRICT;",
	};

	const CREATE_SECOND: Migration = Migration {
		name: "002_second",
		sql: "CREATE TABLE second (value TEXT) STRICT; INSERT INTO second VALUES ('kept');",
	};

	const BROKEN: Migration = Migration {
		name: "003_broken",
		sql: "CREATE TABLE third (value TEXT) STRICT; INSERT INTO no_such_table VALUES (1);",
	};

	fn table_exists(connection: &Connection, name: &str) -> bool
	{
		connection
			.query_row(
				"SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = ?1",
				[name],
				|row| row.get::<_, i64>(0),
			)
			.unwrap()
			== 1
	}

	#[test]
	fn names_carry_the_position_of_the_migration()
	{
		for (index, migration) in MIGRATIONS.iter().enumerate()
		{
			let prefix = format!("{:03}_", index + 1);

			assert!(
				migration.name.starts_with(&prefix),
				"{} must start with {prefix}",
				migration.name
			);
		}
	}

	#[test]
	fn only_missing_migrations_run()
	{
		let mut connection = Connection::open_in_memory().unwrap();

		migrate(&mut connection, &[CREATE_FIRST]).unwrap();

		assert_eq!(schema_version(&connection).unwrap(), 1);

		// The first migration would fail if it ran again: its table exists.
		migrate(&mut connection, &[CREATE_FIRST, CREATE_SECOND]).unwrap();

		assert_eq!(schema_version(&connection).unwrap(), 2);
		assert!(table_exists(&connection, "first"));
		assert!(table_exists(&connection, "second"));
	}

	#[test]
	fn a_failure_leaves_the_database_as_it_was()
	{
		let mut connection = Connection::open_in_memory().unwrap();

		migrate(&mut connection, &[CREATE_FIRST]).unwrap();

		let error = migrate(&mut connection, &[CREATE_FIRST, CREATE_SECOND, BROKEN]).unwrap_err();

		assert!(matches!(
			error,
			StorageError::Migration {
				name: "003_broken",
				..
			}
		));

		// The second migration was fine, but it shared the transaction.
		assert_eq!(schema_version(&connection).unwrap(), 1);
		assert!(table_exists(&connection, "first"));
		assert!(!table_exists(&connection, "second"));
		assert!(!table_exists(&connection, "third"));
	}

	#[test]
	fn a_version_beyond_the_known_ones_is_refused()
	{
		let mut connection = Connection::open_in_memory().unwrap();

		migrate(&mut connection, &[CREATE_FIRST, CREATE_SECOND]).unwrap();

		let error = migrate(&mut connection, &[CREATE_FIRST]).unwrap_err();

		assert!(matches!(
			error,
			StorageError::UnsupportedSchemaVersion {
				found: 2,
				supported: 1,
			}
		));
	}

	#[test]
	fn a_negative_version_is_refused()
	{
		let mut connection = Connection::open_in_memory().unwrap();

		connection.pragma_update(None, "user_version", -1).unwrap();

		let error = migrate(&mut connection, &[CREATE_FIRST]).unwrap_err();

		assert!(matches!(
			error,
			StorageError::UnsupportedSchemaVersion {
				found: -1,
				supported: 1,
			}
		));
		assert!(!table_exists(&connection, "first"));
	}
}
