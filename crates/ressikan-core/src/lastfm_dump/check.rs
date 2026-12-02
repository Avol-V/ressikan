//! The comparison of an imported Last.fm history with the tops of the same
//! dump.
//!
//! The tops are how Last.fm itself groups the scrobbles of the account into
//! tracks, artists and albums, with the number of plays of each. Comparing
//! them with the listens that the import stored shows where the rules of
//! this catalog and the rules of Last.fm part. Every difference has to be
//! explained: either it is a merge that Last.fm makes and this catalog must
//! not make on its own, or it is a fault of the rule.
//!
//! Only the listens that came from imports of Last.fm are compared, so the
//! result does not change when clients send new listens.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::params;
use serde_json::Value;

use crate::database::Database;
use crate::feedback::Score;
use crate::import_runs::ImportSource;
use crate::lastfm_dump::DumpList;
use crate::lastfm_dump::LOVED_TRACKS;
use crate::lastfm_dump::LastfmDumpError;
use crate::lastfm_dump::ListKind;
use crate::lastfm_dump::LovedTrack;
use crate::lastfm_dump::Order;
use crate::lastfm_dump::number_of;
use crate::lastfm_dump::required_name;
use crate::lastfm_dump::text_of;
use crate::name_key::NameKey;
use crate::users::UserId;

/// The top of tracks.
const TOP_TRACKS: ListKind = ListKind {
	directory: "top-tracks",
	root: "toptracks",
	item: "track",
};

/// The top of albums.
const TOP_ALBUMS: ListKind = ListKind {
	directory: "top-albums",
	root: "topalbums",
	item: "album",
};

/// The top of artists.
const TOP_ARTISTS: ListKind = ListKind {
	directory: "top-artists",
	root: "topartists",
	item: "artist",
};

/// What stands between an artist and a title in the name of a track or of
/// an album.
const NAME_SEPARATOR: &str = " \u{2014} ";

/// What stands between the two keys of a track or of an album. A key has no
/// line break, so the border cannot be mistaken.
const KEY_SEPARATOR: char = '\n';

/// A group of listens here, or a row of a top there, with its number of
/// plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted
{
	/// The name as it is spelled: `Artist — Title`, or the artist alone.
	pub name: String,

	/// The number of plays.
	pub count: u64,
}

/// A thing whose number of plays here differs from Last.fm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountDifference
{
	/// The name as this catalog spells it.
	pub name: String,

	/// The number of plays here.
	pub ours: u64,

	/// The number of plays in the top, over all its rows of this name.
	pub theirs: u64,
}

/// One thing here that stands for several rows of a top: Last.fm keeps
/// apart what the key of a name joins, for example two Unicode forms of one
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinedRows
{
	/// The name as this catalog spells it.
	pub name: String,

	/// The number of plays here.
	pub ours: u64,

	/// The rows of the top.
	pub rows: Vec<Counted>,
}

/// How one top of Last.fm compares with the listens here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TopComparison
{
	/// The number of rows of the top.
	pub rows: u32,

	/// The number of things here.
	pub ours: u32,

	/// The things with the same number of plays here and there.
	pub same: u32,

	/// The things here that stand for several rows of the top. They are
	/// counted in `same` or listed in `different` like any other.
	pub joined: Vec<JoinedRows>,

	/// The things with another number of plays, the most played first.
	pub different: Vec<CountDifference>,

	/// The things that only this catalog has, the most played first.
	pub only_ours: Vec<Counted>,

	/// The rows that only the top has, the most played first.
	pub only_theirs: Vec<Counted>,
}

impl TopComparison
{
	/// Whether every thing has the same number of plays here and there.
	#[must_use]
	pub fn agrees(&self) -> bool
	{
		self.different.is_empty() && self.only_ours.is_empty() && self.only_theirs.is_empty()
	}
}

/// A loved track that is spelled differently here and in the dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Respelled
{
	/// `Artist — Title` as the rating here has it.
	pub ours: String,

	/// `Artist — Title` as the dump has it.
	pub theirs: String,
}

