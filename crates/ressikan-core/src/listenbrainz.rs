//! A ListenBrainz `submit-listens` request: what its body carries, and how
//! it is stored.
//!
//! One function reads a body both ways: it says whether the body can be
//! accepted, and it gives the listens of an accepted body. So a body that
//! was accepted is, by construction, a body whose listens can be stored.
//!
//! A request is stored in one transaction: the body exactly as it arrived,
//! in `submissions`, and the listens that it carries. The client is
//! answered after the commit, so it is never told "ok" about a listen that
//! is not there. A body that is refused is stored too, without listens: it
//! shows what the client really sends.
//!
//! The reading is lenient on purpose. A client throws away a listen that
//! was refused, so a body is refused only when it is impossible to tell
//! which listens it carries: no known `listen_type`, no list of listens, a
//! listen without an artist, a title or a time. Everything else is taken as
//! it is; a field in a form that is not understood is simply not read, and
//! it stays in `additional_info` and in the stored body.
//!
//! The texts of the errors are those of the ListenBrainz server where the
//! condition is the same.

use rusqlite::TransactionBehavior;
use rusqlite::params;
use serde_json::Map;
use serde_json::Value;

use crate::database::Database;
use crate::error::StorageError;
use crate::listens::ListenFacts;
use crate::listens::ListenTally;
use crate::listens::insert_submitted_listens;
use crate::name_key::NameKey;
use crate::submissions::ListenType;
use crate::submissions::NewSubmission;
use crate::submissions::Protocol;
use crate::submissions::STATUS_ACCEPTED;
use crate::submissions::SubmissionId;
use crate::submissions::SubmissionOutcome;
use crate::submissions::insert_submission_row;
use crate::timestamp::Timestamp;
use crate::tokens::TokenId;
use crate::users::UserId;

/// The name of the method in `submissions`.
pub const SUBMIT_LISTENS_METHOD: &str = "submit-listens";

/// The largest number of listens in one request, as in ListenBrainz.
pub const MAXIMUM_LISTENS: usize = 1_000;

/// The largest whole number that a JSON number with a fraction holds
/// exactly: 2 to the power of 53.
const MAXIMUM_EXACT_FLOAT: f64 = 9_007_199_254_740_992.0;

/// What a `submit-listens` body carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenSubmission
{
	/// The `listen_type` of the body, if it has a known one. It is reported
	/// even for a body that is refused, as far as it can be read.
	pub listen_type: Option<ListenType>,

	/// The number of items in `payload`, if it is a list.
	pub item_count: Option<u32>,

	/// The listens to store, in the order of the items, or the reason why
	/// the body cannot be accepted. A `playing_now` body is accepted and
	/// carries no listens: the track has only begun.
	pub listens: Result<Vec<ListenFacts>, String>,
}

/// A `submit-listens` request as it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceivedListens<'a>
{
	/// When the request arrived.
	pub received_at: Timestamp,

	/// The user the request acts for.
	pub user_id: UserId,

	/// The token the request presented.
	pub token_id: TokenId,

	/// The `Content-Type` header of the request.
	pub content_type: Option<&'a str>,

	/// The `User-Agent` header of the request.
	pub user_agent: Option<&'a str>,

	/// The body of the request, byte for byte.
	pub body: &'a [u8],
}

/// How a `submit-listens` request was stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredListens
{
	/// The stored request.
	pub submission_id: SubmissionId,

	/// Why the body was refused; `None` if it was accepted. The client is
	/// answered with this reason, and the same text is stored.
	pub problem: Option<String>,

	/// How the listens of an accepted body were stored. A listen that the
	/// database had already is not an error: the answer is "ok" all the
	/// same.
	pub listens: ListenTally,
}

/// A stored body from which no listens could be read, although the client
/// was told that it was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableSubmission
{
	/// The stored request.
	pub submission_id: SubmissionId,

	/// Why the body cannot be read.
	pub problem: String,
}

/// What reading the stored bodies that were waiting for it did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingSubmissionsReport
{
	/// The submissions whose listens are stored now.
	pub submissions: u32,

	/// How their listens were stored.
	pub listens: ListenTally,

	/// The submissions that are still waiting: their bodies cannot be read
	/// by the rules of this version of the program.
	pub unreadable: Vec<UnreadableSubmission>,
}

impl Database
{
	/// Stores a `submit-listens` request: its body as it arrived and, if
	/// the body is accepted, the listens that it carries.
	///
	/// When this returns, everything is committed and synced to the disk:
	/// only then may the client be answered, with a success or with the
	/// reason of the refusal.
	///
	/// # Errors
	///
	/// Fails if the user or the token does not exist, or if the storage
	/// fails; nothing is stored then. The client must get a server error,
	/// so that it sends the request again.
	pub fn receive_listens(
		&self,
		request: &ReceivedListens<'_>,
	) -> Result<StoredListens, StorageError>
	{
		// The body is read before the connection is taken.
		let parsed = parse_submit_listens(request.body);
		let (outcome, listens) = match parsed.listens
		{
			Ok(listens) => (SubmissionOutcome::Accepted, listens),
			Err(problem) => (
				SubmissionOutcome::Rejected {
					error: problem,
				},
				Vec::new(),
			),
		};
		// A body that carries listens is parsed here and now. The track
		// that plays now carries none, and a refused body is never parsed.
		let parsed_at = (!listens.is_empty()).then_some(request.received_at);
		let submission = NewSubmission {
			received_at: request.received_at,
			user_id: request.user_id,
			token_id: request.token_id,
			protocol: Protocol::ListenBrainz,
			method: SUBMIT_LISTENS_METHOD,
			listen_type: parsed.listen_type,
			item_count: parsed.item_count,
			content_type: request.content_type,
			user_agent: request.user_agent,
			body: request.body,
			outcome,
		};

		let mut connection = self.connection();
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
		let submission_id = insert_submission_row(&transaction, &submission, parsed_at)?;
		let tally =
			insert_submitted_listens(&transaction, request.user_id, submission_id, &listens)?;

		transaction.commit()?;

		Ok(StoredListens {
			submission_id,
			problem: match submission.outcome
			{
				SubmissionOutcome::Accepted => None,
				SubmissionOutcome::Rejected {
					error,
				} => Some(error),
			},
			listens: tally,
		})
	}

