//! User accounts.
//!
//! In practice there is one owner. Users exist in the schema because both
//! protocols address a user by name; there is no user management beyond
//! creating one.

use std::fmt;

use rusqlite::OptionalExtension;
use rusqlite::params;

use crate::database::Database;
use crate::error::StorageError;
use crate::row_id::row_id;
use crate::timestamp::Timestamp;

row_id! {
	/// The id of a user.
	UserId
}

/// The longest allowed user name, in characters.
const MAXIMUM_NAME_LENGTH: usize = 64;

/// A valid user name: 1 to 64 ASCII letters, digits, `_` and `-`.
///
/// A user name is a part of URLs, and clients of the Last.fm protocol put
/// its lower-case form into a hash. With ASCII only, "the same name in
/// another case" means one thing to every client and to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserName(String);

/// Why a text is not a valid user name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UserNameError
{
	/// The name is empty.
	#[error("a user name must not be empty")]
	Empty,

	/// The name is longer than 64 characters.
	#[error("a user name must not be longer than {MAXIMUM_NAME_LENGTH} characters")]
	TooLong,

	/// The name has a character outside the allowed set.
	#[error("a user name may have only ASCII letters, digits, `_` and `-`, and this one has {0:?}")]
	InvalidCharacter(char),
}

impl UserName
{
	/// Checks that the text is a valid user name.
	///
	/// # Errors
	///
	/// Fails if the text is empty, too long, or has a character other than
	/// ASCII letters, digits, `_` and `-`.
	pub fn parse(text: &str) -> Result<Self, UserNameError>
	{
		if text.is_empty()
		{
			return Err(UserNameError::Empty);
		}

		if let Some(invalid) = text.chars().find(|&character| !is_allowed(character))
		{
			return Err(UserNameError::InvalidCharacter(invalid));
		}

		// Every character is ASCII here, so bytes are characters.
		if text.len() > MAXIMUM_NAME_LENGTH
		{
			return Err(UserNameError::TooLong);
		}

		Ok(Self(text.to_owned()))
	}

	/// The name as text.
	#[must_use]
	pub fn as_str(&self) -> &str
	{
		&self.0
	}
}

impl fmt::Display for UserName
{
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
	{
		formatter.write_str(&self.0)
	}
}

/// Whether a character may be a part of a user name.
fn is_allowed(character: char) -> bool
{
	character.is_ascii_alphanumeric() || character == '_' || character == '-'
}

/// The form of a user name by which users are compared: lower case.
///
/// It is applied to any text, not only to a valid name: a text that is not a
/// valid name simply matches no user.
fn name_key(name: &str) -> String
{
	name.to_ascii_lowercase()
}

/// A user account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User
{
	/// The id of the user.
	pub id: UserId,

	/// The name as it was given when the user was created.
	pub name: String,

	/// When the user was created.
	pub created_at: Timestamp,
}

/// Why a user was not created.
#[derive(Debug, thiserror::Error)]
pub enum CreateUserError
{
	/// A user with this name exists already; names differing only in case
	/// are the same name.
	#[error("a user with this name exists already")]
	NameTaken,

	/// The storage failed.
	#[error(transparent)]
	Storage(#[from] StorageError),
}

impl Database
{
	/// Creates a user.
	///
	/// # Errors
	///
	/// Fails if the name is taken, in any case of its letters, or if the
	/// storage fails.
	pub fn create_user(&self, name: &UserName, now: Timestamp) -> Result<User, CreateUserError>
	{
		let connection = self.connection();

		let inserted = connection
			.execute(
				"INSERT INTO users (name, name_key, created_at) VALUES (?1, ?2, ?3)
				ON CONFLICT (name_key) DO NOTHING",
				params![name.as_str(), name_key(name.as_str()), now],
			)
			.map_err(StorageError::from)?;

		if inserted == 0
		{
			return Err(CreateUserError::NameTaken);
		}

		Ok(User {
			id: UserId::new(connection.last_insert_rowid()),
			name: name.as_str().to_owned(),
			created_at: now,
		})
	}

