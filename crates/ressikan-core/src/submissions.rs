//! Raw submissions: every request that carried data, with its body exactly
//! as it arrived.
//!
//! This is the bottom layer of the data. Listens are derived from it, and if
//! the rules of that derivation turn out to be wrong, they are derived again.
//! So a body is stored before the client is answered, and it is never
//! changed.

use std::error::Error;
use std::fmt;

use rusqlite::OptionalExtension;
use rusqlite::Row;
use rusqlite::params;
use rusqlite::types::FromSql;
use rusqlite::types::FromSqlError;
use rusqlite::types::FromSqlResult;
use rusqlite::types::ToSql;
use rusqlite::types::ToSqlOutput;
use rusqlite::types::Type;
use rusqlite::types::ValueRef;

use crate::database::Database;
use crate::error::StorageError;
use crate::row_id::row_id;
use crate::timestamp::Timestamp;
use crate::tokens::TokenId;
use crate::users::UserId;

row_id! {
	/// The id of a raw submission.
	SubmissionId
}

/// The value of the `status` column for [`SubmissionOutcome::Accepted`].
const STATUS_ACCEPTED: &str = "accepted";

/// The value of the `status` column for [`SubmissionOutcome::Rejected`].
const STATUS_REJECTED: &str = "rejected";

/// The API through which a request arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Protocol
{
	/// The ListenBrainz API.
	ListenBrainz,

	/// The Last.fm API: Audioscrobbler 2.0 in its GNU FM flavour.
	Audioscrobbler,
}

impl Protocol
{
	/// The name of the protocol as the database stores it.
	#[must_use]
	pub const fn as_str(self) -> &'static str
	{
		match self
		{
			Self::ListenBrainz => "listenbrainz",
			Self::Audioscrobbler => "audioscrobbler",
		}
	}

	/// The protocol with the given stored name.
	#[must_use]
	pub fn from_name(name: &str) -> Option<Self>
	{
		match name
		{
			"listenbrainz" => Some(Self::ListenBrainz),
			"audioscrobbler" => Some(Self::Audioscrobbler),
			_ => None,
		}
	}
}

/// What a ListenBrainz submission says it is: its `listen_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListenType
{
	/// One listen that has just ended.
	Single,

	/// The track that has just started; it is not a listen yet.
	PlayingNow,

	/// A batch of past listens.
	Import,
}

impl ListenType
{
	/// The value of `listen_type` in the protocol; the database stores the
	/// same text.
	#[must_use]
	pub const fn as_str(self) -> &'static str
	{
		match self
		{
			Self::Single => "single",
			Self::PlayingNow => "playing_now",
			Self::Import => "import",
		}
	}

	/// The listen type with the given name in the protocol.
	#[must_use]
	pub fn from_name(name: &str) -> Option<Self>
	{
		match name
		{
			"single" => Some(Self::Single),
			"playing_now" => Some(Self::PlayingNow),
			"import" => Some(Self::Import),
			_ => None,
		}
	}
}

/// How a request was answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmissionOutcome
{
	/// The client was told that its data is stored.
	Accepted,

	/// The client was told that the request is wrong. The body is kept all
	/// the same: it shows what the client really sends.
	Rejected
	{
		/// The reason given to the client.
		error: String,
	},
}

/// A request to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSubmission<'a>
{
	/// When the request arrived.
	pub received_at: Timestamp,

	/// The user the request acts for.
	pub user_id: UserId,

	/// The token the request presented.
	pub token_id: TokenId,

	/// The API through which the request arrived.
	pub protocol: Protocol,

	/// The method of the API; for ListenBrainz the path after the version,
	/// for example `submit-listens`.
	pub method: &'a str,

	/// The `listen_type` of the body, if it could be read.
	pub listen_type: Option<ListenType>,

	/// The number of listens in the body, if it could be counted.
	pub item_count: Option<u32>,

	/// The `Content-Type` header of the request.
	pub content_type: Option<&'a str>,

	/// The `User-Agent` header of the request.
	pub user_agent: Option<&'a str>,

	/// The body of the request, byte for byte.
	pub body: &'a [u8],

	/// How the request is answered.
	pub outcome: SubmissionOutcome,
}