	/// Reads the listens out of the stored bodies that were accepted and
	/// not parsed yet: those that an earlier version of the program
	/// received when it only kept the bodies.
	///
	/// Every submission is a transaction of its own, in the order of
	/// arrival. Doing it again adds nothing.
	///
	/// # Errors
	///
	/// Fails if the storage fails. A body that cannot be read is not an
	/// error of this function: it is reported and left waiting.
	pub fn parse_pending_submissions(
		&self,
		parsed_at: Timestamp,
	) -> Result<PendingSubmissionsReport, StorageError>
	{
		let pending: Vec<SubmissionId> = {
			let connection = self.connection();
			let mut statement = connection.prepare(
				"SELECT id
				FROM submissions
				WHERE
					status = ?1 AND parsed_at IS NULL AND protocol = ?2 AND method = ?3
					AND listen_type IN (?4, ?5)
				ORDER BY id",
			)?;

			statement
				.query_map(
					params![
						STATUS_ACCEPTED,
						Protocol::ListenBrainz,
						SUBMIT_LISTENS_METHOD,
						ListenType::Single,
						ListenType::Import,
					],
					|row| row.get(0),
				)?
				.collect::<Result<_, _>>()?
		};

		let mut report = PendingSubmissionsReport::default();

		for submission_id in pending
		{
			let body: Vec<u8> = self.connection().query_row(
				"SELECT body FROM submissions WHERE id = ?1",
				[submission_id],
				|row| row.get(0),
			)?;

			match parse_submit_listens(&body).listens
			{
				Ok(listens) =>
				{
					let tally =
						self.record_listens_of_submission(submission_id, &listens, parsed_at)?;

					report.submissions += 1;
					report.listens.added += tally.added;
					report.listens.repeated += tally.repeated;
				},
				Err(problem) => report.unreadable.push(UnreadableSubmission {
					submission_id,
					problem,
				}),
			}
		}

		Ok(report)
	}
}

/// Reads a `submit-listens` body.
#[must_use]
pub fn parse_submit_listens(body: &[u8]) -> ListenSubmission
{
	let document: Value = match serde_json::from_slice(body)
	{
		Ok(document) => document,
		Err(error) =>
		{
			return ListenSubmission {
				listen_type: None,
				item_count: None,
				listens: Err(format!("Cannot parse JSON document: {error}")),
			};
		},
	};

	let Value::Object(document) = document
	else
	{
		return ListenSubmission {
			listen_type: None,
			item_count: None,
			listens: Err(
				"Invalid JSON document submitted. Top level of JSON document should be a json object."
					.to_owned(),
			),
		};
	};

	let listen_type = document
		.get("listen_type")
		.and_then(Value::as_str)
		.and_then(ListenType::from_name);
	let payload = document.get("payload").and_then(Value::as_array);

	ListenSubmission {
		listen_type,
		item_count: payload.map(|items| u32::try_from(items.len()).unwrap_or(u32::MAX)),
		listens: read_payload(listen_type, payload.map(Vec::as_slice)),
	}
}

/// The listens of a document with this type and this payload, or the first
/// reason why it cannot be accepted.
fn read_payload(
	listen_type: Option<ListenType>,
	payload: Option<&[Value]>,
) -> Result<Vec<ListenFacts>, String>
{
	let Some(payload) = payload
	else
	{
		return Err("The payload in the JSON document should be a list of listens.".to_owned());
	};

	if payload.is_empty()
	{
		return Err("JSON document does not contain any listens.".to_owned());
	}

	if payload.len() > MAXIMUM_LISTENS
	{
		return Err(format!(
			"Too many listens. You may not submit more than {MAXIMUM_LISTENS} listens at once."
		));
	}

	let Some(listen_type) = listen_type
	else
	{
		return Err("JSON document requires a valid listen_type key.".to_owned());
	};

	if listen_type != ListenType::Import && payload.len() > 1
	{
		return Err(
			"JSON document contains more than listen for a single/playing_now. It should contain \
			 only one."
				.to_owned(),
		);
	}

	let mut listens = Vec::new();

	for (index, item) in payload.iter().enumerate()
	{
		match read_item(item, listen_type)
		{
			Ok(Some(listen)) => listens.push(listen),
			Ok(None) =>
			{},
			// With one listen there is nothing to point at.
			Err(problem) if payload.len() == 1 => return Err(problem.to_owned()),
			Err(problem) => return Err(format!("payload[{index}]: {problem}")),
		}
	}

	Ok(listens)
}

/// The listen that an item of `payload` carries, or the reason why it is
/// not a listen that can be kept. `None` for the track that plays now: it
/// is checked like a listen, but it is not one yet.
fn read_item(item: &Value, listen_type: ListenType) -> Result<Option<ListenFacts>, &'static str>
{
	let Some(item) = item.as_object()
	else
	{
		return Err("A listen should be a JSON object.");
	};

	// The track that plays now has no time yet; a listen has to have one.
	let listened_at = if listen_type == ListenType::PlayingNow
	{
		None
	}
	else
	{
		match item.get("listened_at")
		{
			None =>
			{
				return Err("JSON document must contain the key listened_at at the top level.");
			},
			Some(listened_at) => Some(read_time(listened_at)?),
		}
	};

	let Some(metadata) = item.get("track_metadata").and_then(Value::as_object)
	else
	{
		return Err("JSON document must contain the key track_metadata at the top level.");
	};

	let Some(track_name) = name_of(metadata, "track_name")
	else
	{
		return Err("JSON document does not contain required track_metadata.track_name.");
	};

	let Some(artist_name) = name_of(metadata, "artist_name")
	else
	{
		return Err("JSON document does not contain required track_metadata.artist_name.");
	};

	let Some(listened_at) = listened_at
	else
	{
		return Ok(None);
	};

	let additional_info = metadata.get("additional_info");
	// What is not an object has no fields to read, but it is kept as sent.
	let details = additional_info.and_then(Value::as_object);
	let text_detail = |key: &str| {
		details
			.and_then(|details| details.get(key))
			.and_then(Value::as_str)
			.map(str::to_owned)
	};

	Ok(Some(ListenFacts {
		listened_at,
		artist_name: artist_name.to_owned(),
		track_name: track_name.to_owned(),
		album_name: metadata
			.get("release_name")
			.and_then(Value::as_str)
			.map(str::to_owned),
		// The protocol has no field for the album artist; clients that
		// know it put it here, as the importers of ListenBrainz itself do.
		album_artist_name: text_detail("release_artist_name"),
		recording_mbid: text_detail("recording_mbid"),
		release_mbid: text_detail("release_mbid"),
		artist_mbids: details
			.and_then(|details| details.get("artist_mbids"))
			.and_then(Value::as_array)
			.map(|ids| {
				ids.iter()
					.filter_map(Value::as_str)
					.map(str::to_owned)
					.collect()
			})
			.unwrap_or_default(),
		track_number: details
			.and_then(|details| details.get("tracknumber"))
			.and_then(read_track_number),
		duration_ms: details.and_then(read_duration),
		additional_info: additional_info
			.filter(|value| !value.is_null())
			.map(Value::to_string),
	}))
}

/// The text under the key, if it is a name: a string with more than
/// whitespace.
fn name_of<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str>
{
	object
		.get(key)
		.and_then(Value::as_str)
		.filter(|text| !NameKey::of(text).is_empty())
}