/// How the loved tracks of the dump compare with the ratings here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LovedComparison
{
	/// The number of loved tracks in the dump.
	pub theirs: u32,

	/// The number of loves here that came from imports of Last.fm.
	pub ours: u32,

	/// The loves that are the same here and there: the names byte for byte
	/// and the time.
	pub same: u32,

	/// The loves of one track whose names differ in their bytes.
	pub respelled: Vec<Respelled>,

	/// The loves with the same names and another time.
	pub retimed: Vec<String>,

	/// The loved tracks of the dump that have no love here.
	pub missing: Vec<String>,

	/// The loves here that the dump does not have.
	pub extra: Vec<String>,
}

impl LovedComparison
{
	/// Whether the loves here are exactly the loved tracks of the dump.
	#[must_use]
	pub fn agrees(&self) -> bool
	{
		self.respelled.is_empty()
			&& self.retimed.is_empty()
			&& self.missing.is_empty()
			&& self.extra.is_empty()
	}
}

/// How an imported history compares with the dump it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastfmCheckReport
{
	/// The Last.fm user that the dump belongs to, if its pages say.
	pub account: Option<String>,

	/// The number of listens here that came from imports of Last.fm.
	pub listens: u64,

	/// Tracks against `top-tracks`; `None` if the dump has no such top.
	pub tracks: Option<TopComparison>,

	/// Artists against `top-artists`.
	pub artists: Option<TopComparison>,

	/// Albums against `top-albums`, by the artist and the title. Last.fm
	/// puts an album under its album artist, which the history of a dump
	/// does not have, so compilations differ here by nature.
	pub albums: Option<TopComparison>,

	/// Albums against `top-albums` by the title alone, whatever the artist.
	pub album_titles: Option<TopComparison>,

	/// The loved tracks.
	pub loved: LovedComparison,
}

impl LastfmCheckReport
{
	/// Whether nothing differs. The albums by artist are left out: see
	/// [`LastfmCheckReport::albums`].
	#[must_use]
	pub fn agrees(&self) -> bool
	{
		let top_agrees =
			|top: &Option<TopComparison>| top.as_ref().is_none_or(TopComparison::agrees);

		top_agrees(&self.tracks)
			&& top_agrees(&self.artists)
			&& top_agrees(&self.album_titles)
			&& self.loved.agrees()
	}
}

impl Database
{
	/// Compares the listens and the loves that were imported from Last.fm
	/// for a user with the tops and the loved tracks of a dump.
	///
	/// Nothing is written.
	///
	/// # Errors
	///
	/// Fails if the dump cannot be read, is not a dump or is not whole, or
	/// if the storage fails.
	pub fn check_lastfm_dump(
		&self,
		user_id: UserId,
		dump: &Path,
	) -> Result<LastfmCheckReport, LastfmDumpError>
	{
		let top_tracks = read_top(dump, TOP_TRACKS, true)?;
		let top_artists = read_top(dump, TOP_ARTISTS, false)?;
		let top_albums = read_top(dump, TOP_ALBUMS, true)?;
		let (loved_tracks, account) = read_loved(dump)?;

		let connection = self.connection();

		let listens: u32 = connection.query_row(
			"SELECT count(*)
			FROM listens
			JOIN import_runs ON import_runs.id = listens.import_run_id
			WHERE listens.user_id = ?1 AND import_runs.source = ?2",
			params![user_id, ImportSource::LastfmDump],
			|row| row.get(0),
		)?;

		let tracks = match top_tracks
		{
			Some(rows) => Some(compare(
				our_counts(
					&connection,
					user_id,
					"JOIN tracks ON tracks.id = listens.track_id
					JOIN artists ON artists.id = tracks.artist_id",
					"artists.name_key || char(10) || tracks.name_key",
					"artists.name, tracks.name",
					"tracks.id",
				)?,
				rows.iter().map(TopRow::keyed_by_artist_and_name).collect(),
			)),
			None => None,
		};

		let artists = match top_artists
		{
			Some(rows) => Some(compare(
				our_counts(
					&connection,
					user_id,
					"JOIN tracks ON tracks.id = listens.track_id
					JOIN artists ON artists.id = tracks.artist_id",
					"artists.name_key",
					"NULL, artists.name",
					"artists.id",
				)?,
				rows.iter().map(TopRow::keyed_by_name).collect(),
			)),
			None => None,
		};

		let (albums, album_titles) = match top_albums
		{
			Some(rows) => (
				Some(compare(
					our_counts(
						&connection,
						user_id,
						"JOIN albums ON albums.id = listens.album_id
						JOIN artists ON artists.id = albums.artist_id",
						"artists.name_key || char(10) || albums.name_key",
						"artists.name, albums.name",
						"albums.id",
					)?,
					rows.iter().map(TopRow::keyed_by_artist_and_name).collect(),
				)),
				Some(compare(
					our_counts(
						&connection,
						user_id,
						"JOIN albums ON albums.id = listens.album_id",
						"albums.name_key",
						"NULL, min(albums.name)",
						"albums.name_key",
					)?,
					join_rows_of_one_title(&rows),
				)),
			),
			None => (None, None),
		};

		let loved = compare_loved(&connection, user_id, &loved_tracks)?;

		Ok(LastfmCheckReport {
			account,
			listens: u64::from(listens),
			tracks,
			artists,
			albums,
			album_titles,
			loved,
		})
	}
}