/// A stored request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission
{
	/// The id of the submission.
	pub id: SubmissionId,

	/// When the request arrived.
	pub received_at: Timestamp,

	/// The user the request acted for.
	pub user_id: UserId,

	/// The token the request presented.
	pub token_id: TokenId,

	/// The API through which the request arrived.
	pub protocol: Protocol,

	/// The method of the API.
	pub method: String,

	/// The `listen_type` of the body, if it could be read.
	pub listen_type: Option<ListenType>,

	/// The number of listens in the body, if it could be counted.
	pub item_count: Option<u32>,

	/// The `Content-Type` header of the request.
	pub content_type: Option<String>,

	/// The `User-Agent` header of the request.
	pub user_agent: Option<String>,

	/// The body of the request, byte for byte.
	pub body: Vec<u8>,

	/// How the request was answered.
	pub outcome: SubmissionOutcome,

	/// When the body was parsed into listens, if it was.
	pub parsed_at: Option<Timestamp>,
}

/// The stored requests in two numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubmissionSummary
{
	/// How many requests are stored, rejected ones included.
	pub count: u32,

	/// When the most recent request arrived; `None` if there are none.
	pub last_received_at: Option<Timestamp>,
}

impl Database
{
	/// Stores a request with its body.
	///
	/// When this returns an id, the row is committed and synced to the disk:
	/// only then may the client be answered.
	///
	/// # Errors
	///
	/// Fails if the user or the token does not exist, or if the storage
	/// fails. The client must then get a server error, so that it sends the
	/// request again.
	pub fn insert_submission(
		&self,
		submission: &NewSubmission<'_>,
	) -> Result<SubmissionId, StorageError>
	{
		let (status, error) = match &submission.outcome
		{
			SubmissionOutcome::Accepted => (STATUS_ACCEPTED, None),
			SubmissionOutcome::Rejected {
				error,
			} => (STATUS_REJECTED, Some(error.as_str())),
		};

		let connection = self.connection();

		connection.execute(
			"INSERT INTO submissions (
				received_at, user_id, token_id, protocol, method, listen_type, item_count,
				content_type, user_agent, body, status, error
			)
			VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
			params![
				submission.received_at,
				submission.user_id,
				submission.token_id,
				submission.protocol,
				submission.method,
				submission.listen_type,
				submission.item_count,
				submission.content_type,
				submission.user_agent,
				submission.body,
				status,
				error,
			],
		)?;

		Ok(SubmissionId::new(connection.last_insert_rowid()))
	}

	/// Reads a stored request.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn submission(&self, id: SubmissionId) -> Result<Option<Submission>, StorageError>
	{
		let submission = self
			.connection()
			.query_row(
				"SELECT
					id, received_at, user_id, token_id, protocol, method, listen_type, item_count,
					content_type, user_agent, body, status, error, parsed_at
				FROM submissions
				WHERE id = ?1",
				[id],
				read_submission,
			)
			.optional()?;

		Ok(submission)
	}

	/// How many requests are stored and when the last one arrived.
	///
	/// # Errors
	///
	/// Fails if the storage fails.
	pub fn submission_summary(&self) -> Result<SubmissionSummary, StorageError>
	{
		let summary = self.connection().query_row(
			"SELECT count(*), max(received_at) FROM submissions",
			[],
			|row| {
				Ok(SubmissionSummary {
					count: row.get(0)?,
					last_received_at: row.get(1)?,
				})
			},
		)?;

		Ok(summary)
	}
}