/// Reads the value of `listened_at`.
///
/// ListenBrainz passes the value through `int()` of Python, so besides a
/// whole number it takes a number with a fraction, which loses the
/// fraction, and a string of digits. A client that sends one of those works
/// with ListenBrainz, so it must work here too.
fn read_time(value: &Value) -> Result<Timestamp, &'static str>
{
	/// The value is not a time after the epoch.
	const NOT_A_TIME: &str = "JSON document must contain a positive int value for listened_at.";

	/// The value is a number of seconds that no clock will ever show.
	const TOO_HIGH: &str = "Value for key listened_at is too high.";

	let seconds = match value
	{
		Value::Number(number) =>
		{
			if let Some(seconds) = number.as_u64()
			{
				i64::try_from(seconds).map_err(|_| TOO_HIGH)?
			}
			else if number.is_i64()
			{
				// A negative whole number: `as_u64` took all the others.
				return Err(NOT_A_TIME);
			}
			else
			{
				whole_part(number.as_f64().ok_or(NOT_A_TIME)?).map_err(|problem| match problem
				{
					NotWhole::TooHigh => TOO_HIGH,
					NotWhole::NotANumber | NotWhole::Negative => NOT_A_TIME,
				})?
			}
		},
		Value::String(text) => text.trim().parse::<i64>().map_err(|_| NOT_A_TIME)?,
		_ => return Err(NOT_A_TIME),
	};

	if seconds > 0
	{
		Ok(Timestamp::from_seconds(seconds))
	}
	else
	{
		Err(NOT_A_TIME)
	}
}

/// Why a number with a fraction has no whole part to use.
enum NotWhole
{
	/// It is not finite.
	NotANumber,

	/// It is below zero.
	Negative,

	/// It is beyond what such a number holds exactly.
	TooHigh,
}

/// The whole part of a number with a fraction that is not negative, as
/// `int()` of Python gives it.
fn whole_part(number: f64) -> Result<i64, NotWhole>
{
	if !number.is_finite()
	{
		return Err(NotWhole::NotANumber);
	}

	if number < 0.0
	{
		return Err(NotWhole::Negative);
	}

	if number >= MAXIMUM_EXACT_FLOAT
	{
		return Err(NotWhole::TooHigh);
	}

	// The number is checked to lie between 0 and 2^53, where the cast
	// is exact after `trunc`.
	#[expect(
		clippy::cast_possible_truncation,
		reason = "the value is checked to be a whole number between 0 and 2^53"
	)]
	let whole = number.trunc() as i64;

	Ok(whole)
}

/// Reads `tracknumber`: clients send a number, a string of a number, or a
/// string like `3/12`. It is kept as text in every case.
fn read_track_number(value: &Value) -> Option<String>
{
	match value
	{
		Value::String(text) => Some(text.clone()),
		Value::Number(number) => Some(number.to_string()),
		_ => None,
	}
}

/// Reads the length of the track in milliseconds: `duration_ms`, or
/// `duration` in seconds. A value that is not a positive number is not a
/// length.
fn read_duration(details: &Map<String, Value>) -> Option<i64>
{
	if let Some(milliseconds) = details.get("duration_ms").and_then(read_positive_number)
	{
		return Some(milliseconds);
	}

	details
		.get("duration")
		.and_then(read_positive_number)
		.and_then(|seconds| seconds.checked_mul(1_000))
}

/// Reads a positive number as ListenBrainz does, with `int(float(value))`:
/// a number or a string of a number, without its fraction.
fn read_positive_number(value: &Value) -> Option<i64>
{
	let number = match value
	{
		Value::Number(number) => number.as_f64()?,
		Value::String(text) => text.trim().parse::<f64>().ok()?,
		_ => return None,
	};

	whole_part(number).ok().filter(|&whole| whole > 0)
}

#[cfg(test)]
mod tests
{
	use serde_json::Value;
	use serde_json::json;

	use super::ListenSubmission;
	use super::MAXIMUM_LISTENS;
	use super::parse_submit_listens;
	use crate::listens::ListenFacts;
	use crate::submissions::ListenType;
	use crate::timestamp::Timestamp;

	/// An item of `payload` with made-up names and the given time.
	fn item(listened_at: Value) -> Value
	{
		json!({
			"listened_at": listened_at,
			"track_metadata": {
				"artist_name": "The Paper Lanterns",
				"track_name": "Harbour Lights",
			},
		})
	}

	/// The listen that [`item`] carries when its time is this second.
	fn plain_listen(listened_at: i64) -> ListenFacts
	{
		ListenFacts {
			listened_at: Timestamp::from_seconds(listened_at),
			artist_name: "The Paper Lanterns".to_owned(),
			track_name: "Harbour Lights".to_owned(),
			album_name: None,
			album_artist_name: None,
			recording_mbid: None,
			release_mbid: None,
			artist_mbids: Vec::new(),
			track_number: None,
			duration_ms: None,
			additional_info: None,
		}
	}

	/// The reading of a document given as a JSON value.
	fn parse_value(document: &Value) -> ListenSubmission
	{
		parse_submit_listens(document.to_string().as_bytes())
	}

	/// The reading of a `single` with this item: its listen or the problem.
	fn single(item: Value) -> Result<ListenFacts, String>
	{
		parse_value(&json!({ "listen_type": "single", "payload": [item] }))
			.listens
			.map(|mut listens| {
				assert_eq!(listens.len(), 1);

				listens.remove(0)
			})
	}

	/// The listen of a `single` with this `track_metadata`.
	fn single_with_metadata(metadata: Value) -> ListenFacts
	{
		single(json!({ "listened_at": 1_796_049_531, "track_metadata": metadata })).unwrap()
	}

	/// The listen of a `single` with this `additional_info`.
	fn single_with_details(additional_info: Value) -> ListenFacts
	{
		single_with_metadata(json!({
			"artist_name": "The Paper Lanterns",
			"track_name": "Harbour Lights",
			"additional_info": additional_info,
		}))
	}

	#[test]
	fn a_single_listen_is_accepted_and_read()
	{
		assert_eq!(
			parse_value(&json!({
				"listen_type": "single",
				"payload": [item(json!(1_796_049_531))],
			})),
			ListenSubmission {
				listen_type: Some(ListenType::Single),
				item_count: Some(1),
				listens: Ok(vec![plain_listen(1_796_049_531)]),
			}
		);
	}

