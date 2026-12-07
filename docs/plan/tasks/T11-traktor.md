# T11: Traktor NML
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet · Read `_FORMAT_COMMON.md`

## Format ID: `traktor`
Locations: `Documents/Native Instruments/Traktor <version>/collection.nml` (pick the newest version folder; detect() lists all). Also standalone exported `.nml` playlists (same schema, one PLAYLISTS node).

## Format notes (verify!)
```xml
<NML VERSION="19|20"><HEAD COMPANY="www.native-instruments.com" PROGRAM="Traktor"/>
<COLLECTION ENTRIES="n">
 <ENTRY MODIFIED_DATE="2026/12/7" MODIFIED_TIME="..." AUDIO_ID="base64..." TITLE="" ARTIST="">
  <LOCATION DIR="/:Music/:Sub/:" FILE="a.mp3" VOLUME="C:" VOLUMEID="..."/>
  <ALBUM TITLE="" TRACK=""/>
  <MODIFICATION_INFO AUTHOR_TYPE="user"/>
  <INFO BITRATE="320000" GENRE="" LABEL="" COMMENT="" COVERARTID="" KEY="Am" PLAYTIME="sec" PLAYTIME_FLOAT="" RANKING="0..255" IMPORT_DATE="2026/12/7" LAST_PLAYED="" PLAYCOUNT="" FLAGS="" FILESIZE="KB" COLOR="1..7" REMIXER="" PRODUCER=""/>
  <TEMPO BPM="128.000000" BPM_QUALITY="100"/>
  <LOUDNESS .../>
  <MUSICAL_KEY VALUE="0..23"/>
  <CUE_V2 NAME="" DISPL_ORDER="0" TYPE="0..5" START="ms float" LEN="ms float" REPEATS="-1" HOTCUE="-1|0..7" COLOR="#RRGGBB"?/>
 </ENTRY>
</COLLECTION>
<PLAYLISTS><NODE TYPE="FOLDER" NAME="$ROOT"><SUBNODES COUNT="n">
  <NODE TYPE="PLAYLIST" NAME="x"><PLAYLIST ENTRIES="n" TYPE="LIST" UUID="..."><ENTRY><PRIMARYKEY TYPE="TRACK" KEY="C:/:Music/:Sub/:a.mp3"/></ENTRY></PLAYLIST></NODE>
</SUBNODES></NODE></PLAYLISTS>
<SETS/><INDEXING/>  <!-- smartlists: NODE TYPE="SMARTLIST" with SEARCH_EXPRESSION; keep native -->
</NML>
```
- CUE_V2 TYPE: 0 cue, 1 fade-in, 2 fade-out, 3 load, 4 grid marker (AutoGrid), 5 loop (LEN = loop length). HOTCUE -1 = not on a hot cue; 0–7 = slots 1–8.
- Beatgrid = TEMPO BPM + CUE_V2 TYPE 4 anchor(s). Several type-4 markers = variable grid (Traktor 3.x+ beatgrid markers).
- Traktor cue colours are fixed per TYPE in older versions; Traktor 4 may store custom colours: determine from fixtures, otherwise `cue_colors: None`.
- MUSICAL_KEY VALUE 0–23 mapping: document from fixtures; the KEY attribute string is display text (Open Key style by default).
- RANKING 0/51/102/153/204/255 → stars. COLOR 1–7 = Traktor track colour palette (red, orange, yellow, green, blue, violet, magenta). Define the palette.
- AUDIO_ID / analysis data: preserve in extras; never invent one (Traktor re-analyses).
- Paths: `truelib_paths::traktor`.
- Write mode Create = full collection.nml; Upsert = edit existing collection (Traktor must be closed: `requires_app_closed: true`).
- Versions: VERSION 19 (Traktor 3) and 20 (Traktor 4): support both, refuse unknown on write.
