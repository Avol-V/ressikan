//! The MSID of a track: its id for the clients of the ListenBrainz API.
//!
//! ListenBrainz gives every listen a `recording_msid`, an id of the names it
//! was submitted with, and a client may love a track by that id. Here the
//! MSID is a UUID of version 5 computed from the two keys that make a track.
//! It depends on nothing but the names, so a client that kept an MSID finds
//! the same track after the catalog was built again, and no table of issued
//! ids is needed.

use uuid::Uuid;

use crate::name_key::NameKey;

/// The namespace of the MSIDs of Ressikan: a random UUID that is fixed for
/// good. Changing it would change every MSID that clients have kept.
const NAMESPACE: Uuid = Uuid::from_u128(0xd2bc_5b8d_0491_4337_a44b_08a1_676d_a458);

/// The byte between the two keys in the hashed name. A key never has a line
/// break (every run of whitespace is one space), so two different pairs of
/// keys cannot give the same bytes.
const SEPARATOR: u8 = b'\n';

/// The MSID of the track with these keys of the artist and of the title.
#[must_use]
pub fn recording_msid(artist_key: &NameKey, track_key: &NameKey) -> Uuid
{
	let artist = artist_key.as_str().as_bytes();
	let track = track_key.as_str().as_bytes();
	let mut name = Vec::with_capacity(artist.len() + 1 + track.len());

	name.extend_from_slice(artist);
	name.push(SEPARATOR);
	name.extend_from_slice(track);

	Uuid::new_v5(&NAMESPACE, &name)
}

#[cfg(test)]
mod tests
{
	use uuid::Uuid;
	use uuid::Version;

	use super::recording_msid;
	use crate::name_key::NameKey;

	/// The MSID of a track given by its names.
	fn msid(artist: &str, track: &str) -> Uuid
	{
		recording_msid(&NameKey::of(artist), &NameKey::of(track))
	}

	#[test]
	fn the_value_is_fixed_for_good()
	{
		// Clients keep MSIDs. If this value changes, the namespace or the
		// hashed bytes have changed, and every kept MSID is lost.
		assert_eq!(
			msid("The Paper Lanterns", "Harbour Lights").to_string(),
			"df488276-fcf3-5a87-837d-8de646400ad0"
		);
		assert_eq!(
			msid("The Paper Lanterns", "Harbour Lights").get_version(),
			Some(Version::Sha1)
		);
	}

	#[test]
	fn names_with_one_key_have_one_msid()
	{
		assert_eq!(
			msid("The Paper Lanterns", "Harbour Lights"),
			msid(" the  paper lanterns", "HARBOUR LIGHTS")
		);
		assert_eq!(
			msid("Caf\u{e9} Noir", "Mar\u{e9}e basse"),
			msid("Cafe\u{301} Noir", "Mare\u{301}e basse")
		);
	}

	#[test]
	fn different_tracks_have_different_msids()
	{
		let ids = [
			msid("The Paper Lanterns", "Harbour Lights"),
			msid("The Paper Lanterns", "Harbour Lights (feat. Mira K.)"),
			msid("Harbour Lights", "The Paper Lanterns"),
			// The border between the two names counts.
			msid("The Paper", "Lanterns Harbour Lights"),
			msid("The Paper Lanterns Harbour", "Lights"),
		];

		for (index, first) in ids.iter().enumerate()
		{
			for second in &ids[index + 1..]
			{
				assert_ne!(first, second);
			}
		}
	}
}
