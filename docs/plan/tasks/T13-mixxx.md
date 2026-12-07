# T13: Mixxx
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet · Read `_FORMAT_COMMON.md`

## Format ID: `mixxx`
Locations: Windows `%LOCALAPPDATA%\Mixxx\mixxxdb.sqlite`, macOS `~/Library/Containers/org.mixxx.mixxx/Data/Library/Application Support/Mixxx/mixxxdb.sqlite` (sandboxed) or `~/Library/Application Support/Mixxx/`, Linux `~/.mixxx/mixxxdb.sqlite`.

## Clean-room note
Mixxx is GPL. Learn the schema by opening a real/synthetic `mixxxdb.sqlite` (`.schema`) and from Mixxx's public wiki/manual. Do not copy C++ code. The `.proto` files for beats/keys describe a data format; re-write your own minimal decoder by hand (prost codegen from a GPL .proto is a grey area: write the message structs by hand from the wire format you observe).

## Format notes (verify against `.schema`!)
- `library`: id, artist, title, album, album_artist, year, genre, composer, grouping, comment, tracknumber, location (FK → track_locations.id), duration (s), bitrate, samplerate, channels, bpm, key (text), key_id, beats (BLOB), beats_version ("BeatGrid-2.0" | "BeatMap-1.0"), beats_sub_version, keys (BLOB), keys_version, rating (0–5), timesplayed, last_played_at, datetime_added, color (int RGB or NULL), mixxx_deleted, replaygain.
- `track_locations`: id, location (absolute, `/` separators), filename, directory, filesize, fs_deleted, needs_verification.
- `cues`: id, track_id, type, position, length, hotcue (−1 or 0-based slot), label, color (int RGB), source. **Positions are in samples counting both channels** (i.e. frames × 2) on the decoded timeline: verify and convert with sample rate.
  `type` enum (verify): 0 invalid, 1 hotcue, 2 main cue, 3 beat, 4 loop, 5 jump, 6 intro, 7 outro, 8 N60dB.
- Beats BLOB: protobuf. BeatGrid-2.0 = first beat frame + BPM; BeatMap-1.0 = list of beat frames. Map to BeatGrid (constant vs variable).
- `Playlists` (id, name, position, hidden: 0 normal, 1 auto-DJ, 2 set-log, locked), `PlaylistTracks` (playlist_id, track_id, position). `crates`/`crate_tracks` (unordered). Mixxx has no folders: import folder structure as `Folder / Playlist` names (caps `folders: false`) and crates as playlists with an extras flag.
- Hot cues: Mixxx supports 36 hot cues (verify). Colours RGB. Rating 0–5.

## Writing
Upsert only into an existing Mixxx DB of a supported schema version (`settings` table `mixxx.db.version`); Create = copy an embedded empty DB of the newest known schema, made from a fixture. Insert track_locations + library rows, write cues, beats blob, playlists in one transaction.
