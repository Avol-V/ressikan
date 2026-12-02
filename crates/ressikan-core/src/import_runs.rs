//! Runs of imports: where a group of listens and ratings came from.
//!
//! An import is not a submission of a client, so its facts refer to a run
//! instead. A run also keeps the numbers of what it read and what it added;
//! running the same import again adds nothing, and the numbers show that.

use rusqlite::OptionalExtension;
use rusqlite::types::FromSql;
use rusqlite::types::FromSqlError;
use rusqlite::types::FromSqlResult;
use rusqlite::types::ToSql;
use rusqlite::types::ToSqlOutput;
use rusqlite::types::ValueRef;

use crate::catalog::MbidSource;
use crate::database::Database;
use crate::error::StorageError;
use crate::error::UnknownName;
use crate::row_id::row_id;
use crate::timestamp::Timestamp;
use crate::users::UserId;

row_id! {
	/// The id of a run of an import.
	ImportRunId
}

/// What an import reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportSource
{
	/// Raw answers of the Last.fm API, saved page by page.
	LastfmDump,
}

impl ImportSource
{
	/// The name of the source as the database stores it.
	#[must_use]
	pub const fn as_str(self) -> &'static str
	{
		match self
		{
			Self::LastfmDump => "lastfm_dump",
		}
	}

	/// The source with the given stored name.
	#[must_use]
	pub fn from_name(name: &str) -> Option<Self>
	{
		match name
		{
			"lastfm_dump" => Some(Self::LastfmDump),
			_ => None,
		}
	}

	/// Who vouches for the MusicBrainz ids that this source gives.
	pub(crate) const fn mbid_source(self) -> MbidSource
	{
		match self
		{
			Self::LastfmDump => MbidSource::Lastfm,
		}
	}
}

impl ToSql for ImportSource
{
	fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>>
	{
		Ok(ToSqlOutput::from(self.as_str()))
	}
}

impl FromSql for ImportSource
{
	fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self>
	{
		let name = value.as_str()?;

		Self::from_name(name).ok_or_else(|| {
			FromSqlError::other(UnknownName {
				kind: "source of an import",
				name: name.to_owned(),
			})
		})
	}
}

/// How the facts of one kind fared in an import. The last three numbers add
/// up to the first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportTally
{
	/// The facts that the source has.
	pub read: u32,

	/// The facts that became new rows.
	pub added: u32,

	/// The facts that repeat another fact of the same source.
	pub repeated: u32,

	/// The facts that the database had before the run.
	pub known: u32,
}

/// A stored run of an import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRun
{
	/// The id of the run.
	pub id: ImportRunId,

	/// The user whose facts were imported.
	pub user_id: UserId,

	/// What was imported.
	pub source: ImportSource,

	/// The account in the source, for example the Last.fm user name.
	pub source_account: Option<String>,

	/// When the import ran.
	pub imported_at: Timestamp,

	/// How the listens fared.
	pub listens: ImportTally,

	/// How the loved tracks fared.
	pub loves: ImportTally,
}

impl Database
{
	/// Reads a run of an import.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn import_run(&self, id: ImportRunId) -> Result<Option<ImportRun>, StorageError>
	{
		let run = self
			.connection()
			.query_row(
				"SELECT
					id, user_id, source, source_account, imported_at,
					listens_read, listens_added, listens_repeated, listens_known,
					loves_read, loves_added, loves_repeated, loves_known
				FROM import_runs
				WHERE id = ?1",
				[id],
				|row| {
					Ok(ImportRun {
						id: row.get(0)?,
						user_id: row.get(1)?,
						source: row.get(2)?,
						source_account: row.get(3)?,
						imported_at: row.get(4)?,
						listens: ImportTally {
							read: row.get(5)?,
							added: row.get(6)?,
							repeated: row.get(7)?,
							known: row.get(8)?,
						},
						loves: ImportTally {
							read: row.get(9)?,
							added: row.get(10)?,
							repeated: row.get(11)?,
							known: row.get(12)?,
						},
					})
				},
			)
			.optional()?;

		Ok(run)
	}
}

#[cfg(test)]
mod tests
{
	use super::ImportSource;
	use crate::catalog::MbidSource;

	#[test]
	fn names_of_sources_are_stable()
	{
		assert_eq!(ImportSource::LastfmDump.as_str(), "lastfm_dump");
		assert_eq!(
			ImportSource::from_name("lastfm_dump"),
			Some(ImportSource::LastfmDump)
		);
		assert_eq!(ImportSource::from_name("lastfm"), None);
	}

	#[test]
	fn ids_from_lastfm_are_marked_as_such()
	{
		assert_eq!(ImportSource::LastfmDump.mbid_source(), MbidSource::Lastfm);
	}
}
