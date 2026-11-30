//! API tokens.
//!
//! A token is what a client presents to act for a user. There is one token
//! per client, so that a single client can be cut off.
//!
//! A token is a UUID v4, as in ListenBrainz: clients may check the form of
//! what the user pastes. It is shown once, when it is created, and the
//! database keeps only its hashes; see `migrations/001_initial.sql` for why
//! there are two of them.

use std::fmt;

use md5::Md5;
use rusqlite::OptionalExtension;
use rusqlite::Row;
use rusqlite::params;
use sha2::Digest;
use sha2::Sha256;
use uuid::Uuid;

use crate::database::Database;
use crate::error::StorageError;
use crate::hex::to_hex;
use crate::row_id::row_id;
use crate::timestamp::Timestamp;
use crate::users::UserId;

row_id! {
	/// The id of an API token.
	TokenId
}

/// How many leading characters of a token are kept in clear text to tell
/// tokens apart in a list: the first group of the UUID, 32 of its 122 random
/// bits.
const PREFIX_LENGTH: usize = 8;

/// The columns of a token for [`read_token`], with the name of its user.
const TOKEN_COLUMNS: &str = "
	api_tokens.id,
	api_tokens.user_id,
	users.name,
	api_tokens.client_name,
	api_tokens.token_prefix,
	api_tokens.created_at,
	api_tokens.last_used_at,
	api_tokens.revoked_at";

/// A token in clear text.
///
/// It exists only between the creation of a token and the moment it is shown
/// to the owner. Its `Debug` form hides the value, so it cannot get into a
/// log by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenSecret(String);

impl TokenSecret
{
	/// A new random token.
	fn generate() -> Self
	{
		// Version 4 is 122 bits from the random generator of the operating
		// system.
		Self(Uuid::new_v4().hyphenated().to_string())
	}

	/// The token itself, to show it to the owner.
	#[must_use]
	pub fn expose(&self) -> &str
	{
		&self.0
	}
}

impl fmt::Debug for TokenSecret
{
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
	{
		formatter.write_str("TokenSecret(hidden)")
	}
}

/// An API token as the database knows it: without the token itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken
{
	/// The id of the token.
	pub id: TokenId,

	/// The user the token acts for.
	pub user_id: UserId,

	/// The name of that user.
	pub user_name: String,

	/// The label of the client that the owner gave to the token.
	pub client_name: String,

	/// The first characters of the token.
	pub prefix: String,

	/// When the token was created.
	pub created_at: Timestamp,

	/// When the token was last presented, if ever.
	pub last_used_at: Option<Timestamp>,

	/// When the token was revoked, if it was.
	pub revoked_at: Option<Timestamp>,
}

/// A token that has just been created, with the only copy of its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedToken
{
	/// The stored record of the token.
	pub token: ApiToken,

	/// The token to show to the owner. It cannot be read again later.
	pub secret: TokenSecret,
}

/// Who a request acts for: the result of presenting a valid token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authentication
{
	/// The token that was presented.
	pub token_id: TokenId,

	/// The user of the token.
	pub user_id: UserId,

	/// The name of that user.
	pub user_name: String,
}

impl Database
{
	/// Creates a token of the user for a client with the given label.
	///
	/// # Errors
	///
	/// Fails if there is no such user, if the label is empty, or if the
	/// storage fails.
	pub fn create_token(
		&self,
		user_id: UserId,
		client_name: &str,
		now: Timestamp,
	) -> Result<CreatedToken, StorageError>
	{
		let secret = TokenSecret::generate();
		let connection = self.connection();

		connection.execute(
			"INSERT INTO api_tokens
				(user_id, client_name, token_sha256, token_md5, token_prefix, created_at)
			VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
			params![
				user_id,
				client_name,
				sha256_hex(secret.expose()),
				md5_hex(secret.expose()),
				prefix_of(secret.expose()),
				now,
			],
		)?;

		let token = connection.query_row(
			&format!(
				"SELECT {TOKEN_COLUMNS}
				FROM api_tokens JOIN users ON users.id = api_tokens.user_id
				WHERE api_tokens.id = ?1"
			),
			[connection.last_insert_rowid()],
			read_token,
		)?;

		Ok(CreatedToken {
			token,
			secret,
		})
	}

