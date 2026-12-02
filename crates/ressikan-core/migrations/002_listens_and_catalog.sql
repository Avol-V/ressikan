-- Migration 002: listens, ratings of tracks, the catalog derived from both,
-- and the runs of imports.
--
-- Listens and ratings are facts: they keep the names and the ids exactly as
-- a client or an import gave them, and they are never rewritten.
--
-- The catalog (artists, albums, tracks and the MusicBrainz ids linked to
-- tracks) is derived from the facts by the rules of `catalog.rs`. Nothing in
-- it is a source of truth: it can be emptied and built again from the facts,
-- and the result must be the same.
--
-- A name is compared by its key: Unicode NFC, lower case, no spaces at the
-- edges, every run of whitespace as one space (`name_key.rs`). Nothing else
-- is folded: not diacritics, not punctuation, not "feat." or "Remaster".

-- A run of an import: where a group of listens and ratings came from, and
-- how many of them there were.
CREATE TABLE import_runs (
	id INTEGER PRIMARY KEY,
	user_id INTEGER NOT NULL REFERENCES users (id),
	-- What was imported. `lastfm_dump`: raw answers of the Last.fm API saved
	-- page by page.
	source TEXT NOT NULL CHECK (source IN ('lastfm_dump')),
	-- The account in the source, for example the Last.fm user name.
	source_account TEXT,
	started_at INTEGER NOT NULL,
	finished_at INTEGER NOT NULL,
	-- Listens: all that the source has; those that became new rows; those
	-- that repeat another listen of the same source; those that the database
	-- had before the run. The last three add up to the first.
	listens_read INTEGER NOT NULL CHECK (listens_read >= 0),
	listens_added INTEGER NOT NULL CHECK (listens_added >= 0),
	listens_repeated INTEGER NOT NULL CHECK (listens_repeated >= 0),
	listens_known INTEGER NOT NULL CHECK (listens_known >= 0),
	-- The same four numbers for loved tracks.
	loves_read INTEGER NOT NULL CHECK (loves_read >= 0),
	loves_added INTEGER NOT NULL CHECK (loves_added >= 0),
	loves_repeated INTEGER NOT NULL CHECK (loves_repeated >= 0),
	loves_known INTEGER NOT NULL CHECK (loves_known >= 0),
	CHECK (listens_read = listens_added + listens_repeated + listens_known),
	CHECK (loves_read = loves_added + loves_repeated + loves_known)
) STRICT;

-- An artist: one key of a name. `A feat. B` is an artist of its own, apart
-- from `A`, as on Last.fm.
CREATE TABLE artists (
	id INTEGER PRIMARY KEY,
	-- The spelling to show: the most frequent one among the listens.
	name TEXT NOT NULL,
	name_key TEXT NOT NULL UNIQUE CHECK (name_key <> '')
) STRICT;

-- A track: an artist and the key of a title. The album is not a part of
-- what a track is, so a track is the same on every album.
CREATE TABLE tracks (
	id INTEGER PRIMARY KEY,
	artist_id INTEGER NOT NULL REFERENCES artists (id),
	-- The spelling to show: the most frequent one among the listens.
	name TEXT NOT NULL,
	name_key TEXT NOT NULL CHECK (name_key <> ''),
	-- The id of the track for the clients of the ListenBrainz API: a UUID
	-- computed from the two keys (`msid.rs`). It does not depend on the row
	-- id, so it is the same after the catalog is built again.
	msid TEXT NOT NULL UNIQUE,
	UNIQUE (artist_id, name_key)
) STRICT;

-- An album: the artist of the album and the key of a title. The artist is
-- the album artist if a listen names one, and the artist of the track
-- otherwise; without an album artist a compilation falls apart into one
-- album per artist, as on Last.fm.
CREATE TABLE albums (
	id INTEGER PRIMARY KEY,
	artist_id INTEGER NOT NULL REFERENCES artists (id),
	-- The spelling to show: the most frequent one among the listens.
	name TEXT NOT NULL,
	name_key TEXT NOT NULL CHECK (name_key <> ''),
	UNIQUE (artist_id, name_key)
) STRICT;

-- A MusicBrainz recording id that listens of a track carried.
--
-- The link is a note, not an identity. A track may have several ids (a
-- studio and a live recording under one title), and one id may stand under
-- several tracks (two spellings of one recording); neither merges anything.
CREATE TABLE track_recordings (
	track_id INTEGER NOT NULL REFERENCES tracks (id),
	-- The id in the canonical form: lower case with hyphens.
	recording_mbid TEXT NOT NULL,
	-- Who said so. `client`: the id came in a submission of a client, so from
	-- the tags of the file. `lastfm`: it came from an import of Last.fm,
	-- whose ids change from one answer to another and are a hint at best.
	source TEXT NOT NULL CHECK (source IN ('client', 'lastfm')),
	-- How many listens of the track carried this id from this source.
	listen_count INTEGER NOT NULL CHECK (listen_count > 0),
	PRIMARY KEY (track_id, recording_mbid, source)
) STRICT, WITHOUT ROWID;

