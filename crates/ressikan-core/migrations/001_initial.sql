-- Migration 001: user accounts, API tokens and raw submissions.
--
-- Every time is whole seconds since the Unix epoch, UTC.

-- A user account. In practice there is one owner, but both protocols address
-- a user by name, so every stored fact carries a user id from the start.
CREATE TABLE users (
	id INTEGER PRIMARY KEY,
	-- The name as it was given when the user was created.
	name TEXT NOT NULL,
	-- The name in lower case: user names are compared case-insensitively.
	name_key TEXT NOT NULL UNIQUE,
	created_at INTEGER NOT NULL
) STRICT;

-- An API token: what a client presents to act for a user. There is one token
-- per client, so that a single client can be cut off.
--
-- The token itself is not stored, only its hashes. A token is 122 random
-- bits, so a hash cannot be turned back into the token by guessing.
CREATE TABLE api_tokens (
	id INTEGER PRIMARY KEY,
	user_id INTEGER NOT NULL REFERENCES users (id),
	-- A label chosen by the owner, for example the name of the player.
	client_name TEXT NOT NULL CHECK (client_name <> ''),
	-- SHA-256 of the token, in lower-case hex. A request is authenticated by
	-- hashing the token it presents and looking the hash up here.
	token_sha256 TEXT NOT NULL UNIQUE,
	-- MD5 of the token, in lower-case hex. The Last.fm protocol in its GNU FM
	-- flavour authenticates with `md5(lower(username) + md5(password))`, where
	-- the token plays the password. That cannot be checked against a SHA-256,
	-- and a token is shown only once, so this hash has to be kept from the
	-- moment the token is created.
	token_md5 TEXT NOT NULL,
	-- The first characters of the token, to tell tokens apart in a list.
	token_prefix TEXT NOT NULL,
	created_at INTEGER NOT NULL,
	last_used_at INTEGER,
	-- When the token was revoked. A revoked token is kept: submissions refer
	-- to it.
	revoked_at INTEGER
) STRICT;

-- A request that carried data, with its body exactly as it arrived.
--
-- Listens are derived from these rows. If the rules of that derivation turn
-- out to be wrong, the rows are parsed again, so nothing here is ever
-- rewritten except `parsed_at`.
CREATE TABLE submissions (
	id INTEGER PRIMARY KEY,
	received_at INTEGER NOT NULL,
	user_id INTEGER NOT NULL REFERENCES users (id),
	token_id INTEGER NOT NULL REFERENCES api_tokens (id),
	protocol TEXT NOT NULL CHECK (protocol IN ('listenbrainz', 'audioscrobbler')),
	-- The method of the API: for ListenBrainz it is the path after the version,
	-- for example `submit-listens`.
	method TEXT NOT NULL,
	-- `listen_type` of a ListenBrainz submission, if it could be read.
	listen_type TEXT CHECK (listen_type IN ('single', 'playing_now', 'import')),
	-- The number of listens in the body, if it could be counted.
	item_count INTEGER CHECK (item_count >= 0),
	-- The `Content-Type` and `User-Agent` headers of the request.
	content_type TEXT,
	user_agent TEXT,
	-- The body of the request, byte for byte.
	body BLOB NOT NULL,
	-- `accepted`: the client was answered with a success. `rejected`: the
	-- client was answered with an error, and `error` says with which one.
	status TEXT NOT NULL CHECK (status IN ('accepted', 'rejected')),
	error TEXT,
	-- When the body was parsed into listens; NULL until then.
	parsed_at INTEGER,
	CHECK ((status = 'rejected') = (error IS NOT NULL))
) STRICT;

-- Submissions are counted and looked up by the time of arrival. Without
-- this index both would read the whole table with all the bodies.
CREATE INDEX submissions_received_at ON submissions (received_at);