	/// Checks a token presented by a client and records that it was used.
	///
	/// Returns `None` if no token has this value or the token is revoked.
	///
	/// # Errors
	///
	/// Fails if the storage fails. That is not a refusal: the client must be
	/// answered with a server error, not with "unauthorized".
	pub fn authenticate(
		&self,
		presented: &str,
		now: Timestamp,
	) -> Result<Option<Authentication>, StorageError>
	{
		// The token is found by its hash, so the time of the search does not
		// depend on how much of a wrong token is right. One statement both
		// finds the token and marks it as used.
		let authentication = self
			.connection()
			.query_row(
				"UPDATE api_tokens SET last_used_at = ?1
				WHERE token_sha256 = ?2 AND revoked_at IS NULL
				RETURNING
					id,
					user_id,
					(SELECT name FROM users WHERE users.id = api_tokens.user_id)",
				params![now, sha256_hex(presented)],
				|row| {
					Ok(Authentication {
						token_id: row.get(0)?,
						user_id: row.get(1)?,
						user_name: row.get(2)?,
					})
				},
			)
			.optional()?;

		Ok(authentication)
	}

	/// All tokens, revoked ones included, in the order of their creation.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn list_tokens(&self) -> Result<Vec<ApiToken>, StorageError>
	{
		let connection = self.connection();
		let mut statement = connection.prepare(&format!(
			"SELECT {TOKEN_COLUMNS}
			FROM api_tokens JOIN users ON users.id = api_tokens.user_id
			ORDER BY api_tokens.id"
		))?;

		let tokens = statement
			.query_map([], read_token)?
			.collect::<Result<_, _>>()?;

		Ok(tokens)
	}

	/// Revokes a token: from now on it authenticates nobody.
	///
	/// Returns whether a token was revoked: `false` means that there is no
	/// token with this id or that it was revoked before.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn revoke_token(&self, id: TokenId, now: Timestamp) -> Result<bool, StorageError>
	{
		let revoked = self.connection().execute(
			"UPDATE api_tokens SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
			params![now, id],
		)?;

		Ok(revoked == 1)
	}
}