/// A row of a top of Last.fm.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TopRow
{
	/// The artist of a track or of an album; `None` in the top of artists.
	artist: Option<String>,

	/// The name of the artist, or the title of the track or of the album.
	name: String,

	/// The number of plays.
	playcount: u64,
}

/// A thing to compare: its key, its name for people, its number of plays.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Keyed
{
	key: String,
	name: String,
	count: u64,
}

impl TopRow
{
	/// The row as a track or an album: by the keys of its artist and of its
	/// title.
	fn keyed_by_artist_and_name(&self) -> Keyed
	{
		let artist = self.artist.as_deref().unwrap_or_default();

		Keyed {
			key: format!(
				"{}{KEY_SEPARATOR}{}",
				NameKey::of(artist),
				NameKey::of(&self.name)
			),
			name: format!("{artist}{NAME_SEPARATOR}{}", self.name),
			count: self.playcount,
		}
	}

	/// The row by the key of its name alone.
	fn keyed_by_name(&self) -> Keyed
	{
		Keyed {
			key: NameKey::of(&self.name).as_str().to_owned(),
			name: self.name.clone(),
			count: self.playcount,
		}
	}
}

/// The rows of the top of albums as titles: all rows of one title, whatever
/// their artists, become one thing.
fn join_rows_of_one_title(rows: &[TopRow]) -> Vec<Keyed>
{
	let mut titles: Vec<Keyed> = Vec::new();
	let mut positions: HashMap<String, usize> = HashMap::new();

	for row in rows
	{
		let keyed = row.keyed_by_name();

		match positions.get(&keyed.key)
		{
			Some(&position) => titles[position].count += keyed.count,
			None =>
			{
				positions.insert(keyed.key.clone(), titles.len());
				titles.push(keyed);
			},
		}
	}

	titles
}

/// Reads a top of the dump. `None` if the dump has no such directory: the
/// tops are an extra, and a dump without them can still be checked for the
/// rest.
fn read_top(
	dump: &Path,
	kind: ListKind,
	has_artist: bool,
) -> Result<Option<Vec<TopRow>>, LastfmDumpError>
{
	if !dump.join(kind.directory).is_dir()
	{
		return Ok(None);
	}

	let mut rows = Vec::new();

	DumpList::open(dump, kind)?.walk(Order::AsDumped, |path, item| {
		let row = read_top_row(item, has_artist).map_err(|reason| LastfmDumpError::Format {
			path: path.to_owned(),
			reason,
		})?;

		rows.push(row);

		Ok(true)
	})?;

	Ok(Some(rows))
}

/// Reads a row of a top.
fn read_top_row(item: &Value, has_artist: bool) -> Result<TopRow, String>
{
	let artist = if has_artist
	{
		let artist = item.get("artist").unwrap_or(&Value::Null);

		Some(required_name(text_of(artist, "name"), "artist")?.to_owned())
	}
	else
	{
		None
	};

	Ok(TopRow {
		artist,
		name: required_name(text_of(item, "name"), "name")?.to_owned(),
		playcount: number_of(item, "playcount")
			.ok_or_else(|| "an item has no number `playcount`".to_owned())?,
	})
}

/// Reads the loved tracks of the dump, and the Last.fm user of the list.
fn read_loved(dump: &Path) -> Result<(Vec<LovedTrack>, Option<String>), LastfmDumpError>
{
	let mut loved = Vec::new();

	let summary = DumpList::open(dump, LOVED_TRACKS)?.walk(Order::AsDumped, |path, item| {
		let track = LovedTrack::read(item).map_err(|reason| LastfmDumpError::Format {
			path: path.to_owned(),
			reason,
		})?;

		loved.push(track);

		Ok(true)
	})?;

	Ok((loved, summary.account))
}

