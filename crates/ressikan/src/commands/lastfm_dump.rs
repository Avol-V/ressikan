//! The commands that work with a raw dump of a Last.fm account.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use ressikan_core::Database;
use ressikan_core::ImportTally;
use ressikan_core::Timestamp;

use crate::commands::choose_user;
use crate::error::AppError;

/// `import lastfm-dump`: stores the history of a dump as listens and its
/// loved tracks as loves, and prints what it did.
pub(crate) fn import(
	database: &Database,
	user_name: Option<&str>,
	directory: &Path,
	output: &mut dyn Write,
) -> Result<(), AppError>
{
	let user = choose_user(database, user_name)?;
	let started = Instant::now();
	let report = database.import_lastfm_dump(user.id, directory, Timestamp::now())?;
	let elapsed = started.elapsed();
	let catalog = database.catalog_size()?;

	writeln!(
		output,
		"Imported the Last.fm dump of {} for {} as run {} in {:.1} s.",
		report.account.as_deref().unwrap_or("an unnamed account"),
		user.name,
		report.run_id,
		elapsed.as_secs_f64(),
	)?;
	writeln!(output, "Listens: {}.", describe_tally(report.listens))?;

	if let (Some(first), Some(last)) = (report.first_listened_at, report.last_listened_at)
	{
		writeln!(
			output,
			"  The dump covers {} to {}.",
			first.to_rfc3339(),
			last.to_rfc3339()
		)?;
	}

	if report.listens_sharing_a_second > 0
	{
		writeln!(
			output,
			"  {} listens share their second with a listen of another track; all of them are kept.",
			report.listens_sharing_a_second
		)?;
	}

	writeln!(output, "Loved tracks: {}.", describe_tally(report.loves))?;
	writeln!(
		output,
		"The catalog now has: artists {}, albums {}, tracks {}.",
		catalog.artists, catalog.albums, catalog.tracks
	)?;

	Ok(())
}

/// The numbers of a tally in words.
fn describe_tally(tally: ImportTally) -> String
{
	format!(
		"{} in the dump, {} added, {} repeated in the dump, {} stored before",
		tally.read, tally.added, tally.repeated, tally.known
	)
}

#[cfg(test)]
mod tests
{
	use std::fs;
	use std::path::Path;

	use ressikan_core::Database;
	use ressikan_core::Timestamp;
	use ressikan_core::UserName;
	use tempfile::TempDir;

	use super::import;
	use crate::error::AppError;

	/// A database in a temporary directory with the given users.
	fn database_with_users(names: &[&str]) -> (TempDir, Database)
	{
		let directory = tempfile::tempdir().unwrap();
		let database = Database::open(&directory.path().join("ressikan.db")).unwrap();

		for name in names
		{
			database
				.create_user(
					&UserName::parse(name).unwrap(),
					Timestamp::from_seconds(1_000),
				)
				.unwrap();
		}

		(directory, database)
	}

	/// Writes a made-up dump of two scrobbles, two of them in one second,
	/// and one loved track.
	fn write_dump(directory: &Path)
	{
		let history = r##"{"recenttracks":{"track":[
			{"artist":{"mbid":"","#text":"Les Lanternes"},"mbid":"","album":{"mbid":"","#text":""},
				"name":"Marée basse","date":{"uts":"1796049531","#text":"made up"}},
			{"artist":{"mbid":"","#text":"The Paper Lanterns"},"mbid":"",
				"album":{"mbid":"","#text":"Low Tide"},"name":"Harbour Lights",
				"date":{"uts":"1796049531","#text":"made up"}}
		],"@attr":{"user":"mira-fm","page":"1","perPage":"200","totalPages":"1","total":"2"}}}"##;
		let loved = r##"{"lovedtracks":{"track":
			{"artist":{"name":"The Paper Lanterns","mbid":"","url":""},"mbid":"",
				"name":"Harbour Lights","date":{"uts":"1796049600","#text":"made up"}},
		"@attr":{"user":"mira-fm","page":"1","perPage":"200","totalPages":"1","total":"1"}}}"##;

		fs::create_dir_all(directory.join("recent-tracks")).unwrap();
		fs::create_dir_all(directory.join("loved-tracks")).unwrap();
		fs::write(directory.join("recent-tracks/page-00001.json"), history).unwrap();
		fs::write(directory.join("loved-tracks/page-00001.json"), loved).unwrap();
	}

	/// Runs the import and returns what it printed.
	fn printed(database: &Database, user: Option<&str>, dump: &Path) -> Result<String, AppError>
	{
		let mut output = Vec::new();

		import(database, user, dump, &mut output)?;

		Ok(String::from_utf8(output).unwrap())
	}

	#[test]
	fn the_import_says_what_it_did()
	{
		let (_directory, database) = database_with_users(&["Mira"]);
		let dump = tempfile::tempdir().unwrap();

		write_dump(dump.path());

		let text = printed(&database, None, dump.path()).unwrap();
		let lines: Vec<&str> = text.lines().collect();

		assert!(
			lines[0].starts_with("Imported the Last.fm dump of mira-fm for Mira as run 1 in "),
			"{text}"
		);
		assert_eq!(
			&lines[1..],
			[
				"Listens: 2 in the dump, 2 added, 0 repeated in the dump, 0 stored before.",
				"  The dump covers 2026-11-30T14:38:51Z to 2026-11-30T14:38:51Z.",
				"  2 listens share their second with a listen of another track; all of them are kept.",
				"Loved tracks: 1 in the dump, 1 added, 0 repeated in the dump, 0 stored before.",
				"The catalog now has: artists 2, albums 1, tracks 2.",
			]
		);

		// Once more: nothing is added.
		let again = printed(&database, Some("mira"), dump.path()).unwrap();

		assert!(
			again.contains(
				"Listens: 2 in the dump, 0 added, 0 repeated in the dump, 2 stored before."
			),
			"{again}"
		);
		assert!(
			again.contains(
				"Loved tracks: 1 in the dump, 0 added, 0 repeated in the dump, 1 stored before."
			),
			"{again}"
		);
	}

	#[test]
	fn the_user_must_be_clear()
	{
		let dump = tempfile::tempdir().unwrap();

		write_dump(dump.path());

		let (_directory, nobody) = database_with_users(&[]);

		assert!(matches!(
			printed(&nobody, None, dump.path()),
			Err(AppError::NoUsers)
		));

		let (_directory, two) = database_with_users(&["Mira", "Oleg"]);

		assert!(matches!(
			printed(&two, None, dump.path()),
			Err(AppError::UserNotNamed)
		));
		assert!(matches!(
			printed(&two, Some("nina"), dump.path()),
			Err(AppError::UnknownUser(name)) if name == "nina"
		));
		assert!(printed(&two, Some("OLEG"), dump.path()).is_ok());
	}

	#[test]
	fn a_directory_that_is_no_dump_is_an_error_with_its_reason()
	{
		let (_directory, database) = database_with_users(&["Mira"]);
		let empty = tempfile::tempdir().unwrap();

		let error = printed(&database, None, empty.path()).unwrap_err();

		assert!(matches!(error, AppError::LastfmDump(_)));
		assert!(error.to_string().contains("recent-tracks"), "{error}");
	}
}