/// Reads a token from a row with [`TOKEN_COLUMNS`].
fn read_token(row: &Row<'_>) -> rusqlite::Result<ApiToken>
{
	Ok(ApiToken {
		id: row.get(0)?,
		user_id: row.get(1)?,
		user_name: row.get(2)?,
		client_name: row.get(3)?,
		prefix: row.get(4)?,
		created_at: row.get(5)?,
		last_used_at: row.get(6)?,
		revoked_at: row.get(7)?,
	})
}

/// SHA-256 of a token in lower-case hex: the form in which tokens are looked
/// up.
fn sha256_hex(token: &str) -> String
{
	to_hex(Sha256::digest(token.as_bytes()).as_slice())
}

/// MD5 of a token in lower-case hex.
fn md5_hex(token: &str) -> String
{
	to_hex(Md5::digest(token.as_bytes()).as_slice())
}

/// The part of a token that is stored in clear text.
fn prefix_of(token: &str) -> String
{
	token.chars().take(PREFIX_LENGTH).collect()
}

#[cfg(test)]
mod tests
{
	use super::ApiToken;
	use super::TokenId;
	use super::md5_hex;
	use super::sha256_hex;
	use crate::error::StorageError;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;
	use crate::users::UserId;

	#[test]
	fn hashes_match_the_published_test_vectors()
	{
		assert_eq!(
			sha256_hex("abc"),
			"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
		);
		assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
	}

	#[test]
	fn a_token_is_a_lower_case_uuid_of_version_4()
	{
		let test = TestDatabase::new();
		let (_, created) = test.user_with_token("mira");
		let secret = created.secret.expose();
		let groups: Vec<&str> = secret.split('-').collect();

		assert_eq!(
			groups.iter().map(|group| group.len()).collect::<Vec<_>>(),
			[8, 4, 4, 4, 12]
		);
		assert!(
			secret
				.chars()
				.all(|character| character == '-' || matches!(character, '0'..='9' | 'a'..='f'))
		);
		assert!(groups[2].starts_with('4'));
	}

	#[test]
	fn a_created_token_is_described_without_its_value()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let created = test
			.database()
			.create_token(user.id, "kitchen radio", Timestamp::from_seconds(3_000))
			.unwrap();

		assert_eq!(created.token.user_id, user.id);
		assert_eq!(created.token.user_name, "mira");
		assert_eq!(created.token.client_name, "kitchen radio");
		assert_eq!(created.token.prefix, &created.secret.expose()[..8]);
		assert_eq!(created.token.created_at, Timestamp::from_seconds(3_000));
		assert_eq!(created.token.last_used_at, None);
		assert_eq!(created.token.revoked_at, None);
		assert_eq!(format!("{:?}", created.secret), "TokenSecret(hidden)");
		assert!(!format!("{created:?}").contains(created.secret.expose()));
	}

	#[test]
	fn two_tokens_differ()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let first = test
			.database()
			.create_token(user.id, "one", Timestamp::from_seconds(1))
			.unwrap();
		let second = test
			.database()
			.create_token(user.id, "two", Timestamp::from_seconds(1))
			.unwrap();

		assert_ne!(first.secret.expose(), second.secret.expose());
		assert_ne!(first.token.id, second.token.id);
	}

	#[test]
	fn a_token_authenticates_its_user()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("Mira");

		let authentication = test
			.database()
			.authenticate(created.secret.expose(), Timestamp::from_seconds(4_000))
			.unwrap()
			.unwrap();

		assert_eq!(authentication.token_id, created.token.id);
		assert_eq!(authentication.user_id, user.id);
		assert_eq!(authentication.user_name, "Mira");
	}

	#[test]
	fn a_wrong_token_authenticates_nobody()
	{
		let test = TestDatabase::new();
		let (_, created) = test.user_with_token("mira");
		let now = Timestamp::from_seconds(4_000);
		let secret = created.secret.expose();

		assert_eq!(test.database().authenticate("", now).unwrap(), None);
		assert_eq!(
			test.database()
				.authenticate("00000000-0000-4000-8000-000000000000", now)
				.unwrap(),
			None
		);
		// The stored prefix is not enough, and the form must be exact.
		assert_eq!(
			test.database().authenticate(&secret[..8], now).unwrap(),
			None
		);
		assert_eq!(
			test.database()
				.authenticate(&secret.to_uppercase(), now)
				.unwrap(),
			None
		);
		assert_eq!(
			test.database()
				.authenticate(&format!("{secret} "), now)
				.unwrap(),
			None
		);
		// None of the attempts counted as a use.
		assert_eq!(test.database().list_tokens().unwrap()[0].last_used_at, None);
	}

	#[test]
	fn presenting_a_token_records_the_time()
	{
		let test = TestDatabase::new();
		let (_, created) = test.user_with_token("mira");
		let secret = created.secret.expose();

		test.database()
			.authenticate(secret, Timestamp::from_seconds(4_000))
			.unwrap();

		assert_eq!(
			test.database().list_tokens().unwrap()[0].last_used_at,
			Some(Timestamp::from_seconds(4_000))
		);

		test.database()
			.authenticate(secret, Timestamp::from_seconds(4_060))
			.unwrap();

		assert_eq!(
			test.database().list_tokens().unwrap()[0].last_used_at,
			Some(Timestamp::from_seconds(4_060))
		);
	}

	#[test]
	fn a_revoked_token_authenticates_nobody()
	{
		let test = TestDatabase::new();
		let (user, revoked) = test.user_with_token("mira");
		let kept = test
			.database()
			.create_token(user.id, "other player", Timestamp::from_seconds(2_500))
			.unwrap();

		assert!(
			test.database()
				.revoke_token(revoked.token.id, Timestamp::from_seconds(5_000))
				.unwrap()
		);

		assert_eq!(
			test.database()
				.authenticate(revoked.secret.expose(), Timestamp::from_seconds(5_001))
				.unwrap(),
			None
		);
		// The other token of the same user still works.
		assert!(
			test.database()
				.authenticate(kept.secret.expose(), Timestamp::from_seconds(5_001))
				.unwrap()
				.is_some()
		);

		let tokens = test.database().list_tokens().unwrap();

		assert_eq!(tokens[0].revoked_at, Some(Timestamp::from_seconds(5_000)));
		assert_eq!(tokens[0].last_used_at, None);
		assert_eq!(tokens[1].revoked_at, None);
	}

	#[test]
	fn revoking_twice_or_revoking_nothing_is_reported()
	{
		let test = TestDatabase::new();
		let (_, created) = test.user_with_token("mira");

		assert!(
			test.database()
				.revoke_token(created.token.id, Timestamp::from_seconds(5_000))
				.unwrap()
		);
		assert!(
			!test
				.database()
				.revoke_token(created.token.id, Timestamp::from_seconds(6_000))
				.unwrap()
		);
		assert!(
			!test
				.database()
				.revoke_token(TokenId::new(999), Timestamp::from_seconds(6_000))
				.unwrap()
		);
		// The second attempt did not move the time of the revocation.
		assert_eq!(
			test.database().list_tokens().unwrap()[0].revoked_at,
			Some(Timestamp::from_seconds(5_000))
		);
	}

	#[test]
	fn tokens_are_listed_in_the_order_of_creation()
	{
		let test = TestDatabase::new();
		let mira = test.user("mira");
		let oleg = test.user("oleg");
		let database = test.database();

		assert_eq!(database.list_tokens().unwrap(), []);

		let first = database
			.create_token(mira.id, "first", Timestamp::from_seconds(10))
			.unwrap();
		let second = database
			.create_token(oleg.id, "second", Timestamp::from_seconds(20))
			.unwrap();
		let third = database
			.create_token(mira.id, "third", Timestamp::from_seconds(30))
			.unwrap();

		assert_eq!(
			database.list_tokens().unwrap(),
			[first.token, second.token, third.token]
		);
	}

	#[test]
	fn a_token_needs_an_existing_user_and_a_label()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let now = Timestamp::from_seconds(10);

		assert!(matches!(
			test.database()
				.create_token(UserId::new(999), "player", now),
			Err(StorageError::Sqlite(_))
		));
		assert!(matches!(
			test.database().create_token(user.id, "", now),
			Err(StorageError::Sqlite(_))
		));
		assert_eq!(test.database().list_tokens().unwrap(), []);
	}

	#[test]
	fn the_token_itself_is_not_in_the_database_files()
	{
		let mut test = TestDatabase::new();
		let (_, created) = test.user_with_token("mira");
		let secret = created.secret.expose().as_bytes();

		test.database()
			.authenticate(created.secret.expose(), Timestamp::from_seconds(4_000))
			.unwrap();

		let contains_secret =
			|bytes: &[u8]| bytes.windows(secret.len()).any(|window| window == secret);
		let mut checked_files = 0;

		// While the database is open, the data is in the write-ahead log.
		for entry in std::fs::read_dir(test.path().parent().unwrap()).unwrap()
		{
			let bytes = std::fs::read(entry.unwrap().path()).unwrap();

			assert!(!contains_secret(&bytes));
			checked_files += 1;
		}

		assert!(
			checked_files >= 2,
			"the database file and its write-ahead log are expected"
		);

		// After it is closed, everything is in the main file.
		test.close();

		let bytes = std::fs::read(test.path()).unwrap();

		assert!(!contains_secret(&bytes));
		// The check can find things: the label is there in clear text.
		assert!(
			bytes
				.windows(b"test player".len())
				.any(|window| window == b"test player")
		);
	}

	#[test]
	fn tokens_survive_a_restart()
	{
		let mut test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");

		test.reopen();

		assert_eq!(
			test.database()
				.authenticate(created.secret.expose(), Timestamp::from_seconds(4_000))
				.unwrap()
				.map(|authentication| authentication.user_id),
			Some(user.id)
		);

		let stored = ApiToken {
			last_used_at: Some(Timestamp::from_seconds(4_000)),
			..created.token
		};

		assert_eq!(test.database().list_tokens().unwrap(), [stored]);
	}
}
