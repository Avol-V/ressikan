//! The commands that work with the stored requests of clients.

use std::io::Write;

use ressikan_core::Database;
use ressikan_core::Timestamp;

use crate::error::AppError;

/// `submissions parse`: reads the listens out of the stored requests that
/// were accepted and not read yet, and prints what it did.
///
/// A request that was accepted and cannot be read stays as it is; the
/// command lists such requests and fails.
pub(crate) fn parse(database: &Database, output: &mut dyn Write) -> Result<(), AppError>
{
	let report = database.parse_pending_submissions(Timestamp::now())?;

	writeln!(
		output,
		"Read {} stored requests: {} listens added, {} were stored already.",
		report.submissions, report.listens.added, report.listens.repeated
	)?;

	if report.unreadable.is_empty()
	{
		return Ok(());
	}

	writeln!(output, "Requests that cannot be read:")?;

	for unreadable in &report.unreadable
	{
		writeln!(
			output,
			"  {}: {}",
			unreadable.submission_id, unreadable.problem
		)?;
	}

	Err(AppError::UnreadableSubmissions(report.unreadable.len()))
}

#[cfg(test)]
mod tests
{
	use ressikan_core::Database;
	use ressikan_core::ListenType;
	use ressikan_core::NewSubmission;
	use ressikan_core::Protocol;
	use ressikan_core::SUBMIT_LISTENS_METHOD;
	use ressikan_core::SubmissionOutcome;
	use ressikan_core::Timestamp;
	use ressikan_core::UserName;
	use tempfile::TempDir;

	use super::parse;
	use crate::error::AppError;

	/// A database with requests as release 0.1.0 left them: accepted and
	/// not read.
	fn database_with_kept_requests(bodies: &[&str]) -> (TempDir, Database)
	{
		let directory = tempfile::tempdir().unwrap();
		let database = Database::open(&directory.path().join("ressikan.db")).unwrap();
		let user = database
			.create_user(
				&UserName::parse("Mira").unwrap(),
				Timestamp::from_seconds(1_000),
			)
			.unwrap();
		let created = database
			.create_token(user.id, "test player", Timestamp::from_seconds(2_000))
			.unwrap();

		for body in bodies
		{
			database
				.insert_submission(&NewSubmission {
					received_at: Timestamp::from_seconds(3_000),
					user_id: user.id,
					token_id: created.token.id,
					protocol: Protocol::ListenBrainz,
					method: SUBMIT_LISTENS_METHOD,
					listen_type: Some(ListenType::Single),
					item_count: Some(1),
					content_type: None,
					user_agent: None,
					body: body.as_bytes(),
					outcome: SubmissionOutcome::Accepted,
				})
				.unwrap();
		}

		(directory, database)
	}

	/// The body of a finished track with made-up names.
	const SINGLE: &str = concat!(
		r#"{"listen_type":"single","payload":[{"listened_at":1796049531,"#,
		r#""track_metadata":{"artist_name":"The Paper Lanterns","track_name":"Harbour Lights"}}]}"#,
	);

	#[test]
	fn kept_requests_are_read_once()
	{
		let (_directory, database) = database_with_kept_requests(&[SINGLE, SINGLE]);
		let mut output = Vec::new();

		parse(&database, &mut output).unwrap();

		assert_eq!(
			String::from_utf8(output).unwrap(),
			"Read 2 stored requests: 1 listens added, 1 were stored already.\n"
		);

		let mut output = Vec::new();

		parse(&database, &mut output).unwrap();

		assert_eq!(
			String::from_utf8(output).unwrap(),
			"Read 0 stored requests: 0 listens added, 0 were stored already.\n"
		);
	}

	#[test]
	fn a_request_that_cannot_be_read_fails_the_command_after_the_rest_is_read()
	{
		// A time that release 0.1.0 accepted and no clock will ever show.
		let unreadable = SINGLE.replace("1796049531", "18446744073709551615");
		let (_directory, database) = database_with_kept_requests(&[&unreadable, SINGLE]);
		let mut output = Vec::new();

		let result = parse(&database, &mut output);

		assert!(matches!(result, Err(AppError::UnreadableSubmissions(1))));
		assert_eq!(
			String::from_utf8(output).unwrap(),
			"Read 1 stored requests: 1 listens added, 0 were stored already.\nRequests that cannot be \
			 read:\n  1: Value for key listened_at is too high.\n"
		);
	}
}
