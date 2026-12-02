//! The key of a name: the form by which artists, albums and tracks are
//! compared.
//!
//! Two names are the same name when their keys are equal. The key is the
//! whole rule of identity of the catalog, so it is short on purpose:
//!
//! 1. Unicode NFC, so that a letter with an accent is the same letter whether
//!    it came composed or as a letter and a combining mark;
//! 2. lower case, by the Unicode rules and not only for ASCII;
//! 3. no whitespace at the edges, and every run of whitespace inside is one
//!    space.
//!
//! Nothing else is folded: not diacritics (`Lumiere` and `Lumière` are two
//! titles), not punctuation, not an article, not `feat.` or `Remaster` in
//! brackets. Whatever is merged beyond the key is merged by an explicit
//! action of the user, never by a guess.
//!
//! The key is not what is stored or shown as the name: a listen keeps its
//! names as they were sent.

use std::fmt;

use rusqlite::types::ToSql;
use rusqlite::types::ToSqlOutput;
use unicode_normalization::UnicodeNormalization;

/// The key of a name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NameKey(String);

impl NameKey
{
	/// The key of the given name.
	///
	/// Whitespace is what Unicode calls `White_Space`, so a no-break space
	/// counts and a zero-width space does not.
	#[must_use]
	pub fn of(name: &str) -> Self
	{
		let lowered = name.nfc().collect::<String>().to_lowercase();
		let mut key = String::with_capacity(lowered.len());

		for word in lowered.split_whitespace()
		{
			if !key.is_empty()
			{
				key.push(' ');
			}

			key.push_str(word);
		}

		Self(key)
	}

	/// The key as text.
	#[must_use]
	pub fn as_str(&self) -> &str
	{
		&self.0
	}

	/// Whether the name had nothing but whitespace: such a name names
	/// nothing.
	#[must_use]
	pub fn is_empty(&self) -> bool
	{
		self.0.is_empty()
	}
}

impl fmt::Display for NameKey
{
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
	{
		formatter.write_str(&self.0)
	}
}

impl ToSql for NameKey
{
	fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>>
	{
		Ok(ToSqlOutput::from(self.0.as_str()))
	}
}

#[cfg(test)]
mod tests
{
	use super::NameKey;

	/// The key of a name as text.
	fn key(name: &str) -> String
	{
		NameKey::of(name).as_str().to_owned()
	}

	#[test]
	fn a_plain_name_is_lower_cased()
	{
		assert_eq!(key("The Paper Lanterns"), "the paper lanterns");
		assert_eq!(key("the paper lanterns"), "the paper lanterns");
		assert_eq!(key("THE PAPER LANTERNS"), "the paper lanterns");
	}

	#[test]
	fn case_is_folded_outside_ascii_too()
	{
		assert_eq!(key("НОЧЬ В Гавани"), "ночь в гавани");
		assert_eq!(key("ÉTÉ À L'ÎLE"), "été à l'île");
		// A capital sigma at the end of a word has its own lower-case form.
		assert_eq!(key("ΟΔΟΣ"), "οδος");
		assert_eq!(key("ΟΔΟΣ"), key("οδος"));
	}

	#[test]
	fn composed_and_decomposed_letters_are_one_name()
	{
		let composed = "Caf\u{e9} Noir";
		let decomposed = "Cafe\u{301} Noir";

		assert_ne!(composed, decomposed);
		assert_eq!(key(composed), key(decomposed));
		assert_eq!(key(decomposed), "caf\u{e9} noir");

		// The same for a capital letter and for Cyrillic.
		assert_eq!(key("E\u{301}TE\u{301}"), "\u{e9}t\u{e9}");
		assert_eq!(key("\u{418}\u{306}од"), "\u{439}од");
	}

	#[test]
	fn whitespace_at_the_edges_and_runs_inside_do_not_count()
	{
		assert_eq!(key("  Harbour Lights  "), "harbour lights");
		assert_eq!(key("Harbour   Lights"), "harbour lights");
		assert_eq!(key("Harbour\tLights\n"), "harbour lights");
		// A no-break space, a thin space and an ideographic space.
		assert_eq!(
			key("Harbour\u{a0}Lights\u{2009}at\u{3000}Night"),
			"harbour lights at night"
		);
	}

	#[test]
	fn a_name_of_whitespace_names_nothing()
	{
		assert!(NameKey::of("").is_empty());
		assert!(NameKey::of(" \t\u{a0}\n").is_empty());
		assert!(!NameKey::of(" a ").is_empty());
	}

	#[test]
	fn nothing_else_is_folded()
	{
		// Each pair is two different names.
		let pairs = [
			("Harbour Lights", "Harbour Lights (feat. Mira K.)"),
			("Lumiere", "Lumi\u{e8}re"),
			("The Paper Lanterns", "Paper Lanterns"),
			("Low Tide", "Low Tide (Remastered 2011)"),
			("Low Tide", "Low Tide - Live"),
			("Rock & Roll", "Rock and Roll"),
			("Don't Go", "Dont Go"),
			("Part 1", "Part One"),
			("Night/Day", "Night Day"),
			// A zero-width space is not whitespace.
			("One-Winged", "One\u{200b}-\u{200b}Winged"),
			// A sharp s is not two letters.
			("Stra\u{df}e", "Strasse"),
		];

		for (first, second) in pairs
		{
			assert_ne!(key(first), key(second), "{first:?} and {second:?}");
		}
	}

	#[test]
	fn the_key_of_a_key_is_the_key()
	{
		for name in [
			"  The  Paper\u{a0}Lanterns ",
			"Cafe\u{301} Noir",
			"НОЧЬ",
			"ΟΔΟΣ",
		]
		{
			let once = key(name);

			assert_eq!(key(&once), once);
		}
	}
}
