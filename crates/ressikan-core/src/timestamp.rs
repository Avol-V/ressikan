//! Points in time as the database stores them.

use std::fmt;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use rusqlite::types::FromSql;
use rusqlite::types::FromSqlResult;
use rusqlite::types::ToSql;
use rusqlite::types::ToSqlOutput;
use rusqlite::types::ValueRef;

/// A point in time: whole seconds since the Unix epoch, UTC.
///
/// Every time in the database has this form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Timestamp(i64);

impl Timestamp
{
	/// The point in time that is the given number of seconds after the Unix
	/// epoch.
	#[must_use]
	pub const fn from_seconds(seconds: i64) -> Self
	{
		Self(seconds)
	}

	/// The current time by the system clock.
	#[must_use]
	pub fn now() -> Self
	{
		match SystemTime::now().duration_since(UNIX_EPOCH)
		{
			Ok(elapsed) => Self(i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)),
			// The clock is set to a moment before the epoch.
			Err(error) =>
			{
				let seconds_before = i64::try_from(error.duration().as_secs()).unwrap_or(i64::MAX);

				Self(-seconds_before)
			},
		}
	}

	/// Seconds since the Unix epoch.
	#[must_use]
	pub const fn as_seconds(self) -> i64
	{
		self.0
	}
}

impl fmt::Display for Timestamp
{
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
	{
		fmt::Display::fmt(&self.0, formatter)
	}
}

impl ToSql for Timestamp
{
	fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>>
	{
		Ok(ToSqlOutput::from(self.0))
	}
}

impl FromSql for Timestamp
{
	fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self>
	{
		i64::column_result(value).map(Self)
	}
}

#[cfg(test)]
mod tests
{
	use super::Timestamp;

	#[test]
	fn now_is_after_the_moment_this_test_was_written()
	{
		// 2026-11-30 00:00:00 UTC.
		let written_at = Timestamp::from_seconds(1_795_996_800);

		assert!(Timestamp::now() > written_at);
	}

	#[test]
	fn seconds_survive_the_round_trip()
	{
		assert_eq!(Timestamp::from_seconds(-5).as_seconds(), -5);
		assert_eq!(
			Timestamp::from_seconds(1_796_049_531).to_string(),
			"1796049531"
		);
	}
}
