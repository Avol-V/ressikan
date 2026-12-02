//! The commands that work with a raw dump of a Last.fm account.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use ressikan_core::Counted;
use ressikan_core::Database;
use ressikan_core::ImportTally;
use ressikan_core::LovedComparison;
use ressikan_core::Timestamp;
use ressikan_core::TopComparison;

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

/// `check lastfm-dump`: compares what was imported from a dump with the
/// tops and the loved tracks of the dump, and prints where they differ.
///
/// At most `limit` lines of every list are printed; 0 is no limit. The
/// command fails if anything differs, after it has printed everything.
pub(crate) fn check(
	database: &Database,
	user_name: Option<&str>,
	directory: &Path,
	limit: usize,
	output: &mut dyn Write,
) -> Result<(), AppError>
{
	let user = choose_user(database, user_name)?;
	let report = database.check_lastfm_dump(user.id, directory)?;

	writeln!(
		output,
		"Compared the Last.fm dump of {} with the {} listens imported from Last.fm for {}.",
		report.account.as_deref().unwrap_or("an unnamed account"),
		report.listens,
		user.name,
	)?;

	write_top(
		output,
		"Tracks",
		"rows in `top-tracks`",
		report.tracks.as_ref(),
		limit,
	)?;
	write_top(
		output,
		"Artists",
		"rows in `top-artists`",
		report.artists.as_ref(),
		limit,
	)?;
	write_top(
		output,
		"Albums by artist and title",
		"rows in `top-albums`",
		report.albums.as_ref(),
		limit,
	)?;
	write_top(
		output,
		"Albums by title alone",
		"titles in `top-albums`",
		report.album_titles.as_ref(),
		limit,
	)?;
	write_loved(output, &report.loved, limit)?;

	if report.agrees()
	{
		writeln!(output)?;
		writeln!(
			output,
			"Tracks, artists, titles of albums and loved tracks are the same here and there."
		)?;

		Ok(())
	}
	else
	{
		Err(AppError::DumpDiffers)
	}
}

/// Prints how one top compares, or that the dump does not have it.
/// `their_things` says what the top is counted in, for example ``rows in
/// `top-tracks` ``.
fn write_top(
	output: &mut dyn Write,
	title: &str,
	their_things: &str,
	top: Option<&TopComparison>,
	limit: usize,
) -> Result<(), AppError>
{
	writeln!(output)?;

	let Some(top) = top
	else
	{
		writeln!(output, "{title}: the dump has no {their_things}.")?;

		return Ok(());
	};

	writeln!(
		output,
		"{title}: {} {their_things}, {} here, {} with the same number of listens.",
		top.rows, top.ours, top.same
	)?;

	// The names are quoted with their escapes: what Last.fm keeps apart
	// often differs in what the eye does not see.
	let joined: Vec<String> = top
		.joined
		.iter()
		.map(|joined| {
			let rows: Vec<String> = joined
				.rows
				.iter()
				.map(|row| format!("{:?} {}", row.name, row.count))
				.collect();

			format!(
				"{:?}: {} here; in the top {}",
				joined.name,
				joined.ours,
				rows.join(", ")
			)
		})
		.collect();
	let different: Vec<String> = top
		.different
		.iter()
		.map(|difference| {
			format!(
				"{}: {} here, {} in the top",
				difference.name, difference.ours, difference.theirs
			)
		})
		.collect();

	write_list(output, "One here, several rows in the top", &joined, limit)?;
	write_list(output, "Another number of listens", &different, limit)?;
	write_list(
		output,
		"Only here",
		&describe_counted(&top.only_ours),
		limit,
	)?;
	write_list(
		output,
		"Only in the top",
		&describe_counted(&top.only_theirs),
		limit,
	)?;

	Ok(())
}

/// Prints how the loved tracks compare.
fn write_loved(
	output: &mut dyn Write,
	loved: &LovedComparison,
	limit: usize,
) -> Result<(), AppError>
{
	writeln!(output)?;
	writeln!(
		output,
		"Loved tracks: {} in the dump, {} here, {} the same in names and time.",
		loved.theirs, loved.ours, loved.same
	)?;

	let respelled: Vec<String> = loved
		.respelled
		.iter()
		.map(|respelled| {
			format!(
				"{:?} here, {:?} in the dump",
				respelled.ours, respelled.theirs
			)
		})
		.collect();

	write_list(output, "Spelled differently", &respelled, limit)?;
	write_list(output, "Loved at another time", &loved.retimed, limit)?;
	write_list(output, "Not loved here", &loved.missing, limit)?;
	write_list(output, "Loved only here", &loved.extra, limit)?;

	Ok(())
}