/// Counts the listens of a user that came from imports of Last.fm, in
/// groups.
///
/// The parts of the query are given by the caller: how the catalog is
/// joined to `listens`, the expression of the key of a group, the two
/// columns of its name (the artist, which may be `NULL`, and the name or
/// the title), and what the listens are grouped by.
fn our_counts(
	connection: &Connection,
	user_id: UserId,
	joins: &str,
	key: &str,
	names: &str,
	group: &str,
) -> rusqlite::Result<Vec<Keyed>>
{
	let mut statement = connection.prepare(&format!(
		"SELECT {key}, {names}, count(*)
		FROM listens
		JOIN import_runs ON import_runs.id = listens.import_run_id
		{joins}
		WHERE listens.user_id = ?1 AND import_runs.source = ?2
		GROUP BY {group}"
	))?;

	statement
		.query_map(params![user_id, ImportSource::LastfmDump], |row| {
			let artist: Option<String> = row.get(1)?;
			let name: String = row.get(2)?;

			Ok(Keyed {
				key: row.get(0)?,
				name: match artist
				{
					Some(artist) => format!("{artist}{NAME_SEPARATOR}{name}"),
					None => name,
				},
				count: u64::from(row.get::<_, u32>(3)?),
			})
		})?
		.collect()
}

/// Compares the things here with the rows of a top by their keys.
fn compare(ours: Vec<Keyed>, theirs: Vec<Keyed>) -> TopComparison
{
	let mut comparison = TopComparison {
		rows: u32::try_from(theirs.len()).unwrap_or(u32::MAX),
		ours: u32::try_from(ours.len()).unwrap_or(u32::MAX),
		..TopComparison::default()
	};

	// Several rows of the top may have one key.
	let mut rows_by_key: HashMap<String, Vec<Counted>> = HashMap::new();

	for row in theirs
	{
		rows_by_key.entry(row.key).or_default().push(Counted {
			name: row.name,
			count: row.count,
		});
	}

	for thing in ours
	{
		let Some(rows) = rows_by_key.remove(&thing.key)
		else
		{
			comparison.only_ours.push(Counted {
				name: thing.name,
				count: thing.count,
			});

			continue;
		};

		let theirs: u64 = rows.iter().map(|row| row.count).sum();

		if theirs == thing.count
		{
			comparison.same += 1;
		}
		else
		{
			comparison.different.push(CountDifference {
				name: thing.name.clone(),
				ours: thing.count,
				theirs,
			});
		}

		if rows.len() > 1
		{
			comparison.joined.push(JoinedRows {
				name: thing.name,
				ours: thing.count,
				rows,
			});
		}
	}

	comparison.only_theirs = rows_by_key.into_values().flatten().collect();

	// The most played first, and the name to make the order stable.
	comparison.joined.sort_by(|first, second| {
		second
			.ours
			.cmp(&first.ours)
			.then_with(|| first.name.cmp(&second.name))
	});
	comparison.different.sort_by(|first, second| {
		second
			.ours
			.max(second.theirs)
			.cmp(&first.ours.max(first.theirs))
			.then_with(|| first.name.cmp(&second.name))
	});

	for list in [&mut comparison.only_ours, &mut comparison.only_theirs]
	{
		list.sort_by(|first, second| {
			second
				.count
				.cmp(&first.count)
				.then_with(|| first.name.cmp(&second.name))
		});
	}

	comparison
}

