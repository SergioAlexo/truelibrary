-- Add-on for master.sql: rekordbox's sync bookkeeping columns and the USN counter, so that
-- the writer's bookkeeping can be tested. Apply AFTER master.sql (synthetic, hand-written).
-- Column names follow pyrekordbox's documented tables.

ALTER TABLE djmdContent ADD COLUMN rb_data_status INTEGER;
ALTER TABLE djmdContent ADD COLUMN rb_local_data_status INTEGER;
ALTER TABLE djmdContent ADD COLUMN rb_local_synced INTEGER;
ALTER TABLE djmdContent ADD COLUMN usn INTEGER;
ALTER TABLE djmdContent ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdContent ADD COLUMN created_at TEXT;
ALTER TABLE djmdContent ADD COLUMN updated_at TEXT;

ALTER TABLE djmdCue ADD COLUMN ContentUUID TEXT;
ALTER TABLE djmdCue ADD COLUMN UUID TEXT;
ALTER TABLE djmdCue ADD COLUMN rb_data_status INTEGER;
ALTER TABLE djmdCue ADD COLUMN rb_local_data_status INTEGER;
ALTER TABLE djmdCue ADD COLUMN rb_local_synced INTEGER;
ALTER TABLE djmdCue ADD COLUMN usn INTEGER;
ALTER TABLE djmdCue ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdCue ADD COLUMN created_at TEXT;
ALTER TABLE djmdCue ADD COLUMN updated_at TEXT;

ALTER TABLE djmdPlaylist ADD COLUMN UUID TEXT;
ALTER TABLE djmdPlaylist ADD COLUMN rb_data_status INTEGER;
ALTER TABLE djmdPlaylist ADD COLUMN rb_local_data_status INTEGER;
ALTER TABLE djmdPlaylist ADD COLUMN rb_local_synced INTEGER;
ALTER TABLE djmdPlaylist ADD COLUMN usn INTEGER;
ALTER TABLE djmdPlaylist ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdPlaylist ADD COLUMN created_at TEXT;
ALTER TABLE djmdPlaylist ADD COLUMN updated_at TEXT;

ALTER TABLE djmdSongPlaylist ADD COLUMN UUID TEXT;
ALTER TABLE djmdSongPlaylist ADD COLUMN rb_data_status INTEGER;
ALTER TABLE djmdSongPlaylist ADD COLUMN rb_local_data_status INTEGER;
ALTER TABLE djmdSongPlaylist ADD COLUMN rb_local_synced INTEGER;
ALTER TABLE djmdSongPlaylist ADD COLUMN usn INTEGER;
ALTER TABLE djmdSongPlaylist ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdSongPlaylist ADD COLUMN created_at TEXT;
ALTER TABLE djmdSongPlaylist ADD COLUMN updated_at TEXT;

ALTER TABLE djmdArtist ADD COLUMN UUID TEXT;
ALTER TABLE djmdArtist ADD COLUMN usn INTEGER;
ALTER TABLE djmdArtist ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdArtist ADD COLUMN created_at TEXT;
ALTER TABLE djmdArtist ADD COLUMN updated_at TEXT;
ALTER TABLE djmdAlbum ADD COLUMN UUID TEXT;
ALTER TABLE djmdAlbum ADD COLUMN usn INTEGER;
ALTER TABLE djmdAlbum ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdAlbum ADD COLUMN created_at TEXT;
ALTER TABLE djmdAlbum ADD COLUMN updated_at TEXT;
ALTER TABLE djmdGenre ADD COLUMN UUID TEXT;
ALTER TABLE djmdGenre ADD COLUMN usn INTEGER;
ALTER TABLE djmdGenre ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdGenre ADD COLUMN created_at TEXT;
ALTER TABLE djmdGenre ADD COLUMN updated_at TEXT;
ALTER TABLE djmdLabel ADD COLUMN UUID TEXT;
ALTER TABLE djmdLabel ADD COLUMN usn INTEGER;
ALTER TABLE djmdLabel ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdLabel ADD COLUMN created_at TEXT;
ALTER TABLE djmdLabel ADD COLUMN updated_at TEXT;
ALTER TABLE djmdKey ADD COLUMN UUID TEXT;
ALTER TABLE djmdKey ADD COLUMN Seq INTEGER;
ALTER TABLE djmdKey ADD COLUMN usn INTEGER;
ALTER TABLE djmdKey ADD COLUMN rb_local_usn INTEGER;
ALTER TABLE djmdKey ADD COLUMN created_at TEXT;
ALTER TABLE djmdKey ADD COLUMN updated_at TEXT;

CREATE TABLE agentRegistry(registry_id TEXT PRIMARY KEY, id_1 TEXT, int_1 INTEGER, str_1 TEXT, updated_at TEXT);
INSERT INTO agentRegistry VALUES ('localUpdateCount', NULL, 100, NULL, NULL), ('other', NULL, 7, NULL, NULL);