/// Reads a submission from a row with the columns in the order of
/// [`Database::submission`].
fn read_submission(row: &Row<'_>) -> rusqlite::Result<Submission>
{
	/// The position of the `status` column.
	const STATUS_COLUMN: usize = 11;

	let status: String = row.get(STATUS_COLUMN)?;
	let error: Option<String> = row.get(12)?;

	let outcome = match (status.as_str(), error)
	{
		(STATUS_ACCEPTED, None) => SubmissionOutcome::Accepted,
		(STATUS_REJECTED, Some(error)) => SubmissionOutcome::Rejected {
			error,
		},
		_ =>
		{
			return Err(rusqlite::Error::FromSqlConversionFailure(
				STATUS_COLUMN,
				Type::Text,
				Box::new(UnknownName {
					kind: "submission status",
					name: status,
				}),
			));
		},
	};

	Ok(Submission {
		id: row.get(0)?,
		received_at: row.get(1)?,
		user_id: row.get(2)?,
		token_id: row.get(3)?,
		protocol: row.get(4)?,
		method: row.get(5)?,
		listen_type: row.get(6)?,
		item_count: row.get(7)?,
		content_type: row.get(8)?,
		user_agent: row.get(9)?,
		body: row.get(10)?,
		outcome,
		parsed_at: row.get(13)?,
	})
}

/// A stored name that this version of the program does not know.
#[derive(Debug)]
struct UnknownName
{
	/// What the name was expected to be.
	kind: &'static str,

	/// The stored text.
	name: String,
}

impl fmt::Display for UnknownName
{
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
	{
		write!(formatter, "unknown {} {:?}", self.kind, self.name)
	}
}

impl Error for UnknownName {}

impl ToSql for Protocol
{
	fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>>
	{
		Ok(ToSqlOutput::from(self.as_str()))
	}
}

impl FromSql for Protocol
{
	fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self>
	{
		let name = value.as_str()?;

		Self::from_name(name).ok_or_else(|| {
			FromSqlError::other(UnknownName {
				kind: "protocol",
				name: name.to_owned(),
			})
		})
	}
}

impl ToSql for ListenType
{
	fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>>
	{
		Ok(ToSqlOutput::from(self.as_str()))
	}
}

impl FromSql for ListenType
{
	fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self>
	{
		let name = value.as_str()?;

		Self::from_name(name).ok_or_else(|| {
			FromSqlError::other(UnknownName {
				kind: "listen type",
				name: name.to_owned(),
			})
		})
	}
}

#[cfg(test)]
mod tests
{
	use super::ListenType;
	use super::NewSubmission;
	use super::Protocol;
	use super::Submission;
	use super::SubmissionId;
	use super::SubmissionOutcome;
	use super::SubmissionSummary;
	use crate::error::StorageError;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;
	use crate::tokens::TokenId;
	use crate::users::UserId;

	/// A body of the form that a scrobbler sends for one finished track.
	const SINGLE_BODY: &[u8] = br#"{"listen_type":"single","payload":[{"listened_at":1796049531,"track_metadata":{"artist_name":"The Paper Lanterns","track_name":"Harbour Lights","release_name":"Low Tide"}}]}"#;

	/// A submission of [`SINGLE_BODY`] that was accepted.
	fn single(user_id: UserId, token_id: TokenId) -> NewSubmission<'static>
	{
		NewSubmission {
			received_at: Timestamp::from_seconds(1_796_049_700),
			user_id,
			token_id,
			protocol: Protocol::ListenBrainz,
			method: "submit-listens",
			listen_type: Some(ListenType::Single),
			item_count: Some(1),
			content_type: Some("application/json"),
			user_agent: Some("test-player/1.0"),
			body: SINGLE_BODY,
			outcome: SubmissionOutcome::Accepted,
		}
	}

	#[test]
	fn names_of_protocols_and_listen_types_are_stable()
	{
		for protocol in [Protocol::ListenBrainz, Protocol::Audioscrobbler]
		{
			assert_eq!(Protocol::from_name(protocol.as_str()), Some(protocol));
		}

		for listen_type in [
			ListenType::Single,
			ListenType::PlayingNow,
			ListenType::Import,
		]
		{
			assert_eq!(
				ListenType::from_name(listen_type.as_str()),
				Some(listen_type)
			);
		}

		assert_eq!(Protocol::ListenBrainz.as_str(), "listenbrainz");
		assert_eq!(Protocol::Audioscrobbler.as_str(), "audioscrobbler");
		assert_eq!(ListenType::Single.as_str(), "single");
		assert_eq!(ListenType::PlayingNow.as_str(), "playing_now");
		assert_eq!(ListenType::Import.as_str(), "import");
		assert_eq!(Protocol::from_name("ListenBrainz"), None);
		assert_eq!(ListenType::from_name(""), None);
	}

	#[test]
	fn an_accepted_submission_is_read_back_as_it_was_stored()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");
		let new = single(user.id, created.token.id);

		let id = test.database().insert_submission(&new).unwrap();

		assert_eq!(
			test.database().submission(id).unwrap(),
			Some(Submission {
				id,
				received_at: Timestamp::from_seconds(1_796_049_700),
				user_id: user.id,
				token_id: created.token.id,
				protocol: Protocol::ListenBrainz,
				method: "submit-listens".to_owned(),
				listen_type: Some(ListenType::Single),
				item_count: Some(1),
				content_type: Some("application/json".to_owned()),
				user_agent: Some("test-player/1.0".to_owned()),
				body: SINGLE_BODY.to_vec(),
				outcome: SubmissionOutcome::Accepted,
				parsed_at: None,
			})
		);
	}

	#[test]
	fn a_body_is_kept_byte_for_byte()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");

		// Every byte value, so also what is not valid UTF-8, a NUL and line
		// ends of both kinds; then insignificant JSON whitespace.
		let mut all_bytes: Vec<u8> = (0..=u8::MAX).collect();
		all_bytes.extend_from_slice(b"\r\n \t{ \"listen_type\" :\"single\" }\n\n");

		let bodies: [&[u8]; 4] = [
			&all_bytes,
			b"",
			" {\"track_name\":\"\u{41f}\u{435}\u{441}\u{43d}\u{44f} \u{1f3b6}\",\"artist_name\":\"Caf\u{e9} Noir\"}  ".as_bytes(),
			// The same text with a decomposed accent: it must not be normalized.
			"Cafe\u{301} Noir".as_bytes(),
		];

		for body in bodies
		{
			let id = test
				.database()
				.insert_submission(&NewSubmission {
					body,
					..single(user.id, created.token.id)
				})
				.unwrap();

			assert_eq!(test.database().submission(id).unwrap().unwrap().body, body);
		}
	}

	#[test]
	fn a_rejected_submission_keeps_its_body_and_the_reason()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");
		let body = b"this is not JSON";

		let id = test
			.database()
			.insert_submission(&NewSubmission {
				listen_type: None,
				item_count: None,
				content_type: None,
				user_agent: None,
				body,
				outcome: SubmissionOutcome::Rejected {
					error: "the body is not a JSON document".to_owned(),
				},
				..single(user.id, created.token.id)
			})
			.unwrap();

		let stored = test.database().submission(id).unwrap().unwrap();

		assert_eq!(stored.body, body);
		assert_eq!(stored.listen_type, None);
		assert_eq!(stored.item_count, None);
		assert_eq!(stored.content_type, None);
		assert_eq!(stored.user_agent, None);
		assert_eq!(
			stored.outcome,
			SubmissionOutcome::Rejected {
				error: "the body is not a JSON document".to_owned(),
			}
		);
	}

	#[test]
	fn every_listen_type_and_protocol_can_be_stored()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");

		for listen_type in [
			ListenType::Single,
			ListenType::PlayingNow,
			ListenType::Import,
		]
		{
			for protocol in [Protocol::ListenBrainz, Protocol::Audioscrobbler]
			{
				let id = test
					.database()
					.insert_submission(&NewSubmission {
						protocol,
						listen_type: Some(listen_type),
						item_count: Some(1_000),
						..single(user.id, created.token.id)
					})
					.unwrap();

				let stored = test.database().submission(id).unwrap().unwrap();

				assert_eq!(stored.protocol, protocol);
				assert_eq!(stored.listen_type, Some(listen_type));
				assert_eq!(stored.item_count, Some(1_000));
			}
		}
	}

	#[test]
	fn submissions_get_ids_in_the_order_of_arrival()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");
		let new = single(user.id, created.token.id);

		let first = test.database().insert_submission(&new).unwrap();
		let second = test.database().insert_submission(&new).unwrap();

		// The same body twice is two rows: nothing is deduplicated here.
		assert!(second > first);
		assert_eq!(
			test.database().submission(first).unwrap().unwrap().body,
			test.database().submission(second).unwrap().unwrap().body
		);
	}

	#[test]
	fn a_submission_needs_an_existing_user_and_token()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");

		assert!(matches!(
			test.database()
				.insert_submission(&single(UserId::new(999), created.token.id)),
			Err(StorageError::Sqlite(_))
		));
		assert!(matches!(
			test.database()
				.insert_submission(&single(user.id, TokenId::new(999))),
			Err(StorageError::Sqlite(_))
		));
		assert_eq!(
			test.database().submission(SubmissionId::new(1)).unwrap(),
			None
		);
	}

	#[test]
	fn an_unknown_id_finds_nothing()
	{
		let test = TestDatabase::new();

		assert_eq!(
			test.database().submission(SubmissionId::new(1)).unwrap(),
			None
		);
	}

	#[test]
	fn the_summary_counts_every_request_and_knows_the_latest()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");

		assert_eq!(
			test.database().submission_summary().unwrap(),
			SubmissionSummary {
				count: 0,
				last_received_at: None,
			}
		);

		// The requests are stored out of the order of their times: the
		// latest time wins, not the latest row.
		for (seconds, outcome) in [
			(5_000, SubmissionOutcome::Accepted),
			(
				9_000,
				SubmissionOutcome::Rejected {
					error: "a reason".to_owned(),
				},
			),
			(7_000, SubmissionOutcome::Accepted),
		]
		{
			test.database()
				.insert_submission(&NewSubmission {
					received_at: Timestamp::from_seconds(seconds),
					outcome,
					..single(user.id, created.token.id)
				})
				.unwrap();
		}

		assert_eq!(
			test.database().submission_summary().unwrap(),
			SubmissionSummary {
				count: 3,
				last_received_at: Some(Timestamp::from_seconds(9_000)),
			}
		);
	}

	#[test]
	fn a_stored_name_from_another_version_is_an_error_not_a_guess()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");
		let id = test
			.database()
			.insert_submission(&single(user.id, created.token.id))
			.unwrap();

		// The check constraints forbid such a row, so it takes switching
		// them off to imitate a file written by a later version.
		{
			let connection = test.database().connection();

			connection
				.pragma_update(None, "ignore_check_constraints", true)
				.unwrap();
			connection
				.execute(
					"UPDATE submissions SET listen_type = 'replay' WHERE id = ?1",
					[id],
				)
				.unwrap();
			connection
				.pragma_update(None, "ignore_check_constraints", false)
				.unwrap();
		}

		assert!(matches!(
			test.database().submission(id),
			Err(StorageError::Sqlite(
				rusqlite::Error::FromSqlConversionFailure(..)
			))
		));
	}

	#[test]
	fn the_schema_refuses_a_row_that_the_program_never_writes()
	{
		let test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");
		let id = test
			.database()
			.insert_submission(&single(user.id, created.token.id))
			.unwrap();
		let connection = test.database().connection();

		for statement in [
			"UPDATE submissions SET status = 'pending'",
			"UPDATE submissions SET status = 'rejected'",
			"UPDATE submissions SET error = 'a reason without a rejection'",
			"UPDATE submissions SET protocol = 'mpris'",
			"UPDATE submissions SET listen_type = 'replay'",
			"UPDATE submissions SET item_count = -1",
			"UPDATE submissions SET item_count = 'many'",
			"UPDATE submissions SET body = NULL",
		]
		{
			assert!(
				connection.execute(statement, []).is_err(),
				"{statement} must fail"
			);
		}

		drop(connection);

		assert_eq!(
			test.database().submission(id).unwrap().unwrap().outcome,
			SubmissionOutcome::Accepted
		);
	}

	#[test]
	fn submissions_survive_a_restart()
	{
		let mut test = TestDatabase::new();
		let (user, created) = test.user_with_token("mira");
		let id = test
			.database()
			.insert_submission(&single(user.id, created.token.id))
			.unwrap();
		let stored = test.database().submission(id).unwrap();

		test.reopen();

		assert!(stored.is_some());
		assert_eq!(test.database().submission(id).unwrap(), stored);
	}
}