	#[test]
	fn everything_that_skewffle_sends_is_read()
	{
		// The body of a finished track exactly as skewffle serializes it,
		// with made-up names and ids.
		let body = concat!(
			r#"{"listen_type":"single","payload":[{"listened_at":1796049531,"track_metadata":{"#,
			r#""artist_name":"The Paper Lanterns","track_name":"Harbour Lights (feat. Mira K.)","#,
			r#""release_name":"Low Tide","additional_info":{"media_player":"MPD","#,
			r#""submission_client":"Skewffle","submission_client_version":"0.1.0","#,
			r#""duration_ms":215347,"tracknumber":3,"#,
			r#""recording_mbid":"5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b","#,
			r#""release_mbid":"8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f","#,
			r#""artist_mbids":["1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d"]}}}]}"#,
		);

		let submission = parse_submit_listens(body.as_bytes());
		let listens = submission.listens.unwrap();

		assert_eq!(listens.len(), 1);
		assert_eq!(
			listens[0],
			ListenFacts {
				listened_at: Timestamp::from_seconds(1_796_049_531),
				artist_name: "The Paper Lanterns".to_owned(),
				track_name: "Harbour Lights (feat. Mira K.)".to_owned(),
				album_name: Some("Low Tide".to_owned()),
				album_artist_name: None,
				recording_mbid: Some("5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b".to_owned()),
				release_mbid: Some("8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f".to_owned()),
				artist_mbids: vec!["1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d".to_owned()],
				track_number: Some("3".to_owned()),
				duration_ms: Some(215_347),
				// The same object in compact form; the keys are in the
				// order of the alphabet.
				additional_info: Some(
					concat!(
						r#"{"artist_mbids":["1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d"],"#,
						r#""duration_ms":215347,"media_player":"MPD","#,
						r#""recording_mbid":"5b1f7b0e-6a0d-4a2e-9f0b-2d1c3e4f5a6b","#,
						r#""release_mbid":"8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f","#,
						r#""submission_client":"Skewffle","submission_client_version":"0.1.0","#,
						r#""tracknumber":3}"#,
					)
					.to_owned()
				),
			}
		);
	}

	#[test]
	fn a_line_of_the_scrobble_file_of_skewffle_brings_its_album_artist()
	{
		let listen = single_with_details(json!({
			"media_player": "MPD",
			"release_artist_name": "Various Artists",
		}));

		assert_eq!(listen.album_artist_name.as_deref(), Some("Various Artists"));
	}

	#[test]
	fn names_are_taken_as_they_were_sent()
	{
		let listen = single_with_metadata(json!({
			"artist_name": " The  Paper Lanterns ",
			"track_name": "Cafe\u{301} at Night\t",
			"release_name": "  ",
			"additional_info": {
				"release_artist_name": "",
				"recording_mbid": "NOT-AN-ID",
				"release_mbid": "",
				"artist_mbids": ["5B1F7B0E-6A0D-4A2E-9F0B-2D1C3E4F5A6B", ""],
			},
		}));

		assert_eq!(listen.artist_name, " The  Paper Lanterns ");
		assert_eq!(listen.track_name, "Cafe\u{301} at Night\t");
		// Not even an empty text is turned into "nothing": the catalog
		// decides what a blank album means.
		assert_eq!(listen.album_name.as_deref(), Some("  "));
		assert_eq!(listen.album_artist_name.as_deref(), Some(""));
		assert_eq!(listen.recording_mbid.as_deref(), Some("NOT-AN-ID"));
		assert_eq!(listen.release_mbid.as_deref(), Some(""));
		assert_eq!(
			listen.artist_mbids,
			["5B1F7B0E-6A0D-4A2E-9F0B-2D1C3E4F5A6B", ""]
		);
	}

