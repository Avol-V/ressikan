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

	/// The time in the form of RFC 3339, in UTC: `2026-11-30T08:40:04Z`.
	///
	/// This is the form for people and for the `datetime` attribute of an
	/// HTML `<time>` element.
	#[must_use]
	pub fn to_rfc3339(self) -> String
	{
		let days = self.0.div_euclid(SECONDS_PER_DAY);
		let second_of_day = self.0.rem_euclid(SECONDS_PER_DAY);
		let (year, month, day) = civil_from_days(days);

		format!(
			"{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z",
			hour = second_of_day / 3_600,
			minute = second_of_day % 3_600 / 60,
			second = second_of_day % 60,
		)
	}
}

/// The number of seconds in a day; Unix time has no leap seconds.
const SECONDS_PER_DAY: i64 = 86_400;

/// The date of the proleptic Gregorian calendar (year, month from 1, day
/// from 1) for a number of days since 1970-01-01.
///
/// This is the `civil_from_days` algorithm of Howard Hinnant. It counts in
/// eras of 400 years, the period of the calendar, and in years that start
/// on the first of March, so that the leap day is the last day of a year.
fn civil_from_days(days: i64) -> (i64, i64, i64)
{
	/// Days in 400 years.
	const DAYS_PER_ERA: i64 = 146_097;

	/// Days from 0000-03-01 to 1970-01-01.
	const EPOCH_SHIFT: i64 = 719_468;

	let shifted = days + EPOCH_SHIFT;
	let era = shifted.div_euclid(DAYS_PER_ERA);
	let day_of_era = shifted.rem_euclid(DAYS_PER_ERA);
	let year_of_era =
		(day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
	let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
	// Months counted from March: 0 is March, 11 is February.
	let month_from_march = (5 * day_of_year + 2) / 153;
	let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
	let month = if month_from_march < 10
	{
		month_from_march + 3
	}
	else
	{
		month_from_march - 9
	};
	// January and February belong to the next calendar year.
	let year = year_of_era + era * 400 + i64::from(month <= 2);

	(year, month, day)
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
	fn rfc3339_form_follows_the_calendar()
	{
		let cases = [
			(0, "1970-01-01T00:00:00Z"),
			(-1, "1969-12-31T23:59:59Z"),
			(86_399, "1970-01-01T23:59:59Z"),
			(86_400, "1970-01-02T00:00:00Z"),
			// A leap day in a year divisible by 400, and the days around it.
			(951_782_399, "2000-02-28T23:59:59Z"),
			(951_782_400, "2000-02-29T00:00:00Z"),
			(951_868_800, "2000-03-01T00:00:00Z"),
			// The end of a year and the start of the next one.
			(1_735_689_599, "2024-12-31T23:59:59Z"),
			(1_735_689_600, "2025-01-01T00:00:00Z"),
			// A leap day in an ordinary leap year.
			(1_709_164_800, "2024-02-29T00:00:00Z"),
			(1_796_028_004, "2026-11-30T08:40:04Z"),
			// 2100 is not a leap year.
			(4_107_542_399, "2100-02-28T23:59:59Z"),
			(4_107_542_400, "2100-03-01T00:00:00Z"),
			(-2_208_988_800, "1900-01-01T00:00:00Z"),
		];

		for (seconds, expected) in cases
		{
			assert_eq!(Timestamp::from_seconds(seconds).to_rfc3339(), expected);
		}
	}

	#[test]
	fn rfc3339_form_agrees_with_counting_days_one_by_one()
	{
		// An independent check: walk the calendar day by day through four
		// centuries and compare the date of every day.
		let days_in_month = |year: i64, month: i64| match month
		{
			4 | 6 | 9 | 11 => 30,
			2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
			2 => 28,
			_ => 31,
		};

		let (mut year, mut month, mut day) = (1970, 1, 1);

		for day_number in 0..146_097
		{
			let timestamp = Timestamp::from_seconds(day_number * 86_400 + 43_200);

			assert_eq!(
				timestamp.to_rfc3339(),
				format!("{year:04}-{month:02}-{day:02}T12:00:00Z")
			);

			day += 1;

			if day > days_in_month(year, month)
			{
				day = 1;
				month += 1;
			}

			if month > 12
			{
				month = 1;
				year += 1;
			}
		}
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
