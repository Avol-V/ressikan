//! Helpers for the tests of the storage.

use std::path::PathBuf;

use tempfile::TempDir;

use crate::database::Database;
use crate::submissions::ListenType;
use crate::submissions::NewSubmission;
use crate::submissions::Protocol;
use crate::submissions::SubmissionId;
use crate::submissions::SubmissionOutcome;
use crate::timestamp::Timestamp;
use crate::tokens::CreatedToken;
use crate::users::User;
use crate::users::UserName;

/// The name of the database file inside the temporary directory.
const FILE_NAME: &str = "ressikan.db";

/// A database in a temporary directory that is removed with this value.
pub(crate) struct TestDatabase
{
	/// The open database; `None` while it is closed.
	database: Option<Database>,

	directory: TempDir,
}

impl TestDatabase
{
	/// Creates an empty database in a new temporary directory.
	pub(crate) fn new() -> Self
	{
		let directory = tempfile::tempdir().unwrap();
		let database = Database::open(&directory.path().join(FILE_NAME)).unwrap();

		Self {
			database: Some(database),
			directory,
		}
	}

	/// The open database.
	pub(crate) fn database(&self) -> &Database
	{
		self.database.as_ref().expect("the test database is closed")
	}

	/// The path of the database file.
	pub(crate) fn path(&self) -> PathBuf
	{
		self.directory.path().join(FILE_NAME)
	}

	/// Closes the connection, so that the file can be examined or changed
	/// from outside.
	pub(crate) fn close(&mut self)
	{
		self.database = None;
	}

	/// Closes the database and opens the same file again, as a restart of
	/// the program does.
	pub(crate) fn reopen(&mut self)
	{
		self.close();
		self.database = Some(Database::open(&self.path()).unwrap());
	}

	/// Creates a user with a made-up name.
	pub(crate) fn user(&self, name: &str) -> User
	{
		self.database()
			.create_user(
				&UserName::parse(name).unwrap(),
				Timestamp::from_seconds(1_000),
			)
			.unwrap()
	}

	/// Creates a user and a token of that user.
	pub(crate) fn user_with_token(&self, name: &str) -> (User, CreatedToken)
	{
		let user = self.user(name);
		let created = self
			.database()
			.create_token(user.id, "test player", Timestamp::from_seconds(2_000))
			.unwrap();

		(user, created)
	}

	/// Creates a user, a token and an accepted submission of that user, for
	/// listens to refer to. The body is a placeholder.
	pub(crate) fn user_with_submission(&self, name: &str) -> (User, SubmissionId)
	{
		let (user, created) = self.user_with_token(name);
		let submission_id = self
			.database()
			.insert_submission(&NewSubmission {
				received_at: Timestamp::from_seconds(3_000),
				user_id: user.id,
				token_id: created.token.id,
				protocol: Protocol::ListenBrainz,
				method: "submit-listens",
				listen_type: Some(ListenType::Import),
				item_count: None,
				content_type: None,
				user_agent: None,
				body: b"{}",
				outcome: SubmissionOutcome::Accepted,
			})
			.unwrap();

		(user, submission_id)
	}
}