	#[test]
	fn a_field_in_a_form_that_is_not_understood_is_not_read_and_not_a_reason_to_refuse()
	{
		let listen = single_with_metadata(json!({
			"artist_name": "The Paper Lanterns",
			"track_name": "Harbour Lights",
			"release_name": 7,
			"additional_info": {
				"release_artist_name": ["Various Artists"],
				"recording_mbid": null,
				"release_mbid": { "id": "8c2e9d1f-7b3a-4c5d-8e6f-0a1b2c3d4e5f" },
				"artist_mbids": "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d",
				"tracknumber": [3],
				"duration_ms": "long",
				"duration": -4,
			},
		}));

		assert_eq!(
			ListenFacts {
				additional_info: None,
				..listen.clone()
			},
			plain_listen(1_796_049_531)
		);
		// All of it is still there, as it was sent.
		assert!(
			listen
				.additional_info
				.unwrap()
				.contains(r#""tracknumber":[3]"#)
		);
	}

	#[test]
	fn additional_info_is_kept_whatever_it_is()
	{
		assert_eq!(
			single_with_details(json!({ "b": [1, 2.5, "x"], "a": { "nested": null } }))
				.additional_info
				.as_deref(),
			Some(r#"{"a":{"nested":null},"b":[1,2.5,"x"]}"#)
		);
		assert_eq!(
			single_with_details(json!({})).additional_info.as_deref(),
			Some("{}")
		);
		// Not an object: nothing to read, but it is not thrown away.
		assert_eq!(
			single_with_details(json!("not even an object"))
				.additional_info
				.as_deref(),
			Some(r#""not even an object""#)
		);
		assert_eq!(single_with_details(json!(null)).additional_info, None);
		assert_eq!(plain_listen(1).additional_info, None);
	}

	#[test]
	fn the_track_number_is_text_in_the_words_of_the_client()
	{
		for (sent, read) in [
			(json!(3), Some("3")),
			(json!("3"), Some("3")),
			(json!("03"), Some("03")),
			(json!("3/12"), Some("3/12")),
			(json!("A1"), Some("A1")),
			(json!(null), None),
			(json!(true), None),
		]
		{
			assert_eq!(
				single_with_details(json!({ "tracknumber": sent }))
					.track_number
					.as_deref(),
				read
			);
		}
	}

	#[test]
	fn the_length_is_read_in_milliseconds_or_in_seconds()
	{
		for (details, milliseconds) in [
			(json!({ "duration_ms": 215_347 }), Some(215_347)),
			(json!({ "duration_ms": 215_347.9 }), Some(215_347)),
			(json!({ "duration_ms": "215347" }), Some(215_347)),
			(json!({ "duration": 215 }), Some(215_000)),
			(json!({ "duration": "215.6" }), Some(215_000)),
			// Milliseconds win if both are sent.
			(
				json!({ "duration_ms": 215_347, "duration": 100 }),
				Some(215_347),
			),
			// A length that is not one leaves the other to be read.
			(json!({ "duration_ms": 0, "duration": 215 }), Some(215_000)),
			(json!({ "duration_ms": 0 }), None),
			(json!({ "duration_ms": -5 }), None),
			(json!({ "duration": "long" }), None),
			(json!({ "duration": 1e300 }), None),
			(json!({}), None),
		]
		{
			assert_eq!(
				single_with_details(details.clone()).duration_ms,
				milliseconds,
				"{details}"
			);
		}
	}

	#[test]
	fn playing_now_is_accepted_and_carries_no_listen()
	{
		let without_time = json!({
			"listen_type": "playing_now",
			"payload": [{
				"track_metadata": {
					"artist_name": "The Paper Lanterns",
					"track_name": "Harbour Lights",
				},
			}],
		});

		assert_eq!(
			parse_value(&without_time),
			ListenSubmission {
				listen_type: Some(ListenType::PlayingNow),
				item_count: Some(1),
				listens: Ok(Vec::new()),
			}
		);

		// A time is not a reason to lose the notification either, and it
		// does not make it a listen.
		let with_time = json!({
			"listen_type": "playing_now",
			"payload": [item(json!(1_796_049_531))],
		});

		assert_eq!(parse_value(&with_time).listens, Ok(Vec::new()));

		// But it is checked like a listen.
		let without_title = json!({
			"listen_type": "playing_now",
			"payload": [{ "track_metadata": { "artist_name": "The Paper Lanterns" } }],
		});

		assert_eq!(
			parse_value(&without_title).listens,
			Err("JSON document does not contain required track_metadata.track_name.".to_owned())
		);
	}

	#[test]
	fn an_import_takes_up_to_the_limit_of_listens()
	{
		let items: Vec<Value> = (0..MAXIMUM_LISTENS)
			.map(|index| item(json!(1_796_000_000 + index)))
			.collect();

		let submission = parse_value(&json!({ "listen_type": "import", "payload": items }));

		assert_eq!(submission.listen_type, Some(ListenType::Import));
		assert_eq!(submission.item_count, Some(1_000));

		let listens = submission.listens.unwrap();

		assert_eq!(listens.len(), 1_000);
		assert_eq!(listens[0], plain_listen(1_796_000_000));
		assert_eq!(listens[999], plain_listen(1_796_000_999));

		let mut too_many = items;
		too_many.push(item(json!(1_797_000_000)));

		assert_eq!(
			parse_value(&json!({ "listen_type": "import", "payload": too_many })),
			ListenSubmission {
				listen_type: Some(ListenType::Import),
				item_count: Some(1_001),
				listens: Err(
					"Too many listens. You may not submit more than 1000 listens at once."
						.to_owned()
				),
			}
		);
	}

	#[test]
	fn what_else_a_listen_carries_does_not_matter()
	{
		let rich = json!({
			"listen_type": "single",
			"payload": [{
				"listened_at": 1_796_049_531,
				"unknown_key": [1, 2, 3],
				"track_metadata": {
					"artist_name": "The Paper Lanterns",
					"track_name": "Harbour Lights",
					"release_name": null,
					"another_unknown_key": {},
				},
			}],
			"yet_another_unknown_key": true,
		});

		assert_eq!(
			parse_value(&rich).listens,
			Ok(vec![plain_listen(1_796_049_531)])
		);
	}

	#[test]
	fn a_body_that_is_not_a_json_object_is_refused()
	{
		for body in ["", "not JSON", "{\"listen_type\":", "\u{feff}{}"]
		{
			let submission = parse_submit_listens(body.as_bytes());

			assert_eq!(submission.listen_type, None);
			assert_eq!(submission.item_count, None);
			assert!(
				submission
					.listens
					.is_err_and(|problem| problem.starts_with("Cannot parse JSON document: ")),
				"{body:?}"
			);
		}

		// Bytes that are not UTF-8.
		assert!(
			parse_submit_listens(b"{\"listen_type\":\"\xff\"}")
				.listens
				.is_err()
		);

		for body in ["[]", "null", "42", "\"single\""]
		{
			assert_eq!(
				parse_submit_listens(body.as_bytes()),
				ListenSubmission {
					listen_type: None,
					item_count: None,
					listens: Err(
						"Invalid JSON document submitted. Top level of JSON document should be a json \
						 object."
							.to_owned()
					),
				},
				"{body}"
			);
		}
	}

	#[test]
	fn the_payload_must_be_a_list_with_listens()
	{
		for document in [
			json!({ "listen_type": "single" }),
			json!({ "listen_type": "single", "payload": null }),
			json!({ "listen_type": "single", "payload": item(json!(1_796_049_531)) }),
		]
		{
			assert_eq!(
				parse_value(&document),
				ListenSubmission {
					listen_type: Some(ListenType::Single),
					item_count: None,
					listens: Err(
						"The payload in the JSON document should be a list of listens.".to_owned()
					),
				}
			);
		}

		assert_eq!(
			parse_value(&json!({ "listen_type": "import", "payload": [] })),
			ListenSubmission {
				listen_type: Some(ListenType::Import),
				item_count: Some(0),
				listens: Err("JSON document does not contain any listens.".to_owned()),
			}
		);
	}

	#[test]
	fn the_listen_type_must_be_a_known_one()
	{
		for document in [
			json!({ "payload": [item(json!(1_796_049_531))] }),
			json!({ "listen_type": "replay", "payload": [item(json!(1_796_049_531))] }),
			json!({ "listen_type": "Single", "payload": [item(json!(1_796_049_531))] }),
			json!({ "listen_type": 1, "payload": [item(json!(1_796_049_531))] }),
		]
		{
			assert_eq!(
				parse_value(&document),
				ListenSubmission {
					listen_type: None,
					item_count: Some(1),
					listens: Err("JSON document requires a valid listen_type key.".to_owned()),
				}
			);
		}
	}

	#[test]
	fn single_and_playing_now_carry_one_listen()
	{
		for listen_type in ["single", "playing_now"]
		{
			let submission = parse_value(&json!({
				"listen_type": listen_type,
				"payload": [item(json!(1_796_049_531)), item(json!(1_796_049_800))],
			}));

			assert_eq!(submission.item_count, Some(2));
			assert_eq!(
				submission.listens,
				Err(
					"JSON document contains more than listen for a single/playing_now. It should \
					 contain only one."
						.to_owned()
				)
			);
		}
	}

	#[test]
	fn a_listen_needs_an_artist_and_a_title()
	{
		let with_metadata = |metadata: Value| {
			single(json!({ "listened_at": 1_796_049_531, "track_metadata": metadata })).unwrap_err()
		};

		for metadata in [
			json!({ "artist_name": "The Paper Lanterns" }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": "" }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": "  \t" }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": "\u{a0}" }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": null }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": 7 }),
		]
		{
			assert_eq!(
				with_metadata(metadata),
				"JSON document does not contain required track_metadata.track_name."
			);
		}

		for metadata in [
			json!({ "track_name": "Harbour Lights" }),
			json!({ "track_name": "Harbour Lights", "artist_name": "" }),
			json!({ "track_name": "Harbour Lights", "artist_name": ["The Paper Lanterns"] }),
		]
		{
			assert_eq!(
				with_metadata(metadata),
				"JSON document does not contain required track_metadata.artist_name."
			);
		}

		for item in [
			json!({ "listened_at": 1_796_049_531 }),
			json!({ "listened_at": 1_796_049_531, "track_metadata": null }),
			json!({ "listened_at": 1_796_049_531, "track_metadata": "Harbour Lights" }),
		]
		{
			assert_eq!(
				single(item).unwrap_err(),
				"JSON document must contain the key track_metadata at the top level."
			);
		}

		for item in [json!(null), json!("a listen"), json!([])]
		{
			assert_eq!(
				single(item).unwrap_err(),
				"A listen should be a JSON object."
			);
		}
	}

	#[test]
	fn a_time_is_read_in_every_form_that_listenbrainz_takes()
	{
		for (listened_at, seconds) in [
			(json!(1), 1),
			(json!(1_796_049_531), 1_796_049_531),
			// A fraction is dropped, as `int()` of Python drops it.
			(json!(1_796_049_531.75), 1_796_049_531),
			(json!(1.796_049_531e9), 1_796_049_531),
			(json!("1796049531"), 1_796_049_531),
			(json!(" 1796049531 "), 1_796_049_531),
			(json!(i64::MAX), i64::MAX),
		]
		{
			assert_eq!(
				single(item(listened_at.clone())).map(|listen| listen.listened_at.as_seconds()),
				Ok(seconds),
				"{listened_at}"
			);
		}
	}

	#[test]
	fn a_listen_needs_a_time_after_the_epoch()
	{
		for listened_at in [
			json!(0),
			json!(-1_796_049_531),
			json!(0.5),
			json!(-3.5),
			json!(""),
			json!("yesterday"),
			json!("1796049531.75"),
			json!("-5"),
			json!(null),
			json!(true),
			json!([1_796_049_531]),
		]
		{
			assert_eq!(
				single(item(listened_at.clone())).unwrap_err(),
				"JSON document must contain a positive int value for listened_at.",
				"{listened_at}"
			);
		}

		// More seconds than a time can count.
		for listened_at in [json!(u64::MAX), json!(1e300)]
		{
			assert_eq!(
				single(item(listened_at.clone())).unwrap_err(),
				"Value for key listened_at is too high.",
				"{listened_at}"
			);
		}

		assert_eq!(
			single(json!({
				"track_metadata": {
					"artist_name": "The Paper Lanterns",
					"track_name": "Harbour Lights",
				},
			}))
			.unwrap_err(),
			"JSON document must contain the key listened_at at the top level."
		);
	}

	#[test]
	fn a_problem_in_an_import_names_the_listen_and_takes_the_whole_body()
	{
		let submission = parse_value(&json!({
			"listen_type": "import",
			"payload": [
				item(json!(1_796_049_531)),
				item(json!(1_796_049_800)),
				{
					"listened_at": 1_796_050_000,
					"track_metadata": { "artist_name": "The Paper Lanterns" },
				},
				item(json!(0)),
			],
		}));

		assert_eq!(submission.listen_type, Some(ListenType::Import));
		assert_eq!(submission.item_count, Some(4));
		// No listen of a refused body is stored: the client is told that
		// the body was not taken, so it must not be taken in part.
		assert_eq!(
			submission.listens,
			Err(
				"payload[2]: JSON document does not contain required track_metadata.track_name."
					.to_owned()
			)
		);
	}
}

#[cfg(test)]
mod storage_tests
{
	use serde_json::Value;
	use serde_json::json;

	use super::PendingSubmissionsReport;
	use super::ReceivedListens;
	use super::SUBMIT_LISTENS_METHOD;
	use super::StoredListens;
	use super::UnreadableSubmission;
	use crate::database::Database;
	use crate::error::StorageError;
	use crate::listens::Listen;
	use crate::listens::ListenTally;
	use crate::submissions::ListenType;
	use crate::submissions::NewSubmission;
	use crate::submissions::Protocol;
	use crate::submissions::SubmissionId;
	use crate::submissions::SubmissionOutcome;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;
	use crate::tokens::TokenId;
	use crate::users::UserId;

	/// When the requests of the tests arrive.
	const RECEIVED_AT: Timestamp = Timestamp::from_seconds(5_000);

	/// When the waiting bodies of the tests are parsed.
	const PARSED_AT: Timestamp = Timestamp::from_seconds(6_000);

	/// An item of `payload` with made-up names.
	fn item(listened_at: i64, artist: &str, track: &str) -> Value
	{
		json!({
			"listened_at": listened_at,
			"track_metadata": { "artist_name": artist, "track_name": track },
		})
	}

	/// The body of a finished track.
	fn single(listened_at: i64, artist: &str, track: &str) -> String
	{
		json!({ "listen_type": "single", "payload": [item(listened_at, artist, track)] })
			.to_string()
	}

	/// The body of a batch of past listens.
	fn import(items: &[Value]) -> String
	{
		json!({ "listen_type": "import", "payload": items }).to_string()
	}

	/// The body of a track that has just started.
	fn playing_now(artist: &str, track: &str) -> String
	{
		json!({
			"listen_type": "playing_now",
			"payload": [{ "track_metadata": { "artist_name": artist, "track_name": track } }],
		})
		.to_string()
	}

	/// A database with a user and a token to send requests with.
	struct Client
	{
		test: TestDatabase,
		user_id: UserId,
		token_id: TokenId,
	}

	impl Client
	{
		fn new() -> Self
		{
			let test = TestDatabase::new();
			let (user, created) = test.user_with_token("mira");

			Self {
				test,
				user_id: user.id,
				token_id: created.token.id,
			}
		}

		fn database(&self) -> &Database
		{
			self.test.database()
		}

		/// Sends a body as the server of this version receives it.
		fn send(&self, body: &str) -> Result<StoredListens, StorageError>
		{
			self.database().receive_listens(&ReceivedListens {
				received_at: RECEIVED_AT,
				user_id: self.user_id,
				token_id: self.token_id,
				content_type: Some("application/json"),
				user_agent: Some("test-player/1.0"),
				body: body.as_bytes(),
			})
		}

		/// Stores a body as release 0.1.0 did: accepted after the same
		/// check, and not parsed.
		fn store_as_the_first_release_did(
			&self,
			body: &str,
			listen_type: ListenType,
		) -> SubmissionId
		{
			self.database()
				.insert_submission(&NewSubmission {
					received_at: RECEIVED_AT,
					user_id: self.user_id,
					token_id: self.token_id,
					protocol: Protocol::ListenBrainz,
					method: SUBMIT_LISTENS_METHOD,
					listen_type: Some(listen_type),
					item_count: Some(1),
					content_type: None,
					user_agent: None,
					body: body.as_bytes(),
					outcome: SubmissionOutcome::Accepted,
				})
				.unwrap()
		}

		/// All listens of the user, the oldest first.
		fn listens(&self) -> Vec<Listen>
		{
			let mut listens = self
				.database()
				.recent_listens(self.user_id, u32::MAX)
				.unwrap();

			listens.reverse();

			listens
		}

		/// When the submission was parsed.
		fn parsed_at(&self, id: SubmissionId) -> Option<Timestamp>
		{
			self.database().submission(id).unwrap().unwrap().parsed_at
		}

		/// The number of rows of a table.
		fn row_count(&self, table: &str) -> i64
		{
			self.database()
				.connection()
				.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
					row.get(0)
				})
				.unwrap()
		}
	}