/// Compares the loved tracks of the dump with the loves that imports of
/// Last.fm stored for the user.
fn compare_loved(
	connection: &Connection,
	user_id: UserId,
	theirs: &[LovedTrack],
) -> rusqlite::Result<LovedComparison>
{
	/// A love here: the names as they are stored and the time.
	struct Love
	{
		artist_name: String,
		track_name: String,
		rated_at: i64,
		matched: bool,
	}

	let mut statement = connection.prepare(
		"SELECT feedback.artist_name, feedback.track_name, feedback.rated_at
		FROM feedback
		JOIN import_runs ON import_runs.id = feedback.import_run_id
		WHERE feedback.user_id = ?1 AND import_runs.source = ?2 AND feedback.score = ?3
		ORDER BY feedback.id",
	)?;
	let mut ours: Vec<Love> = statement
		.query_map(
			params![user_id, ImportSource::LastfmDump, Score::Loved],
			|row| {
				Ok(Love {
					artist_name: row.get(0)?,
					track_name: row.get(1)?,
					rated_at: row.get(2)?,
					matched: false,
				})
			},
		)?
		.collect::<Result<_, _>>()?;

	// A user has one love of a track, so a pair of keys finds at most one.
	let by_key: HashMap<(NameKey, NameKey), usize> = ours
		.iter()
		.enumerate()
		.map(|(index, love)| {
			(
				(
					NameKey::of(&love.artist_name),
					NameKey::of(&love.track_name),
				),
				index,
			)
		})
		.collect();

	let name_of = |artist: &str, track: &str| format!("{artist}{NAME_SEPARATOR}{track}");
	let mut comparison = LovedComparison {
		theirs: u32::try_from(theirs.len()).unwrap_or(u32::MAX),
		ours: u32::try_from(ours.len()).unwrap_or(u32::MAX),
		..LovedComparison::default()
	};

	for track in theirs
	{
		let key = (
			NameKey::of(&track.artist_name),
			NameKey::of(&track.track_name),
		);
		let their_name = name_of(&track.artist_name, &track.track_name);

		let Some(love) = by_key.get(&key).map(|&index| &mut ours[index])
		else
		{
			comparison.missing.push(their_name);

			continue;
		};

		if love.matched
		{
			// Two loved tracks of the dump with one key: the second has no
			// love of its own here.
			comparison.missing.push(their_name);
		}
		else if love.artist_name != track.artist_name || love.track_name != track.track_name
		{
			comparison.respelled.push(Respelled {
				ours: name_of(&love.artist_name, &love.track_name),
				theirs: their_name,
			});
		}
		else if love.rated_at != track.loved_at.as_seconds()
		{
			comparison.retimed.push(their_name);
		}
		else
		{
			comparison.same += 1;
		}

		love.matched = true;
	}

	comparison.extra = ours
		.iter()
		.filter(|love| !love.matched)
		.map(|love| name_of(&love.artist_name, &love.track_name))
		.collect();

	Ok(comparison)
}

#[cfg(test)]
mod tests
{
	use serde_json::Value;
	use serde_json::json;

	use super::CountDifference;
	use super::Counted;
	use super::JoinedRows;
	use super::LastfmCheckReport;
	use super::Respelled;
	use super::TOP_ALBUMS;
	use super::TOP_ARTISTS;
	use super::TOP_TRACKS;
	use super::TopComparison;
	use crate::lastfm_dump::LOVED_TRACKS;
	use crate::lastfm_dump::LastfmDumpError;
	use crate::lastfm_dump::RECENT_TRACKS;
	use crate::lastfm_dump::testing::ACCOUNT;
	use crate::lastfm_dump::testing::TestDump;
	use crate::lastfm_dump::testing::loved;
	use crate::lastfm_dump::testing::scrobble;
	use crate::lastfm_dump::testing::top_artist;
	use crate::lastfm_dump::testing::top_row;
	use crate::listens::ListenFacts;
	use crate::testing::TestDatabase;
	use crate::timestamp::Timestamp;