	/// Finds a user by name, ignoring the case of letters.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn find_user(&self, name: &str) -> Result<Option<User>, StorageError>
	{
		let user = self
			.connection()
			.query_row(
				"SELECT id, name, created_at FROM users WHERE name_key = ?1",
				[name_key(name)],
				|row| {
					Ok(User {
						id: row.get(0)?,
						name: row.get(1)?,
						created_at: row.get(2)?,
					})
				},
			)
			.optional()?;

		Ok(user)
	}

	/// All users in the order they were created.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn users(&self) -> Result<Vec<User>, StorageError>
	{
		let connection = self.connection();
		let mut statement =
			connection.prepare("SELECT id, name, created_at FROM users ORDER BY id")?;

		let users = statement
			.query_map([], |row| {
				Ok(User {
					id: row.get(0)?,
					name: row.get(1)?,
					created_at: row.get(2)?,
				})
			})?
			.collect::<Result<_, _>>()?;

		Ok(users)
	}
}

#[cfg(test)]
mod tests
{
	use super::CreateUserError;
	use super::UserName;
	use super::UserNameError;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;

	#[test]
	fn users_are_listed_in_the_order_of_creation()
	{
		let test = TestDatabase::new();

		assert_eq!(test.database().users().unwrap(), []);

		let first = test.user("mira");
		let second = test.user("Oleg");

		assert_eq!(test.database().users().unwrap(), [first, second]);
	}

	#[test]
	fn a_name_of_letters_digits_underscores_and_hyphens_is_valid()
	{
		assert_eq!(UserName::parse("Mira_K-07").unwrap().as_str(), "Mira_K-07");
		assert_eq!(UserName::parse("m").unwrap().to_string(), "m");
		assert!(UserName::parse(&"n".repeat(64)).is_ok());
	}

	#[test]
	fn other_names_are_refused()
	{
		assert_eq!(UserName::parse(""), Err(UserNameError::Empty));
		assert_eq!(
			UserName::parse(&"n".repeat(65)),
			Err(UserNameError::TooLong)
		);
		assert_eq!(
			UserName::parse("mira k"),
			Err(UserNameError::InvalidCharacter(' '))
		);
		assert_eq!(
			UserName::parse("mira/k"),
			Err(UserNameError::InvalidCharacter('/'))
		);
		assert_eq!(
			UserName::parse("мира"),
			Err(UserNameError::InvalidCharacter('м'))
		);
		assert_eq!(
			UserName::parse(" mira"),
			Err(UserNameError::InvalidCharacter(' '))
		);
	}

	#[test]
	fn a_user_is_found_by_name_in_any_case()
	{
		let test = TestDatabase::new();
		let name = UserName::parse("Mira").unwrap();
		let created = test
			.database()
			.create_user(&name, Timestamp::from_seconds(1_700_000_000))
			.unwrap();

		assert_eq!(created.name, "Mira");
		assert_eq!(created.created_at, Timestamp::from_seconds(1_700_000_000));
		assert_eq!(
			test.database().find_user("Mira").unwrap(),
			Some(created.clone())
		);
		assert_eq!(
			test.database().find_user("mira").unwrap(),
			Some(created.clone())
		);
		assert_eq!(test.database().find_user("MIRA").unwrap(), Some(created));
	}

	#[test]
	fn an_unknown_or_invalid_name_finds_nobody()
	{
		let test = TestDatabase::new();

		test.user("Mira");

		assert_eq!(test.database().find_user("mirabel").unwrap(), None);
		assert_eq!(test.database().find_user("").unwrap(), None);
		assert_eq!(test.database().find_user("mira ").unwrap(), None);
	}

	#[test]
	fn a_name_can_be_taken_once_whatever_the_case()
	{
		let test = TestDatabase::new();
		let first = test.user("Mira");

		let error = test
			.database()
			.create_user(
				&UserName::parse("MIRA").unwrap(),
				Timestamp::from_seconds(5_000),
			)
			.unwrap_err();

		assert!(matches!(error, CreateUserError::NameTaken));
		// The first user is untouched.
		assert_eq!(test.database().find_user("mira").unwrap(), Some(first));
	}

	#[test]
	fn users_survive_a_restart()
	{
		let mut test = TestDatabase::new();
		let user = test.user("Mira");

		test.reopen();

		assert_eq!(test.database().find_user("mira").unwrap(), Some(user));
	}
}
