//! The commands that work with the catalog.

use std::io::Write;
use std::time::Instant;

use ressikan_core::CatalogChange;
use ressikan_core::Database;

use crate::error::AppError;

/// `catalog rebuild`: builds the catalog again from the listens and the
/// ratings, and prints how it differs from the catalog before.
pub(crate) fn rebuild(database: &Database, output: &mut dyn Write) -> Result<(), AppError>
{
	let started = Instant::now();
	let report = database.rebuild_catalog()?;
	let elapsed = started.elapsed();

	writeln!(
		output,
		"Rebuilt the catalog from {} listens and {} loved tracks in {:.1} s.",
		report.listens,
		report.ratings,
		elapsed.as_secs_f64(),
	)?;
	writeln!(output, "Artists: {}.", describe_change(report.artists))?;
	writeln!(output, "Albums: {}.", describe_change(report.albums))?;
	writeln!(output, "Tracks: {}.", describe_change(report.tracks))?;
	writeln!(
		output,
		"Recording ids of tracks: {}.",
		describe_change(report.recordings)
	)?;
	writeln!(
		output,
		"Listens that point to another track or album now: {}; loved tracks: {}.",
		report.listens_repointed, report.ratings_repointed
	)?;

	if report.is_unchanged()
	{
		writeln!(
			output,
			"The catalog was already what the listens and the loved tracks give."
		)?;
	}
	else
	{
		writeln!(
			output,
			"The catalog differed from what the listens and the loved tracks give, and is in step \
			 with them now."
		)?;
	}

	Ok(())
}

/// The numbers of a change in words.
fn describe_change(change: CatalogChange) -> String
{
	format!(
		"{} before, {} after ({} added, {} removed, {} changed)",
		change.before, change.after, change.added, change.removed, change.changed
	)
}

#[cfg(test)]
mod tests
{
	use ressikan_core::Database;
	use ressikan_core::ReceivedListens;
	use ressikan_core::Timestamp;
	use ressikan_core::UserName;
	use tempfile::TempDir;

	use super::rebuild;

	/// A database with one listen of a made-up track on an album.
	fn database_with_a_listen() -> (TempDir, Database)
	{
		let directory = tempfile::tempdir().unwrap();
		let database = Database::open(&directory.path().join("ressikan.db")).unwrap();
		let user = database
			.create_user(
				&UserName::parse("Mira").unwrap(),
				Timestamp::from_seconds(1_000),
			)
			.unwrap();
		let created = database
			.create_token(user.id, "test player", Timestamp::from_seconds(2_000))
			.unwrap();
		let body = concat!(
			r#"{"listen_type":"single","payload":[{"listened_at":1796049531,"#,
			r#""track_metadata":{"artist_name":"The Paper Lanterns","#,
			r#""track_name":"Harbour Lights","release_name":"Low Tide"}}]}"#,
		);

		database
			.receive_listens(&ReceivedListens {
				received_at: Timestamp::from_seconds(3_000),
				user_id: user.id,
				token_id: created.token.id,
				content_type: None,
				user_agent: None,
				body: body.as_bytes(),
			})
			.unwrap();

		(directory, database)
	}

	/// Runs the command and returns what it printed, without the first
	/// line: it has the time that the rebuild took.
	fn printed(database: &Database) -> Vec<String>
	{
		let mut output = Vec::new();

		rebuild(database, &mut output).unwrap();

		let text = String::from_utf8(output).unwrap();
		let mut lines = text.lines().map(str::to_owned);
		let first = lines.next().unwrap();

		assert!(
			first.starts_with("Rebuilt the catalog from 1 listens and 0 loved tracks in "),
			"{first}"
		);

		lines.collect()
	}

	#[test]
	fn a_rebuild_says_that_nothing_changed_when_nothing_did()
	{
		let (_directory, database) = database_with_a_listen();

		assert_eq!(
			printed(&database),
			[
				"Artists: 1 before, 1 after (0 added, 0 removed, 0 changed).",
				"Albums: 1 before, 1 after (0 added, 0 removed, 0 changed).",
				"Tracks: 1 before, 1 after (0 added, 0 removed, 0 changed).",
				"Recording ids of tracks: 0 before, 0 after (0 added, 0 removed, 0 changed).",
				"Listens that point to another track or album now: 0; loved tracks: 0.",
				"The catalog was already what the listens and the loved tracks give.",
			]
		);
	}

	#[test]
	fn a_rebuild_says_what_it_put_right()
	{
		let (directory, database) = database_with_a_listen();

		// The spelling of the artist is spoiled behind the back of the
		// storage.
		rusqlite::Connection::open(directory.path().join("ressikan.db"))
			.unwrap()
			.execute("UPDATE artists SET name = 'WRONG'", [])
			.unwrap();

		let lines = printed(&database);

		assert_eq!(
			lines[0],
			"Artists: 1 before, 1 after (0 added, 0 removed, 1 changed)."
		);
		assert_eq!(
			lines[5],
			"The catalog differed from what the listens and the loved tracks give, and is in step \
			 with them now."
		);
		// The second rebuild finds everything in order.
		assert_eq!(
			printed(&database)[5],
			"The catalog was already what the listens and the loved tracks give."
		);
	}
}
