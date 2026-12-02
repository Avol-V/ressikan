//! Ratings of tracks: loved and hated.
//!
//! A rating is a fact, like a listen: it keeps the names it was given with,
//! and the track it points to is derived from them. A user has at most one
//! rating of a track, and since the album is not a part of a track, a love
//! shows on every album.
//!
//! `feedback` holds the ratings as they stand now; `feedback_events` is the
//! journal of every rating that was given or taken back, and it is only
//! ever appended to.

use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::params;
use rusqlite::types::FromSql;
use rusqlite::types::FromSqlError;
use rusqlite::types::FromSqlResult;
use rusqlite::types::ToSql;
use rusqlite::types::ToSqlOutput;
use rusqlite::types::ValueRef;

use crate::catalog;
use crate::catalog::TrackId;
use crate::database::Database;
use crate::error::StorageError;
use crate::error::UnknownName;
use crate::import_runs::ImportRunId;
use crate::row_id::row_id;
use crate::timestamp::Timestamp;
use crate::users::UserId;

row_id! {
	/// The id of a rating.
	FeedbackId
}

/// What a user thinks of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Score
{
	/// The track is loved.
	Loved,

	/// The track is hated.
	Hated,
}

impl Score
{
	/// The score as the database and the ListenBrainz API write it: 1 for
	/// loved, -1 for hated.
	#[must_use]
	pub const fn as_number(self) -> i64
	{
		match self
		{
			Self::Loved => 1,
			Self::Hated => -1,
		}
	}

	/// The score with the given number.
	#[must_use]
	pub const fn from_number(number: i64) -> Option<Self>
	{
		match number
		{
			1 => Some(Self::Loved),
			-1 => Some(Self::Hated),
			_ => None,
		}
	}
}

impl ToSql for Score
{
	fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>>
	{
		Ok(ToSqlOutput::from(self.as_number()))
	}
}

impl FromSql for Score
{
	fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self>
	{
		let number = value.as_i64()?;

		Self::from_number(number).ok_or_else(|| {
			FromSqlError::other(UnknownName {
				kind: "score",
				name: number.to_string(),
			})
		})
	}
}

/// A stored rating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feedback
{
	/// The id of the rating.
	pub id: FeedbackId,

	/// The user who rated.
	pub user_id: UserId,

	/// What the user thinks of the track.
	pub score: Score,

	/// When the rating was given.
	pub rated_at: Timestamp,

	/// The name of the artist as it was given with the rating.
	pub artist_name: String,

	/// The title of the track as it was given with the rating.
	pub track_name: String,

	/// The MusicBrainz id of the recording as it was given with the rating.
	pub recording_mbid: Option<String>,

	/// The import that brought the rating, if one did.
	pub import_run_id: Option<ImportRunId>,

	/// The track of the catalog that the names mean.
	pub track_id: TrackId,
}

/// A rating to store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NewFeedback<'a>
{
	/// What the user thinks of the track.
	pub(crate) score: Score,

	/// When the rating was given.
	pub(crate) rated_at: Timestamp,

	/// The name of the artist as it was given.
	pub(crate) artist_name: &'a str,

	/// The title of the track as it was given.
	pub(crate) track_name: &'a str,

	/// The MusicBrainz id of the recording as it was given.
	pub(crate) recording_mbid: Option<&'a str>,

	/// The import that brings the rating.
	pub(crate) import_run_id: ImportRunId,
}

/// What became of a rating that was handed to the storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedbackOutcome
{
	/// The rating is a new row.
	Added(FeedbackId),

	/// The user has rated the track already; that rating, the row with this
	/// id, is left as it is.
	Known(FeedbackId),
}

impl Database
{
	/// The ratings of a user as they stand now, the latest first.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn feedback_of_user(&self, user_id: UserId) -> Result<Vec<Feedback>, StorageError>
	{
		let connection = self.connection();
		let mut statement = connection.prepare(
			"SELECT
				id, user_id, score, rated_at, artist_name, track_name, recording_mbid,
				import_run_id, track_id
			FROM feedback
			WHERE user_id = ?1
			ORDER BY rated_at DESC, id DESC",
		)?;

		let feedback = statement
			.query_map([user_id], |row| {
				Ok(Feedback {
					id: row.get(0)?,
					user_id: row.get(1)?,
					score: row.get(2)?,
					rated_at: row.get(3)?,
					artist_name: row.get(4)?,
					track_name: row.get(5)?,
					recording_mbid: row.get(6)?,
					import_run_id: row.get(7)?,
					track_id: row.get(8)?,
				})
			})?
			.collect::<Result<_, _>>()?;

		Ok(feedback)
	}
}

/// Stores a rating of an import, unless the user has rated the track
/// already, and brings the catalog in step with it: a track that was never
/// played appears in the catalog with its rating.
///
/// A new rating is also written to the journal. It is a part of a
/// transaction of the caller.
pub(crate) fn insert_imported_feedback(
	connection: &Connection,
	user_id: UserId,
	feedback: &NewFeedback<'_>,
) -> rusqlite::Result<FeedbackOutcome>
{
	let entries = catalog::resolve_track(connection, feedback.artist_name, feedback.track_name)?;

	// A track that was created just now has no ratings yet.
	if !entries.track.created
	{
		let stored = connection
			.prepare_cached("SELECT id FROM feedback WHERE user_id = ?1 AND track_id = ?2")?
			.query_row(params![user_id, entries.track.id], |row| row.get(0))
			.optional()?;

		if let Some(id) = stored
		{
			return Ok(FeedbackOutcome::Known(id));
		}
	}

	connection
		.prepare_cached(
			"INSERT INTO feedback (
				user_id, score, rated_at, artist_name, track_name, recording_mbid, import_run_id,
				track_id
			)
			VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
		)?
		.execute(params![
			user_id,
			feedback.score,
			feedback.rated_at,
			feedback.artist_name,
			feedback.track_name,
			feedback.recording_mbid,
			feedback.import_run_id,
			entries.track.id,
		])?;

	let id = FeedbackId::new(connection.last_insert_rowid());

	connection
		.prepare_cached(
			"INSERT INTO feedback_events (
				user_id, happened_at, score, artist_name, track_name, recording_mbid,
				import_run_id
			)
			VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
		)?
		.execute(params![
			user_id,
			feedback.rated_at,
			feedback.score,
			feedback.artist_name,
			feedback.track_name,
			feedback.recording_mbid,
			feedback.import_run_id,
		])?;

	// A rating spells a track and an artist only while nobody has listened
	// to them; the rule decides.
	if entries.track.name != feedback.track_name
	{
		catalog::refresh_track_name(connection, entries.track.id)?;
	}

	if entries.artist.name != feedback.artist_name
	{
		catalog::refresh_artist_name(connection, entries.artist.id)?;
	}

	Ok(FeedbackOutcome::Added(id))
}

#[cfg(test)]
mod tests
{
	use super::Score;

	#[test]
	fn numbers_of_scores_are_stable()
	{
		for score in [Score::Loved, Score::Hated]
		{
			assert_eq!(Score::from_number(score.as_number()), Some(score));
		}

		assert_eq!(Score::Loved.as_number(), 1);
		assert_eq!(Score::Hated.as_number(), -1);
		assert_eq!(Score::from_number(0), None);
		assert_eq!(Score::from_number(2), None);
	}
}
