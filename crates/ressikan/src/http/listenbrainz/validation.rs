//! The check of a `submit-listens` body.
//!
//! The body is stored as it arrived whatever this check says, and listens
//! are derived from it later. So the check is minimal on purpose: it
//! refuses only a body from which it is impossible to tell which listens it
//! carries. A client drops a listen that was refused, so refusing more than
//! that would lose data that could have been kept.
//!
//! The texts of the errors are those of the ListenBrainz server where the
//! condition is the same.

use ressikan_core::ListenType;
use serde_json::Map;
use serde_json::Value;

/// The largest number of listens in one request, as in ListenBrainz.
pub(crate) const MAXIMUM_LISTENS: usize = 1_000;

/// What the check found out about a body.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Inspection
{
	/// The `listen_type` of the body, if it has a known one.
	pub(crate) listen_type: Option<ListenType>,

	/// The number of items in `payload`, if it is a list.
	pub(crate) item_count: Option<u32>,

	/// Why the body cannot be accepted; `None` if it can.
	pub(crate) problem: Option<String>,
}

/// Checks a `submit-listens` body.
///
/// The type and the number of listens are reported even for a body that is
/// refused, as far as they can be read.
pub(crate) fn inspect(body: &[u8]) -> Inspection
{
	let document: Value = match serde_json::from_slice(body)
	{
		Ok(document) => document,
		Err(error) =>
		{
			return Inspection {
				listen_type: None,
				item_count: None,
				problem: Some(format!("Cannot parse JSON document: {error}")),
			};
		},
	};

	let Value::Object(document) = document
	else
	{
		return Inspection {
			listen_type: None,
			item_count: None,
			problem: Some(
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

	Inspection {
		listen_type,
		item_count: payload.map(|items| u32::try_from(items.len()).unwrap_or(u32::MAX)),
		problem: find_problem(listen_type, payload.map(Vec::as_slice)),
	}
}

/// The first reason why a document with this type and this payload cannot
/// be accepted.
fn find_problem(listen_type: Option<ListenType>, payload: Option<&[Value]>) -> Option<String>
{
	let Some(payload) = payload
	else
	{
		return Some("The payload in the JSON document should be a list of listens.".to_owned());
	};

	if payload.is_empty()
	{
		return Some("JSON document does not contain any listens.".to_owned());
	}

	if payload.len() > MAXIMUM_LISTENS
	{
		return Some(format!(
			"Too many listens. You may not submit more than {MAXIMUM_LISTENS} listens at once."
		));
	}

	let Some(listen_type) = listen_type
	else
	{
		return Some("JSON document requires a valid listen_type key.".to_owned());
	};

	if listen_type != ListenType::Import && payload.len() > 1
	{
		return Some(
			"JSON document contains more than listen for a single/playing_now. It should contain \
			 only one."
				.to_owned(),
		);
	}

	payload.iter().enumerate().find_map(|(index, listen)| {
		let problem = find_listen_problem(listen, listen_type)?;

		// With one listen there is nothing to point at.
		Some(
			if payload.len() == 1
			{
				problem.to_owned()
			}
			else
			{
				format!("payload[{index}]: {problem}")
			},
		)
	})
}

/// The first reason why an item of `payload` is not a listen that can be
/// kept.
fn find_listen_problem(listen: &Value, listen_type: ListenType) -> Option<&'static str>
{
	let Some(listen) = listen.as_object()
	else
	{
		return Some("A listen should be a JSON object.");
	};

	// The track that plays now has no time yet; a listen has to have one.
	if listen_type != ListenType::PlayingNow
	{
		match listen.get("listened_at")
		{
			None =>
			{
				return Some("JSON document must contain the key listened_at at the top level.");
			},
			Some(listened_at) if !is_time(listened_at) =>
			{
				return Some("JSON document must contain a positive int value for listened_at.");
			},
			Some(_) =>
			{},
		}
	}

	let Some(metadata) = listen.get("track_metadata").and_then(Value::as_object)
	else
	{
		return Some("JSON document must contain the key track_metadata at the top level.");
	};

	if !has_text(metadata, "track_name")
	{
		return Some("JSON document does not contain required track_metadata.track_name.");
	}

	if !has_text(metadata, "artist_name")
	{
		return Some("JSON document does not contain required track_metadata.artist_name.");
	}

	None
}

/// Whether the value of `listened_at` is a time after the epoch.
///
/// ListenBrainz passes the value through `int()` of Python, so besides an
/// integer it takes a number with a fraction and a string of digits. A
/// client that sends one of those works with ListenBrainz, so it must work
/// here too; how to read such a value is decided when listens are derived.
fn is_time(value: &Value) -> bool
{
	match value
	{
		Value::Number(number) =>
		{
			if let Some(seconds) = number.as_u64()
			{
				seconds > 0
			}
			else if number.is_i64()
			{
				// A negative integer: `as_u64` took all the others.
				false
			}
			else
			{
				number
					.as_f64()
					.is_some_and(|seconds| seconds.is_finite() && seconds >= 1.0)
			}
		},
		Value::String(text) => text.trim().parse::<i64>().is_ok_and(|seconds| seconds > 0),
		_ => false,
	}
}

/// Whether the object has a string under the key that is more than spaces.
fn has_text(object: &Map<String, Value>, key: &str) -> bool
{
	object
		.get(key)
		.and_then(Value::as_str)
		.is_some_and(|text| !text.trim().is_empty())
}

#[cfg(test)]
mod tests
{
	use ressikan_core::ListenType;
	use serde_json::Value;
	use serde_json::json;

	use super::Inspection;
	use super::MAXIMUM_LISTENS;
	use super::inspect;

	/// A listen with made-up names and the given time.
	fn listen(listened_at: Value) -> Value
	{
		json!({
			"listened_at": listened_at,
			"track_metadata": {
				"artist_name": "The Paper Lanterns",
				"track_name": "Harbour Lights",
			},
		})
	}

	/// The check of a document given as a JSON value.
	fn inspect_value(document: &Value) -> Inspection
	{
		inspect(document.to_string().as_bytes())
	}

	/// The problem that the check finds in a `single` with this listen.
	fn problem_of_single(listen: Value) -> Option<String>
	{
		inspect_value(&json!({ "listen_type": "single", "payload": [listen] })).problem
	}

	#[test]
	fn a_single_listen_is_accepted()
	{
		assert_eq!(
			inspect_value(&json!({
				"listen_type": "single",
				"payload": [listen(json!(1_796_049_531))],
			})),
			Inspection {
				listen_type: Some(ListenType::Single),
				item_count: Some(1),
				problem: None,
			}
		);
	}

	#[test]
	fn playing_now_needs_no_time()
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
			inspect_value(&without_time),
			Inspection {
				listen_type: Some(ListenType::PlayingNow),
				item_count: Some(1),
				problem: None,
			}
		);

		// A time is not a reason to lose the notification either.
		let with_time = json!({
			"listen_type": "playing_now",
			"payload": [listen(json!(1_796_049_531))],
		});

		assert_eq!(inspect_value(&with_time).problem, None);
	}

	#[test]
	fn an_import_takes_up_to_the_limit_of_listens()
	{
		let listens: Vec<Value> = (0..MAXIMUM_LISTENS)
			.map(|index| listen(json!(1_796_000_000 + index)))
			.collect();

		assert_eq!(
			inspect_value(&json!({ "listen_type": "import", "payload": listens })),
			Inspection {
				listen_type: Some(ListenType::Import),
				item_count: Some(1_000),
				problem: None,
			}
		);

		let mut too_many = listens;
		too_many.push(listen(json!(1_797_000_000)));

		assert_eq!(
			inspect_value(&json!({ "listen_type": "import", "payload": too_many })),
			Inspection {
				listen_type: Some(ListenType::Import),
				item_count: Some(1_001),
				problem: Some(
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
					"additional_info": "not even an object",
				},
			}],
			"another_unknown_key": true,
		});

		assert_eq!(inspect_value(&rich).problem, None);
	}

	#[test]
	fn a_body_that_is_not_a_json_object_is_refused()
	{
		for body in ["", "not JSON", "{\"listen_type\":", "\u{feff}{}"]
		{
			let inspection = inspect(body.as_bytes());

			assert_eq!(inspection.listen_type, None);
			assert_eq!(inspection.item_count, None);
			assert!(
				inspection
					.problem
					.is_some_and(|problem| problem.starts_with("Cannot parse JSON document: ")),
				"{body:?}"
			);
		}

		// Bytes that are not UTF-8.
		assert!(inspect(b"{\"listen_type\":\"\xff\"}").problem.is_some());

		for body in ["[]", "null", "42", "\"single\""]
		{
			assert_eq!(
				inspect(body.as_bytes()),
				Inspection {
					listen_type: None,
					item_count: None,
					problem: Some(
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
			json!({ "listen_type": "single", "payload": listen(json!(1_796_049_531)) }),
		]
		{
			assert_eq!(
				inspect_value(&document),
				Inspection {
					listen_type: Some(ListenType::Single),
					item_count: None,
					problem: Some(
						"The payload in the JSON document should be a list of listens.".to_owned()
					),
				}
			);
		}

		assert_eq!(
			inspect_value(&json!({ "listen_type": "import", "payload": [] })),
			Inspection {
				listen_type: Some(ListenType::Import),
				item_count: Some(0),
				problem: Some("JSON document does not contain any listens.".to_owned()),
			}
		);
	}

	#[test]
	fn the_listen_type_must_be_a_known_one()
	{
		for document in [
			json!({ "payload": [listen(json!(1_796_049_531))] }),
			json!({ "listen_type": "replay", "payload": [listen(json!(1_796_049_531))] }),
			json!({ "listen_type": "Single", "payload": [listen(json!(1_796_049_531))] }),
			json!({ "listen_type": 1, "payload": [listen(json!(1_796_049_531))] }),
		]
		{
			assert_eq!(
				inspect_value(&document),
				Inspection {
					listen_type: None,
					item_count: Some(1),
					problem: Some("JSON document requires a valid listen_type key.".to_owned()),
				}
			);
		}
	}

	#[test]
	fn single_and_playing_now_carry_one_listen()
	{
		for listen_type in ["single", "playing_now"]
		{
			let inspection = inspect_value(&json!({
				"listen_type": listen_type,
				"payload": [listen(json!(1_796_049_531)), listen(json!(1_796_049_800))],
			}));

			assert_eq!(inspection.item_count, Some(2));
			assert_eq!(
				inspection.problem.as_deref(),
				Some(
					"JSON document contains more than listen for a single/playing_now. It should \
					 contain only one."
				)
			);
		}
	}

	#[test]
	fn a_listen_needs_an_artist_and_a_title()
	{
		let with_metadata = |metadata: Value| {
			problem_of_single(json!({ "listened_at": 1_796_049_531, "track_metadata": metadata }))
		};

		for metadata in [
			json!({ "artist_name": "The Paper Lanterns" }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": "" }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": "  \t" }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": null }),
			json!({ "artist_name": "The Paper Lanterns", "track_name": 7 }),
		]
		{
			assert_eq!(
				with_metadata(metadata).as_deref(),
				Some("JSON document does not contain required track_metadata.track_name.")
			);
		}

		for metadata in [
			json!({ "track_name": "Harbour Lights" }),
			json!({ "track_name": "Harbour Lights", "artist_name": "" }),
			json!({ "track_name": "Harbour Lights", "artist_name": ["The Paper Lanterns"] }),
		]
		{
			assert_eq!(
				with_metadata(metadata).as_deref(),
				Some("JSON document does not contain required track_metadata.artist_name.")
			);
		}

		for listen in [
			json!({ "listened_at": 1_796_049_531 }),
			json!({ "listened_at": 1_796_049_531, "track_metadata": null }),
			json!({ "listened_at": 1_796_049_531, "track_metadata": "Harbour Lights" }),
		]
		{
			assert_eq!(
				problem_of_single(listen).as_deref(),
				Some("JSON document must contain the key track_metadata at the top level.")
			);
		}

		for listen in [json!(null), json!("a listen"), json!([])]
		{
			assert_eq!(
				problem_of_single(listen).as_deref(),
				Some("A listen should be a JSON object.")
			);
		}
	}

	#[test]
	fn a_listen_needs_a_time_in_a_form_that_listenbrainz_takes()
	{
		for listened_at in [
			json!(1),
			json!(1_796_049_531),
			json!(1_796_049_531.75),
			json!(1.796_049_531e9),
			json!("1796049531"),
			json!(" 1796049531 "),
			json!(u64::MAX),
		]
		{
			assert_eq!(
				problem_of_single(listen(listened_at.clone())),
				None,
				"{listened_at}"
			);
		}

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
				problem_of_single(listen(listened_at.clone())).as_deref(),
				Some("JSON document must contain a positive int value for listened_at."),
				"{listened_at}"
			);
		}

		assert_eq!(
			problem_of_single(json!({
				"track_metadata": {
					"artist_name": "The Paper Lanterns",
					"track_name": "Harbour Lights",
				},
			}))
			.as_deref(),
			Some("JSON document must contain the key listened_at at the top level.")
		);
	}

	#[test]
	fn a_problem_in_an_import_names_the_listen()
	{
		let inspection = inspect_value(&json!({
			"listen_type": "import",
			"payload": [
				listen(json!(1_796_049_531)),
				listen(json!(1_796_049_800)),
				{
					"listened_at": 1_796_050_000,
					"track_metadata": { "artist_name": "The Paper Lanterns" },
				},
				listen(json!(0)),
			],
		}));

		assert_eq!(inspection.listen_type, Some(ListenType::Import));
		assert_eq!(inspection.item_count, Some(4));
		assert_eq!(
			inspection.problem.as_deref(),
			Some("payload[2]: JSON document does not contain required track_metadata.track_name.")
		);
	}
}