	#[test]
	fn a_finished_track_is_stored_as_a_body_and_as_a_listen()
	{
		let client = Client::new();
		let body = single(1_000, "The Paper Lanterns", "Harbour Lights");

		let stored = client.send(&body).unwrap();

		assert_eq!(stored.problem, None);
		assert_eq!(
			stored.listens,
			ListenTally {
				added: 1,
				repeated: 0,
			}
		);

		let submission = client
			.database()
			.submission(stored.submission_id)
			.unwrap()
			.unwrap();

		assert_eq!(submission.body, body.as_bytes());
		assert_eq!(submission.outcome, SubmissionOutcome::Accepted);
		assert_eq!(submission.protocol, Protocol::ListenBrainz);
		assert_eq!(submission.method, "submit-listens");
		assert_eq!(submission.listen_type, Some(ListenType::Single));
		assert_eq!(submission.item_count, Some(1));
		assert_eq!(submission.content_type.as_deref(), Some("application/json"));
		assert_eq!(submission.user_agent.as_deref(), Some("test-player/1.0"));
		// The body is parsed at once.
		assert_eq!(submission.parsed_at, Some(RECEIVED_AT));

		let listens = client
			.database()
			.listens_of_submission(stored.submission_id)
			.unwrap();

		assert_eq!(listens.len(), 1);
		assert_eq!(listens[0].facts.listened_at, Timestamp::from_seconds(1_000));
		assert_eq!(listens[0].facts.artist_name, "The Paper Lanterns");
		assert_eq!(listens[0].facts.track_name, "Harbour Lights");
		assert_eq!(listens[0].user_id, client.user_id);
		assert_eq!(listens[0].submission_item, Some(0));
		assert_eq!(listens[0].import_run_id, None);
	}

