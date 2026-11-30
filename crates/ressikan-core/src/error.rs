//! The error type of the storage.

/// An error of the storage.
///
/// None of these can be repaired by the caller: a request that runs into one
/// is answered with a server error, so that the client sends it again later.
#[derive(Debug, thiserror::Error)]
pub enum StorageError
{
	/// SQLite refused an operation: the file cannot be opened or written, a
	/// constraint is violated, a stored value has an unexpected form.
	#[error("database error: {0}")]
	Sqlite(#[from] rusqlite::Error),

	/// A schema migration failed. The database is left as it was before.
	#[error("migration {name} failed: {source}")]
	Migration
	{
		/// The name of the migration.
		name: &'static str,
		/// What SQLite reported.
		source: rusqlite::Error,
	},

	/// The schema version of the file is not one that this program can
	/// produce: the file was written by a newer version of the program, or
	/// it is not a Ressikan database.
	#[error(
		"the database has schema version {found}, and this version of the program knows versions \
		 0 to {supported}"
	)]
	UnsupportedSchemaVersion
	{
		/// The version recorded in the file.
		found: i64,
		/// The latest version this program knows.
		supported: i64,
	},
}