	/// The history of the tests, newest first: two artists, three tracks,
	/// two albums and a scrobble without an album.
	fn history() -> Vec<Value>
	{
		vec![
			scrobble(6_000, "Les Lanternes", "Marée basse", ""),
			scrobble(5_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
			scrobble(4_000, "The Paper Lanterns", "Night Ferry", "Low Tide"),
			scrobble(3_000, "Les Lanternes", "Marée basse", "Night Drive"),
			scrobble(2_000, "The Paper Lanterns", "Harbour Lights", "Low Tide"),
			scrobble(1_000, "The Paper Lanterns", "Harbour Lights", "Night Drive"),
		]
	}

	/// The tops that Last.fm would give for [`history`] if it grouped the
	/// scrobbles as this catalog does.
	fn write_agreeing_tops(dump: &TestDump)
	{
		dump.write_list(
			TOP_TRACKS,
			&[
				top_row("The Paper Lanterns", "Harbour Lights", 3),
				top_row("Les Lanternes", "Marée basse", 2),
				top_row("The Paper Lanterns", "Night Ferry", 1),
			],
			2,
		);
		dump.write_list(
			TOP_ARTISTS,
			&[
				top_artist("The Paper Lanterns", 4),
				top_artist("Les Lanternes", 2),
			],
			200,
		);
		dump.write_list(
			TOP_ALBUMS,
			&[
				top_row("The Paper Lanterns", "Low Tide", 3),
				top_row("The Paper Lanterns", "Night Drive", 1),
				top_row("Les Lanternes", "Night Drive", 1),
			],
			200,
		);
	}

	/// A dump with [`history`], one loved track and no tops yet.
	fn dump_without_tops() -> TestDump
	{
		let dump = TestDump::new();

		dump.write_list(RECENT_TRACKS, &history(), 4);
		dump.write_list(
			LOVED_TRACKS,
			&[loved(2_500, "The Paper Lanterns", "Harbour Lights")],
			200,
		);

		dump
	}

	/// Imports the dump for a new user and compares it with itself.
	fn import_and_check(dump: &TestDump) -> LastfmCheckReport
	{
		let test = TestDatabase::new();
		let user = test.user("mira");

		test.database()
			.import_lastfm_dump(user.id, dump.path(), Timestamp::from_seconds(9_000))
			.unwrap();

		test.database()
			.check_lastfm_dump(user.id, dump.path())
			.unwrap()
	}

	/// A counted thing.
	fn counted(name: &str, count: u64) -> Counted
	{
		Counted {
			name: name.to_owned(),
			count,
		}
	}

	#[test]
	fn an_import_agrees_with_tops_that_group_as_the_catalog_does()
	{
		let dump = dump_without_tops();

		write_agreeing_tops(&dump);

		let report = import_and_check(&dump);

		assert!(report.agrees(), "{report:?}");
		assert_eq!(report.account.as_deref(), Some(ACCOUNT));
		assert_eq!(report.listens, 6);
		assert_eq!(
			report.tracks,
			Some(TopComparison {
				rows: 3,
				ours: 3,
				same: 3,
				..TopComparison::default()
			})
		);
		assert_eq!(
			report.artists,
			Some(TopComparison {
				rows: 2,
				ours: 2,
				same: 2,
				..TopComparison::default()
			})
		);
		assert_eq!(
			report.albums,
			Some(TopComparison {
				rows: 3,
				ours: 3,
				same: 3,
				..TopComparison::default()
			})
		);
		// Two titles: `Night Drive` of both artists is one of them.
		assert_eq!(
			report.album_titles,
			Some(TopComparison {
				rows: 2,
				ours: 2,
				same: 2,
				..TopComparison::default()
			})
		);
		assert_eq!(report.loved.theirs, 1);
		assert_eq!(report.loved.ours, 1);
		assert_eq!(report.loved.same, 1);
	}

	#[test]
	fn rows_that_lastfm_keeps_apart_and_the_key_joins_are_listed_and_summed()
	{
		let dump = TestDump::new();

		// The artist once composed and once decomposed, and once with two
		// spaces: three artists and three tracks for Last.fm, one here.
		dump.write_list(
			RECENT_TRACKS,
			&[
				scrobble(4_000, "Caf\u{e9}  Noir", "Marée basse", ""),
				scrobble(3_000, "Cafe\u{301} Noir", "Marée Basse", ""),
				scrobble(2_000, "Caf\u{e9} Noir", "Marée basse", ""),
				scrobble(1_000, "Caf\u{e9} Noir", "Marée basse", ""),
			],
			200,
		);
		dump.write_list(LOVED_TRACKS, &[], 200);
		dump.write_list(
			TOP_TRACKS,
			&[
				top_row("Caf\u{e9} Noir", "Marée basse", 2),
				top_row("Cafe\u{301} Noir", "Marée Basse", 1),
				top_row("Caf\u{e9}  Noir", "Marée basse", 1),
			],
			200,
		);
		dump.write_list(
			TOP_ARTISTS,
			&[
				top_artist("Caf\u{e9} Noir", 2),
				top_artist("Cafe\u{301} Noir", 1),
				top_artist("Caf\u{e9}  Noir", 1),
			],
			200,
		);

		let report = import_and_check(&dump);

		// The numbers add up, so this is no difference.
		assert!(report.agrees(), "{report:?}");
		assert_eq!(
			report.tracks,
			Some(TopComparison {
				rows: 3,
				ours: 1,
				same: 1,
				joined: vec![JoinedRows {
					name: "Caf\u{e9} Noir \u{2014} Marée basse".to_owned(),
					ours: 4,
					rows: vec![
						counted("Caf\u{e9} Noir \u{2014} Marée basse", 2),
						counted("Cafe\u{301} Noir \u{2014} Marée Basse", 1),
						counted("Caf\u{e9}  Noir \u{2014} Marée basse", 1),
					],
				}],
				..TopComparison::default()
			})
		);

		let artists = report.artists.unwrap();

		assert_eq!((artists.rows, artists.ours, artists.same), (3, 1, 1));
		assert_eq!(artists.joined.len(), 1);
		assert_eq!(artists.joined[0].ours, 4);
	}

	#[test]
	fn what_lastfm_groups_otherwise_is_listed_by_kind()
	{
		let dump = dump_without_tops();

		dump.write_list(
			TOP_TRACKS,
			&[
				// The top has the artist as the client sent it, the history
				// as Last.fm corrected it.
				top_row("The Paper Lantern", "Harbour Lights", 3),
				// Another number of plays.
				top_row("Les Lanternes", "Marée basse", 5),
				top_row("The Paper Lanterns", "Night Ferry", 1),
			],
			200,
		);
		// Last.fm counts one artist under the name of another.
		dump.write_list(TOP_ARTISTS, &[top_artist("The Paper Lanterns", 6)], 200);
		// Last.fm puts a compilation under its album artist.
		dump.write_list(
			TOP_ALBUMS,
			&[
				top_row("The Paper Lanterns", "Low Tide", 3),
				top_row("Various Artists", "Night Drive", 2),
			],
			200,
		);

		let report = import_and_check(&dump);

		assert!(!report.agrees());
		assert_eq!(
			report.tracks,
			Some(TopComparison {
				rows: 3,
				ours: 3,
				same: 1,
				joined: Vec::new(),
				different: vec![CountDifference {
					name: "Les Lanternes \u{2014} Marée basse".to_owned(),
					ours: 2,
					theirs: 5,
				}],
				only_ours: vec![counted("The Paper Lanterns \u{2014} Harbour Lights", 3)],
				only_theirs: vec![counted("The Paper Lantern \u{2014} Harbour Lights", 3)],
			})
		);
		assert_eq!(
			report.artists,
			Some(TopComparison {
				rows: 1,
				ours: 2,
				same: 0,
				joined: Vec::new(),
				different: vec![CountDifference {
					name: "The Paper Lanterns".to_owned(),
					ours: 4,
					theirs: 6,
				}],
				only_ours: vec![counted("Les Lanternes", 2)],
				only_theirs: Vec::new(),
			})
		);

		let albums = report.albums.unwrap();

		assert_eq!(albums.same, 1);
		assert_eq!(
			albums.only_ours,
			[
				counted("Les Lanternes \u{2014} Night Drive", 1),
				counted("The Paper Lanterns \u{2014} Night Drive", 1),
			]
		);
		assert_eq!(
			albums.only_theirs,
			[counted("Various Artists \u{2014} Night Drive", 2)]
		);

		// By the title alone the albums are the same: only the artist of
		// the album differs, and the history does not have it.
		assert!(report.album_titles.unwrap().agrees());
	}

	#[test]
	fn albums_by_artist_do_not_decide_whether_the_import_agrees()
	{
		let dump = dump_without_tops();

		write_agreeing_tops(&dump);
		dump.write_list(
			TOP_ALBUMS,
			&[
				top_row("The Paper Lanterns", "Low Tide", 3),
				top_row("Various Artists", "Night Drive", 2),
			],
			200,
		);

		let report = import_and_check(&dump);

		assert!(!report.albums.as_ref().unwrap().agrees());
		assert!(report.agrees());
	}

	#[test]
	fn loved_tracks_are_compared_byte_for_byte()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let imported = TestDump::new();

		imported.write_list(RECENT_TRACKS, &[], 200);
		imported.write_list(
			LOVED_TRACKS,
			&[
				loved(4_000, "The Paper Lanterns", "Night Ferry"),
				loved(3_000, "Les Lanternes", "Marée basse"),
				loved(2_000, "The Paper Lanterns", "Harbour Lights"),
				loved(1_000, "Mira K.", "Ночь"),
			],
			200,
		);

		test.database()
			.import_lastfm_dump(user.id, imported.path(), Timestamp::from_seconds(9_000))
			.unwrap();

		// The same account dumped later: one love is as it was, one is
		// spelled in another case, one has another time, one is gone and
		// one is new.
		let later = TestDump::new();

		later.write_list(RECENT_TRACKS, &[], 200);
		later.write_list(
			LOVED_TRACKS,
			&[
				loved(5_000, "Les Lanternes", "Port de nuit"),
				loved(4_000, "The Paper Lanterns", "Night Ferry"),
				loved(3_000, "LES LANTERNES", "Marée basse"),
				loved(2_222, "The Paper Lanterns", "Harbour Lights"),
			],
			200,
		);

		let report = test
			.database()
			.check_lastfm_dump(user.id, later.path())
			.unwrap();

		assert!(!report.agrees());
		assert_eq!((report.loved.theirs, report.loved.ours), (4, 4));
		assert_eq!(report.loved.same, 1);
		assert_eq!(
			report.loved.respelled,
			[Respelled {
				ours: "Les Lanternes \u{2014} Marée basse".to_owned(),
				theirs: "LES LANTERNES \u{2014} Marée basse".to_owned(),
			}]
		);
		assert_eq!(
			report.loved.retimed,
			["The Paper Lanterns \u{2014} Harbour Lights"]
		);
		assert_eq!(
			report.loved.missing,
			["Les Lanternes \u{2014} Port de nuit"]
		);
		assert_eq!(report.loved.extra, ["Mira K. \u{2014} Ночь"]);
	}

