//! The error type of the storage.

use std::error::Error;
use std::fmt;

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

	/// Rows refer to rows that are not there. The storage never commits
	/// such a state; it is found by the check that ends a rebuild.
	#[error("rows of the table {table} refer to rows that do not exist")]
	DanglingReference
	{
		/// The table of the rows that refer to nothing.
		table: String,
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

/// A stored name of an enumeration that this version of the program does
/// not know. It is the reason inside the error of reading such a column.
#[derive(Debug)]
pub(crate) struct UnknownName
{
	/// What the name was expected to be.
	pub(crate) kind: &'static str,

	/// The stored text.
	pub(crate) name: String,
}

impl fmt::Display for UnknownName
{
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
	{
		write!(formatter, "unknown {} {:?}", self.kind, self.name)
	}
}

impl Error for UnknownName {}