	#[test]
	fn a_batch_is_one_body_and_a_listen_for_every_item()
	{
		let client = Client::new();

		let stored = client
			.send(&import(&[
				item(3_000, "Mira K.", "Ночь"),
				item(1_000, "The Paper Lanterns", "Harbour Lights"),
				item(2_000, "Les Lanternes", "Marée basse"),
			]))
			.unwrap();

		assert_eq!(stored.listens.added, 3);
		assert_eq!(client.row_count("submissions"), 1);

		let listens = client
			.database()
			.listens_of_submission(stored.submission_id)
			.unwrap();

		assert_eq!(
			listens
				.iter()
				.map(|listen| (listen.submission_item, listen.facts.track_name.as_str()))
				.collect::<Vec<_>>(),
			[
				(Some(0), "Ночь"),
				(Some(1), "Harbour Lights"),
				(Some(2), "Marée basse")
			]
		);
	}

	#[test]
	fn the_track_that_plays_now_is_kept_as_a_body_only()
	{
		let client = Client::new();

		let stored = client
			.send(&playing_now("The Paper Lanterns", "Harbour Lights"))
			.unwrap();

		assert_eq!(stored.problem, None);
		assert_eq!(stored.listens, ListenTally::default());
		assert_eq!(client.parsed_at(stored.submission_id), None);
		assert_eq!(client.row_count("listens"), 0);
		// It is not a listen yet, so it brings nothing into the catalog.
		assert_eq!(client.row_count("artists"), 0);
		assert_eq!(client.row_count("tracks"), 0);
	}

	#[test]
	fn a_refused_body_is_kept_with_the_reason_and_brings_no_listens()
	{
		let client = Client::new();

		// The second listen of the batch has no title: the whole body is
		// refused, and the first listen is not stored either.
		let body = import(&[
			item(1_000, "The Paper Lanterns", "Harbour Lights"),
			json!({ "listened_at": 2_000, "track_metadata": { "artist_name": "Mira K." } }),
		]);

		let stored = client.send(&body).unwrap();
		let problem = stored.problem.unwrap();

		assert_eq!(
			problem,
			"payload[1]: JSON document does not contain required track_metadata.track_name."
		);
		assert_eq!(stored.listens, ListenTally::default());

		let submission = client
			.database()
			.submission(stored.submission_id)
			.unwrap()
			.unwrap();

		assert_eq!(submission.body, body.as_bytes());
		assert_eq!(
			submission.outcome,
			SubmissionOutcome::Rejected {
				error: problem,
			}
		);
		assert_eq!(submission.listen_type, Some(ListenType::Import));
		assert_eq!(submission.item_count, Some(2));
		assert_eq!(submission.parsed_at, None);
		assert_eq!(client.row_count("listens"), 0);
		assert_eq!(client.row_count("artists"), 0);
	}

	#[test]
	fn a_listen_sent_again_is_another_body_and_the_same_listen()
	{
		let client = Client::new();
		let body = single(1_000, "The Paper Lanterns", "Harbour Lights");

		let first = client.send(&body).unwrap();
		let second = client.send(&body).unwrap();

		// The client gets "ok" both times.
		assert_eq!(second.problem, None);
		assert_eq!(
			second.listens,
			ListenTally {
				added: 0,
				repeated: 1,
			}
		);
		assert_eq!(client.row_count("submissions"), 2);
		assert_eq!(client.row_count("listens"), 1);
		assert_eq!(client.listens()[0].submission_id, Some(first.submission_id));
		// The second body is parsed too: there is nothing left to read in
		// it.
		assert_eq!(client.parsed_at(second.submission_id), Some(RECEIVED_AT));
	}

	#[test]
	fn a_line_of_a_scrobble_file_and_the_live_listen_are_one_listen()
	{
		// The file of skewffle repeats what skewffle sent live, with the
		// album artist on top.
		let line = json!({
			"listened_at": 1_000,
			"track_metadata": {
				"artist_name": "The Paper Lanterns",
				"track_name": "Harbour Lights",
				"release_name": "Night Drive",
				"additional_info": { "release_artist_name": "Various Artists" },
			},
		});
		let live = json!({
			"listen_type": "single",
			"payload": [{
				"listened_at": 1_000,
				"track_metadata": {
					"artist_name": "The Paper Lanterns",
					"track_name": "Harbour Lights",
					"release_name": "Night Drive",
				},
			}],
		})
		.to_string();

		// The live listen first, the file later.
		let client = Client::new();

		client.send(&live).unwrap();

		let from_file = client.send(&import(std::slice::from_ref(&line))).unwrap();

		assert_eq!(
			from_file.listens,
			ListenTally {
				added: 0,
				repeated: 1,
			}
		);

		let listens = client.listens();

		assert_eq!(listens.len(), 1);
		// The listen stays as the first body gave it; nothing is merged in.
		assert_eq!(listens[0].facts.album_artist_name, None);
		assert_eq!(client.row_count("albums"), 1);
		assert_eq!(client.row_count("artists"), 1);

		// The file first, the live listen later.
		let client = Client::new();

		client.send(&import(&[line])).unwrap();

		assert_eq!(client.send(&live).unwrap().listens.repeated, 1);

		let listens = client.listens();

		assert_eq!(listens.len(), 1);
		assert_eq!(
			listens[0].facts.album_artist_name.as_deref(),
			Some("Various Artists")
		);
		assert_eq!(client.row_count("albums"), 1);
		assert_eq!(client.row_count("artists"), 2);
	}

