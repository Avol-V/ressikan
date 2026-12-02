# Ressikan

A small self-hosted scrobble server that keeps exactly what your players send.

Ressikan is a personal replacement for Last.fm: it receives listens and loved tracks from your players and scrobblers, stores them in a single SQLite file, and shows what is playing now, your recent tracks and your statistics on simple web pages. It is written in Rust and meant to run on something as small as a Raspberry Pi.

> **Status:** early. The server receives listens through the ListenBrainz API, keeps them
> exactly as they arrive and derives artists, albums and tracks from them; it can import the
> history and the loved tracks of a Last.fm account. Its only page is still a placeholder,
> and there are no statistics yet.

## Goals

- **Nothing is lost or rewritten.** A listen is stored with the artist, title, album and IDs exactly as the client sent them. Everything else (artists, albums, tracks, statistics) is derived from that and can be rebuilt.
- **Tracks work the way they do on Last.fm.** A track is an artist and a title, whatever album it is on. Different recordings are not merged because their names look alike, and names are not "cleaned up" behind your back. Merging is something you do yourself, and can undo.
- **Loved tracks are first-class.** You can love a track from any client, by name or by MusicBrainz ID, and the love is never silently dropped, even if the track has not been played yet.
- **Two protocols.** A ListenBrainz-compatible API and a Last.fm-compatible API (the GNU FM / Libre.fm flavour), so that existing scrobblers work without changes.
- **Honest answers.** The server does not reply "ok" to something it did not store.
- **Lightweight.** One binary, one database file, server-rendered pages with plain HTML, CSS and a little JavaScript.

How it decides what a track is, and what it never decides on its own, is described in [What Ressikan stores, and what it calls a track](docs/identity-model.md).

## Planned features

- Listens, "now playing" and loved tracks through both APIs.
- Import of a Last.fm history and loved tracks, and of ListenBrainz exports.
- A home page with the current track and recent tracks, updated live.
- Top artists, albums and tracks by period; pages for an artist, an album and a track.
- Cover art and metadata from MusicBrainz and other open sources.
- Export of everything in open formats.

## Why "Ressikan"?

In the Star Trek: The Next Generation episode "The Inner Light", Captain Picard lives a whole lifetime among a people long gone. What remains of that life is a Ressikan flute and a melody he keeps playing. Ressikan keeps your listening history the same way: all of it, with you.

It is also a nod to [MusicBrainz Picard](https://picard.musicbrainz.org/), named after the same captain.

## License

[MIT](LICENSE)