/// Counted things as lines: the number of plays and the name.
fn describe_counted(things: &[Counted]) -> Vec<String>
{
	things
		.iter()
		.map(|thing| format!("{} {}", thing.count, thing.name))
		.collect()
}

/// Prints a list of differences under its title, at most `limit` lines of
/// it; 0 is no limit. An empty list prints nothing.
fn write_list(
	output: &mut dyn Write,
	title: &str,
	lines: &[String],
	limit: usize,
) -> Result<(), AppError>
{
	if lines.is_empty()
	{
		return Ok(());
	}

	let shown = if limit == 0
	{
		lines.len()
	}
	else
	{
		limit.min(lines.len())
	};

	writeln!(output, "  {title} ({}):", lines.len())?;

	for line in &lines[..shown]
	{
		writeln!(output, "    {line}")?;
	}

	if shown < lines.len()
	{
		writeln!(output, "    ... and {} more", lines.len() - shown)?;
	}

	Ok(())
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

	use super::check;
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
	fn the_check_says_where_the_import_and_the_dump_differ()
	{
		let (_directory, database) = database_with_users(&["Mira"]);
		let dump = tempfile::tempdir().unwrap();

		write_dump(dump.path());
		printed(&database, None, dump.path()).unwrap();

		// Without tops only the loved tracks are compared, and they agree.
		let mut output = Vec::new();

		check(&database, None, dump.path(), 20, &mut output).unwrap();

		let text = String::from_utf8(output).unwrap();

		assert!(
			text.starts_with(
				"Compared the Last.fm dump of mira-fm with the 2 listens imported from Last.fm for \
				 Mira.\n"
			),
			"{text}"
		);
		assert!(
			text.contains("Tracks: the dump has no rows in `top-tracks`.\n"),
			"{text}"
		);
		assert!(
			text.contains("Loved tracks: 1 in the dump, 1 here, 1 the same in names and time.\n"),
			"{text}"
		);
		assert!(text.ends_with("are the same here and there.\n"), "{text}");

		// A top that counts otherwise: three rows that differ, two lines
		// of each list are asked for.
		let top = r##"{"toptracks":{"track":[
			{"artist":{"name":"The Paper Lanterns","mbid":""},"name":"Harbour Lights","playcount":"4"},
			{"artist":{"name":"Mira K.","mbid":""},"name":"Night","playcount":"3"},
			{"artist":{"name":"Mira K.","mbid":""},"name":"Day","playcount":"2"},
			{"artist":{"name":"Mira K.","mbid":""},"name":"Dusk","playcount":"1"}
		],"@attr":{"user":"mira-fm","page":"1","perPage":"200","totalPages":"1","total":"4"}}}"##;

		fs::create_dir_all(dump.path().join("top-tracks")).unwrap();
		fs::write(dump.path().join("top-tracks/page-00001.json"), top).unwrap();

		let mut output = Vec::new();
		let result = check(&database, None, dump.path(), 2, &mut output);
		let text = String::from_utf8(output).unwrap();

		assert!(matches!(result, Err(AppError::DumpDiffers)));
		assert!(
			text.contains(
				"Tracks: 4 rows in `top-tracks`, 2 here, 0 with the same number of listens.\n  \
				 Another number of listens (1):\n    The Paper Lanterns \u{2014} Harbour Lights: 1 \
				 here, 4 in the top\n  Only here (1):\n    1 Les Lanternes \u{2014} Marée basse\n  \
				 Only in the top (3):\n    3 Mira K. \u{2014} Night\n    2 Mira K. \u{2014} Day\n    \
				 ... and 1 more\n"
			),
			"{text}"
		);
		// Everything is printed before the command fails.
		assert!(text.contains("Loved tracks: 1 in the dump"), "{text}");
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