-- The tracks that an id stands under.
CREATE INDEX track_recordings_mbid ON track_recordings (recording_mbid);

-- A listen: a track that was played, as the client described it.
CREATE TABLE listens (
	id INTEGER PRIMARY KEY,
	user_id INTEGER NOT NULL REFERENCES users (id),
	-- When the track began to play.
	listened_at INTEGER NOT NULL,
	-- The names as they were sent.
	artist_name TEXT NOT NULL,
	track_name TEXT NOT NULL,
	album_name TEXT,
	album_artist_name TEXT,
	-- The ids as they were sent; they are not checked and not normalized.
	recording_mbid TEXT,
	release_mbid TEXT,
	-- A JSON array of the ids of the artists.
	artist_mbids TEXT,
	-- The number of the track on the album, as text: clients send `3`, `"3"`
	-- and `"3/12"` alike.
	track_number TEXT,
	-- The length of the track in milliseconds.
	duration_ms INTEGER,
	-- `additional_info` of a ListenBrainz listen: the same JSON object, in
	-- compact form. The bytes as they arrived are in the submission.
	additional_info TEXT,
	-- Where the listen came from: an item of a submission of a client or an
	-- import, exactly one of the two.
	submission_id INTEGER REFERENCES submissions (id),
	-- The position of the listen in the submission, from 0.
	submission_item INTEGER,
	import_run_id INTEGER REFERENCES import_runs (id),
	-- Derived from the names by the rules of the catalog.
	track_id INTEGER NOT NULL REFERENCES tracks (id),
	album_id INTEGER REFERENCES albums (id),
	CHECK ((submission_id IS NULL) <> (import_run_id IS NULL)),
	CHECK ((submission_id IS NULL) = (submission_item IS NULL))
) STRICT;

-- What makes a listen the same listen: the user, the second and the track.
-- A client that sends a listen again adds no second row, and two different
-- tracks in one second are both kept. The index also serves the listens of
-- a user in the order of time.
CREATE UNIQUE INDEX listens_identity ON listens (user_id, listened_at, track_id);

-- The listens of a track and of an album: their numbers and their
-- spellings.
CREATE INDEX listens_track ON listens (track_id);
CREATE INDEX listens_album ON listens (album_id) WHERE album_id IS NOT NULL;

-- The listens that a submission brought.
CREATE INDEX listens_submission ON listens (submission_id) WHERE submission_id IS NOT NULL;

-- The rating of a track by a user as it stands now: loved or hated. A
-- rating that was taken back has no row here; `feedback_events` remembers
-- it.
CREATE TABLE feedback (
	id INTEGER PRIMARY KEY,
	user_id INTEGER NOT NULL REFERENCES users (id),
	-- 1: loved; -1: hated.
	score INTEGER NOT NULL CHECK (score IN (-1, 1)),
	-- When the rating was given.
	rated_at INTEGER NOT NULL,
	-- The names and the id as they were given with the rating.
	artist_name TEXT NOT NULL,
	track_name TEXT NOT NULL,
	recording_mbid TEXT,
	-- Where the rating came from; neither is set for a rating given on the
	-- pages of the server itself.
	submission_id INTEGER REFERENCES submissions (id),
	import_run_id INTEGER REFERENCES import_runs (id),
	-- Derived from the names by the rules of the catalog.
	track_id INTEGER NOT NULL REFERENCES tracks (id),
	CHECK (submission_id IS NULL OR import_run_id IS NULL)
) STRICT;

-- A user has one rating of a track.
CREATE UNIQUE INDEX feedback_identity ON feedback (user_id, track_id);

-- The ratings of a track.
CREATE INDEX feedback_track ON feedback (track_id);

-- The journal of ratings: every time one was given or taken back. It shows
-- where a love went, and it is never rewritten.
CREATE TABLE feedback_events (
	id INTEGER PRIMARY KEY,
	user_id INTEGER NOT NULL REFERENCES users (id),
	-- When it happened.
	happened_at INTEGER NOT NULL,
	-- The rating after the event: 1 loved, -1 hated, 0 none.
	score INTEGER NOT NULL CHECK (score IN (-1, 0, 1)),
	-- The names and the id as they were given.
	artist_name TEXT NOT NULL,
	track_name TEXT NOT NULL,
	recording_mbid TEXT,
	submission_id INTEGER REFERENCES submissions (id),
	import_run_id INTEGER REFERENCES import_runs (id),
	CHECK (submission_id IS NULL OR import_run_id IS NULL)
) STRICT;
