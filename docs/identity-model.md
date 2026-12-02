# What Ressikan stores, and what it calls a track

This page explains how Ressikan keeps what your players send, how it decides that two listens are listens of the same track, and what it will never decide on its own.

## In short

- A listen is stored with the artist, title, album and IDs exactly as the player sent them. They are never rewritten.
- Artists, albums and tracks (the *catalog*) are worked out from the listens. The catalog holds nothing of its own and can be built again at any time.
- A track is an artist and a title. The album is not a part of it, so a track is the same track on every album, and a love shows on all of them.
- Two names are the same name if they differ only in letter case, in the Unicode form of their letters or in the amount of whitespace. Nothing else is ignored.
- MusicBrainz IDs are kept and linked to tracks, but they never create or merge tracks.
- Nothing is merged by guessing.

## Three layers

Ressikan keeps its data in three layers, each worked out from the one before:

1. **Submissions.** Every request that carried data, with its body byte for byte, whether it was accepted or refused.
2. **Listens and loves.** What the requests say: who listened to what and when, with the names and IDs as they were sent.
3. **The catalog.** Artists, albums and tracks, with the spelling to show for each.

The first two layers are the record. The third is a view of it. If a rule of the catalog turns out to be wrong, the rule is changed and the catalog is built again; the listens stay as they are.

A request is stored in one step: its body and the listens it carries are written together, and the player gets its answer only after that. Ressikan does not answer "ok" for something it did not store.

## When two names are the same name

To compare names, Ressikan computes a *key* of each name:

1. the name is brought to one Unicode form (NFC), so `é` typed as one character and `e` followed by a combining accent are the same letter;
2. it is lower-cased, by the Unicode rules and not only for A–Z;
3. whitespace at the beginning and at the end is dropped, and every run of whitespace inside becomes one space.

Two names with the same key are the same name:

| These are one name | Why |
|---|---|
| `The Paper Lanterns`, `the paper lanterns`, `THE PAPER LANTERNS` | letter case |
| `НОЧЬ` and `ночь` | letter case, in any alphabet |
| `Café` as 4 characters and as 5 (with a combining accent) | Unicode form |
| `Night  Ferry` and `Night Ferry` | whitespace |

Nothing else is folded. Each of these pairs is two different names:

| These are two names | What is *not* ignored |
|---|---|
| `Night Ferry` and `Night Ferry (feat. Mira K.)` | a guest in the title |
| `The Paper Lanterns` and `The Paper Lanterns feat. Mira K.` | a guest in the artist |
| `Cafe` and `Café` | diacritics |
| `The Paper Lanterns` and `Paper Lanterns` | an article |
| `Low Tide` and `Low Tide (Remastered 2011)` | a remark in brackets |
| `Rock & Roll` and `Rock and Roll` | punctuation and spelling |

This is on purpose. A server that strips `(feat. …)` or folds accents will sooner or later merge two different recordings, and after that there is no way to tell them apart. Ressikan keeps apart what might be different and leaves merging to you.

## Tracks, artists and albums

- **An artist** is one key of a name. `A feat. B` is an artist of its own, apart from `A`.
- **A track** is an artist and the key of a title. Whatever album a listen names, it is a listen of the same track.
- **An album** is an artist and the key of a title. The artist is the *album artist* if the listen names one, and the artist of the track otherwise. So a compilation whose listens carry an album artist (`Various Artists`) is one album, and a compilation without one is one album per artist.

Where the album artist comes from: a ListenBrainz client has no standard field for it and may send it as `additional_info.release_artist_name`.

## The spelling that is shown

A listen always shows the names it was sent with. The catalog needs one spelling per artist, album and track, and takes the most frequent one among the listens; of two equally frequent ones it takes the one that was played later.

So one scrobble with sloppy tags does not rename an artist, and after you fix your tags the new spelling takes over once it has been played more often than the old one.

## The same listen twice

A listen is the same listen as a stored one when the user, the second it started at and the track are the same. Players repeat a listen when they are not sure it arrived; Ressikan answers "ok" again and adds nothing. The stored listen stays as it first arrived.

Two *different* tracks in the same second are two listens, and both are kept.

## MusicBrainz IDs

A listen keeps the recording, release and artist IDs it was sent with, as they were sent.

A recording ID is also linked to the track of the listen, together with who said so (a player, or an import from Last.fm) and how many listens carried it. The link is a note, not an identity:

- a track may have several recording IDs, for example a studio and a live recording under one title;
- one recording ID may stand under several tracks, for example under two spellings of a title. They stay two tracks.

IDs from Last.fm are marked as such. Last.fm returns different IDs for the same scrobble from one request to another, so they are a hint and nothing more.

## Loved tracks

A love belongs to a track, so to an artist and a title, and is kept with the names it was given with and the time it was given at. A loved track that was never played is in the catalog too, spelled as it was loved until it is played.

Every love that is given is also written to a journal that is only ever added to.

At present loves come from an import of a Last.fm account; loving a track through the APIs is not implemented yet.

## Track IDs for ListenBrainz clients

Every track has an MSID: a UUID (version 5) computed from the key of its artist and the key of its title. It depends on nothing but the names, so it does not change when the catalog is built again.

## Building the catalog again

```
ressikan catalog rebuild
```

empties the artists, albums and tracks and builds them from the listens and the loves. The listens and the loves are not changed. A row keeps its ID if its key is still there, so without a change of the rules nothing changes at all, and the command says so:

```
Artists: 240 before, 240 after (0 added, 0 removed, 0 changed).
…
The catalog was already what the listens and the loved tracks give.
```

## Coming from Last.fm

```
ressikan import lastfm-dump <DIRECTORY>
ressikan check lastfm-dump <DIRECTORY>
```

The first command imports a raw dump of a Last.fm account: the answers of `user.getRecentTracks` and `user.getLovedTracks` saved page by page as `recent-tracks/page-00001.json`, `loved-tracks/page-00001.json` and so on. The history becomes listens, the loved tracks become loves. A dump with missing pages imports nothing, and importing the same dump again adds nothing.

The second command compares the result with the tops of the same dump (`top-tracks`, `top-artists`, `top-albums`), which are how Last.fm itself counts your plays, and lists every difference.

Ressikan follows Last.fm in what a track is, and differs from it in a few places that are worth knowing:

- **Unicode forms and whitespace.** Last.fm compares names without regard to letter case, but treats `Café` in its two Unicode forms, or a name with one and with two spaces, as different artists. Ressikan treats them as one.
- **Corrections.** Last.fm replaces some artist names with what it considers correct, and does so differently in different places: the history may show the corrected name where the tops show the one your player sent, and its top of artists counts some artists under the name of another. Ressikan never replaces a name. An import takes the names as the history gives them, so for a few tracks it gets the corrected artist; the name your player really sent cannot be told from the history.
- **Album artists.** Last.fm puts an album under its album artist when the scrobble named one. Its history does not return that artist, so the albums of an imported history all belong to the artists of their tracks.
