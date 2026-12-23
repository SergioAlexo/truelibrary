-- Synthetic rekordbox master.db content (hand-written, NOT from a real library).
-- Column names follow pyrekordbox's documented djmd* tables; only a subset is present, plus
-- a few columns/tables the reader does not know (FileType, UUID, djmdFoo) to check that
-- unknown data is tolerated and kept in extras.
-- Tests build a plain or SQLCipher database from this file (see tests/db_read.rs).

CREATE TABLE djmdProperty(DBID TEXT, DBVersion TEXT);
INSERT INTO djmdProperty VALUES ('db-1', '6.0.0');

CREATE TABLE djmdArtist(ID TEXT PRIMARY KEY, Name TEXT, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdArtist VALUES ('a1', 'The Artist', 0), ('a2', 'Remix Guy', 0), ('a3', 'Composer Ü', 0), ('a4', 'Album Artist', 0);
CREATE TABLE djmdAlbum(ID TEXT PRIMARY KEY, Name TEXT, AlbumArtistID TEXT, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdAlbum VALUES ('al1', 'First Album', 'a4', 0);
CREATE TABLE djmdGenre(ID TEXT PRIMARY KEY, Name TEXT, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdGenre VALUES ('g1', 'House', 0), ('g2', 'Techno', 0);
CREATE TABLE djmdLabel(ID TEXT PRIMARY KEY, Name TEXT, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdLabel VALUES ('l1', 'Some Label', 0);
CREATE TABLE djmdKey(ID TEXT PRIMARY KEY, ScaleName TEXT, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdKey VALUES ('k1', 'Am', 0), ('k2', 'F#', 0);

CREATE TABLE djmdContent(
  ID TEXT PRIMARY KEY, FolderPath TEXT, FileNameL TEXT, Title TEXT,
  ArtistID TEXT, AlbumID TEXT, GenreID TEXT, KeyID TEXT, ColorID INTEGER, LabelID TEXT,
  RemixerID TEXT, ComposerID TEXT, OrgArtistID TEXT,
  BPM INTEGER, Length INTEGER, BitRate INTEGER, SampleRate INTEGER, Rating INTEGER,
  DJPlayCount TEXT, Commnt TEXT, ReleaseYear INTEGER, StockDate TEXT, DateCreated TEXT,
  AnalysisDataPath TEXT, FileSize INTEGER, TrackNo INTEGER, DiscNo INTEGER,
  FileType INTEGER, UUID TEXT, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdContent VALUES
 ('100', 'C:/Music/Alpha.mp3', 'Alpha.mp3', 'Alpha', 'a1', 'al1', 'g1', 'k1', 2, 'l1',
  'a2', 'a3', NULL, 12800, 240, 320, 44100, 4, '7', 'Peak time', 2020, '2022-03-04', '2022-03-01 10:11:12.123 +00:00',
  '/PIONEER/USBANLZ/001/abcd/ANLZ0000.DAT', 9600000, 3, 1, 1, 'uuid-100', 0),
 ('101', 'C:/Müsic/Ünï Beta.flac', 'Ünï Beta.flac', 'Ünï Beta ☃', 'a1', NULL, 'g2', 'k2', 0, NULL,
  NULL, NULL, NULL, 0, 300, 1000, 48000, 0, '0', NULL, 0, NULL, '2023-01-02', NULL, 0, NULL, NULL, 5, 'uuid-101', 0),
 ('102', 'C:/Music/Deleted.mp3', 'Deleted.mp3', 'Deleted', NULL, NULL, NULL, NULL, 0, NULL,
  NULL, NULL, NULL, 12000, 100, 128, 44100, 0, '0', NULL, 0, NULL, NULL, NULL, 0, NULL, NULL, 1, 'uuid-102', 1),
 ('103', '', '', 'Streaming', NULL, NULL, NULL, NULL, 0, NULL,
  NULL, NULL, NULL, 12000, 100, 128, 44100, 0, '0', NULL, 0, NULL, NULL, NULL, 0, NULL, NULL, 0, 'uuid-103', 0);

CREATE TABLE djmdCue(
  ID TEXT PRIMARY KEY, ContentID TEXT, InMsec INTEGER, OutMsec INTEGER, Kind INTEGER, Color INTEGER,
  ColorTableIndex INTEGER, ActiveLoop INTEGER, Comment TEXT, CueMicrosec INTEGER, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdCue VALUES
 ('c1', '100', 1000, -1, 0, 1, 0, 0, 'Intro', 1000250, 0),
 ('c2', '100', 2000, -1, 1, -1, 42, 0, 'Drop', NULL, 0),
 ('c3', '100', 4000, 6000, 6, -1, 9, 0, 'Loop E', NULL, 0),
 ('c4', '100', 8000, 9000, 4, 3, 0, 1, NULL, NULL, 0),
 ('c5', '100', 1500, -1, 99, -1, 0, 0, 'Strange', NULL, 0),
 ('c6', '100', 500, -1, 0, -1, 0, 0, 'Deleted cue', NULL, 1),
 ('c7', '100', 12000, -1, 17, -1, 1, 0, 'Pad P', NULL, 0);

CREATE TABLE djmdPlaylist(
  ID TEXT PRIMARY KEY, Seq INTEGER, Name TEXT, Attribute INTEGER, ParentID TEXT, SmartList TEXT,
  ImagePath TEXT, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdPlaylist VALUES
 ('1', 1, 'Sets', 1, 'root', NULL, NULL, 0),
 ('2', 1, 'Warm-up', 0, '1', NULL, '/img/a.png', 0),
 ('3', 2, 'Top ☆ 40', 0, 'root', NULL, NULL, 0),
 ('4', 3, 'House', 4, 'root',
  '<NODE Id="4" LogicalOperator="1" AutomaticUpdate="0"><CONDITION PropertyName="genre" Operator="1" ValueUnit="" ValueLeft="House" ValueRight=""/></NODE>', NULL, 0),
 ('5', 4, 'Tagged', 4, 'root',
  '<NODE Id="5" LogicalOperator="1" AutomaticUpdate="0"><CONDITION PropertyName="myTag" Operator="8" ValueUnit="" ValueLeft="-1498211681" ValueRight=""/></NODE>', NULL, 0),
 ('6', 5, 'Gone', 0, 'root', NULL, NULL, 1),
 ('7', 6, 'Empty', 0, 'root', NULL, NULL, 0);
CREATE TABLE djmdSongPlaylist(
  ID TEXT PRIMARY KEY, PlaylistID TEXT, ContentID TEXT, TrackNo INTEGER, rb_local_deleted INTEGER DEFAULT 0);
INSERT INTO djmdSongPlaylist VALUES
 ('s1', '2', '101', 2, 0), ('s2', '2', '100', 1, 0), ('s3', '2', '100', 3, 0),
 ('s4', '3', '102', 1, 0), ('s5', '3', '101', 2, 0), ('s6', '2', '100', 4, 1);

CREATE TABLE djmdFoo(ID TEXT, Payload TEXT);
INSERT INTO djmdFoo VALUES ('1', 'unknown table, ignored');