	#[test]
	fn a_request_that_cannot_be_stored_whole_is_not_stored_at_all()
	{
		let client = Client::new();

		// The body can be written, the listens cannot.
		client
			.database()
			.connection()
			.execute_batch("DROP TABLE listens")
			.unwrap();

		let result = client.send(&single(1_000, "The Paper Lanterns", "Harbour Lights"));

		assert!(matches!(result, Err(StorageError::Sqlite(_))));
		assert_eq!(client.row_count("submissions"), 0);
		assert_eq!(client.row_count("tracks"), 0);

		// A body without listens does not need that table.
		assert!(client.send(&playing_now("Mira K.", "Ночь")).is_ok());
		assert!(client.send("not JSON").is_ok());
		assert_eq!(client.row_count("submissions"), 2);
	}

	#[test]
	fn a_request_of_an_unknown_user_is_refused_by_the_storage()
	{
		let client = Client::new();

		let result = client.database().receive_listens(&ReceivedListens {
			received_at: RECEIVED_AT,
			user_id: UserId::new(7),
			token_id: client.token_id,
			content_type: None,
			user_agent: None,
			body: single(1_000, "The Paper Lanterns", "Harbour Lights").as_bytes(),
		});

		assert!(matches!(result, Err(StorageError::Sqlite(_))));
		assert_eq!(client.row_count("submissions"), 0);
		assert_eq!(client.row_count("listens"), 0);
	}

	#[test]
	fn bodies_that_were_only_kept_are_parsed_later()
	{
		let client = Client::new();

		let first = client.store_as_the_first_release_did(
			&single(2_000, "The Paper Lanterns", "Harbour Lights"),
			ListenType::Single,
		);
		let started = client.store_as_the_first_release_did(
			&playing_now("Les Lanternes", "Marée basse"),
			ListenType::PlayingNow,
		);
		let batch = client.store_as_the_first_release_did(
			&import(&[
				item(1_000, "Mira K.", "Ночь"),
				// The same listen as the first body brought.
				item(2_000, "the paper lanterns", "harbour lights"),
				item(3_000, "Les Lanternes", "Marée basse"),
			]),
			ListenType::Import,
		);
		// A refused body and a request to an unknown address wait for
		// nothing.
		let refused = client
			.database()
			.insert_submission(&NewSubmission {
				received_at: RECEIVED_AT,
				user_id: client.user_id,
				token_id: client.token_id,
				protocol: Protocol::ListenBrainz,
				method: SUBMIT_LISTENS_METHOD,
				listen_type: Some(ListenType::Single),
				item_count: Some(1),
				content_type: None,
				user_agent: None,
				body: single(4_000, "Mira K.", "День").as_bytes(),
				outcome: SubmissionOutcome::Rejected {
					error: "refused by an older rule".to_owned(),
				},
			})
			.unwrap();

		assert_eq!(client.row_count("listens"), 0);

		let report = client
			.database()
			.parse_pending_submissions(PARSED_AT)
			.unwrap();

		assert_eq!(
			report,
			PendingSubmissionsReport {
				submissions: 2,
				listens: ListenTally {
					added: 3,
					repeated: 1,
				},
				unreadable: Vec::new(),
			}
		);
		assert_eq!(client.parsed_at(first), Some(PARSED_AT));
		assert_eq!(client.parsed_at(batch), Some(PARSED_AT));
		assert_eq!(client.parsed_at(started), None);
		assert_eq!(client.parsed_at(refused), None);

		// The bodies are parsed in the order of arrival, so the listen of
		// the second 2000 is the one of the first body.
		let listens = client.listens();

		assert_eq!(
			listens
				.iter()
				.map(|listen| {
					(
						listen.facts.listened_at.as_seconds(),
						listen.facts.artist_name.as_str(),
						listen.submission_id,
						listen.submission_item,
					)
				})
				.collect::<Vec<_>>(),
			[
				(1_000, "Mira K.", Some(batch), Some(0)),
				(2_000, "The Paper Lanterns", Some(first), Some(0)),
				(3_000, "Les Lanternes", Some(batch), Some(2)),
			]
		);

		// Once more: nothing waits, nothing is added.
		assert_eq!(
			client
				.database()
				.parse_pending_submissions(Timestamp::from_seconds(7_000))
				.unwrap(),
			PendingSubmissionsReport::default()
		);
		assert_eq!(client.listens(), listens);
		assert_eq!(client.parsed_at(first), Some(PARSED_AT));
	}

	#[test]
	fn a_kept_body_that_cannot_be_read_is_reported_and_left_waiting()
	{
		let client = Client::new();

		// Release 0.1.0 accepted any positive number as a time; this one
		// cannot be a time.
		let unreadable = client.store_as_the_first_release_did(
			&json!({
				"listen_type": "single",
				"payload": [{
					"listened_at": u64::MAX,
					"track_metadata": {
						"artist_name": "The Paper Lanterns",
						"track_name": "Harbour Lights",
					},
				}],
			})
			.to_string(),
			ListenType::Single,
		);
		let readable = client
			.store_as_the_first_release_did(&single(1_000, "Mira K.", "Ночь"), ListenType::Single);

		let report = client
			.database()
			.parse_pending_submissions(PARSED_AT)
			.unwrap();

		assert_eq!(report.submissions, 1);
		assert_eq!(report.listens.added, 1);
		assert_eq!(
			report.unreadable,
			[UnreadableSubmission {
				submission_id: unreadable,
				problem: "Value for key listened_at is too high.".to_owned(),
			}]
		);
		assert_eq!(client.parsed_at(unreadable), None);
		assert_eq!(client.parsed_at(readable), Some(PARSED_AT));

		// It is reported every time until a version of the program can
		// read it.
		assert_eq!(
			client
				.database()
				.parse_pending_submissions(PARSED_AT)
				.unwrap()
				.unreadable
				.len(),
			1
		);
	}

	#[test]
	fn bodies_received_by_this_version_do_not_wait()
	{
		let client = Client::new();

		client
			.send(&single(1_000, "The Paper Lanterns", "Harbour Lights"))
			.unwrap();
		client.send(&playing_now("Mira K.", "Ночь")).unwrap();
		client.send("not JSON").unwrap();

		assert_eq!(
			client
				.database()
				.parse_pending_submissions(PARSED_AT)
				.unwrap(),
			PendingSubmissionsReport::default()
		);
	}
}