	#[test]
	fn a_dump_without_tops_is_checked_for_the_rest()
	{
		let report = import_and_check(&dump_without_tops());

		assert_eq!(report.tracks, None);
		assert_eq!(report.artists, None);
		assert_eq!(report.albums, None);
		assert_eq!(report.album_titles, None);
		assert_eq!(report.loved.same, 1);
		assert!(report.agrees());
	}

	#[test]
	fn listens_of_clients_are_not_compared()
	{
		let test = TestDatabase::new();
		let (user, submission_id) = test.user_with_submission("mira");
		let dump = dump_without_tops();

		write_agreeing_tops(&dump);
		test.database()
			.import_lastfm_dump(user.id, dump.path(), Timestamp::from_seconds(9_000))
			.unwrap();

		// A track played after the dump was made, and a known one again.
		let played_later = |listened_at, track_name: &str| ListenFacts {
			listened_at: Timestamp::from_seconds(listened_at),
			artist_name: "The Paper Lanterns".to_owned(),
			track_name: track_name.to_owned(),
			album_name: Some("Low Tide".to_owned()),
			album_artist_name: None,
			recording_mbid: None,
			release_mbid: None,
			artist_mbids: Vec::new(),
			track_number: None,
			duration_ms: None,
			additional_info: None,
		};

		test.database()
			.record_listens_of_submission(
				submission_id,
				&[
					played_later(7_000, "Harbour Lights"),
					played_later(8_000, "Open Water"),
				],
				Timestamp::from_seconds(9_500),
			)
			.unwrap();

		let report = test
			.database()
			.check_lastfm_dump(user.id, dump.path())
			.unwrap();

		assert_eq!(report.listens, 6);
		assert!(report.agrees(), "{report:?}");
	}

	#[test]
	fn a_database_without_the_import_differs_in_everything()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = dump_without_tops();

		write_agreeing_tops(&dump);

		let report = test
			.database()
			.check_lastfm_dump(user.id, dump.path())
			.unwrap();

		assert!(!report.agrees());
		assert_eq!(report.listens, 0);
		assert_eq!(report.tracks.unwrap().only_theirs.len(), 3);
		assert_eq!(
			report.loved.missing,
			["The Paper Lanterns \u{2014} Harbour Lights"]
		);
	}

	#[test]
	fn a_top_that_is_not_whole_is_an_error_not_a_difference()
	{
		let test = TestDatabase::new();
		let user = test.user("mira");
		let dump = dump_without_tops();

		// Three rows were reported, one is there.
		dump.write_page(
			TOP_TRACKS,
			1,
			3,
			json!([top_row("The Paper Lanterns", "Harbour Lights", 3)]),
		);

		assert!(matches!(
			test.database().check_lastfm_dump(user.id, dump.path()),
			Err(LastfmDumpError::Incomplete(_))
		));
	}
}
