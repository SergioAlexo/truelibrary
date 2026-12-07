# T10: rekordbox XML
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet · Read `_FORMAT_COMMON.md`

**Files you own:** `src/xml/**` and `src/common.rs` of `truelib-fmt-rekordbox` (do not touch `src/db`, `src/usb`, `src/lib.rs` wiring beyond your module).

## Format ID: `rekordbox-xml`
Default location: none (user-chosen export path); also the "Imported Library" XML path in rekordbox preferences (Advanced → Database → rekordbox xml). detect() returns `%USERPROFILE%\Documents\rekordbox\rekordbox.xml` / `~/Documents/rekordbox/rekordbox.xml` if present.

## Format notes (verify!)
```xml
<DJ_PLAYLISTS Version="1.0.0">
  <PRODUCT Name="rekordbox" Version="7.x" Company="AlphaTheta"/>
  <COLLECTION Entries="N">
    <TRACK TrackID="1" Name="" Artist="" Composer="" Album="" Grouping="" Genre="" Kind="MP3 File"
           Size="" TotalTime="sec" DiscNumber="" TrackNumber="" Year="" AverageBpm="128.00"
           DateAdded="yyyy-mm-dd" BitRate="" SampleRate="" Comments="" PlayCount="" Rating="0|51|102|153|204|255"
           Location="file://localhost/C:/..." Remixer="" Tonality="Am" Label="" Mix="" Colour="0xFF0000">
      <TEMPO Inizio="0.025" Bpm="128.00" Metro="4/4" Battito="1"/>   <!-- seconds; one per beat or per tempo change -->
      <POSITION_MARK Name="" Type="0" Start="1.000" Num="0" Red="" Green="" Blue=""/> <!-- Type 0 cue, 1 fade-in, 2 fade-out, 3 load, 4 loop (End="") ; Num -1 = memory, 0..7 = hot A..H -->
    </TRACK>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT" Count="n">            <!-- Type 0 folder -->
      <NODE Name="x" Type="1" KeyType="0" Entries="n"><TRACK Key="1"/></NODE>  <!-- Type 1 playlist; KeyType 0 = TrackID, 1 = Location -->
    </NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>
```
- `TEMPO` elements: rekordbox exports one per tempo change or per beat depending on version; `Battito` = beat number in bar (1–4). Map to `BeatGrid` markers; collapse with `BeatGrid::from_beats`.
- Rating maps 0/51/102/153/204/255 → 0–5.
- Hot cue colours: write RGB attributes; rekordbox snaps to its hot-cue palette on import. Put the 16 rekordbox hot-cue palette colours and 8 track colours in this crate as consts (from docs/fixtures) and declare `ColorSupport::Palette`.
- Hot cues: up to 8 (A–H) in XML; memory cues unlimited; hot loops = POSITION_MARK Type 4 with Num ≥ 0.
- Smart playlists are not in XML: `smart_playlists: false`.
- Streaming tracks have non-file Locations: preserve in extras, skip with loss.
- Write with `quick-xml`, attribute order stable, XML-escape properly, `Version="1.0.0"`, `PRODUCT Name="TrueLibrary"`.

## Upsert
Read existing XML DOM, update/add TRACK elements by Location match, keep unknown attributes and nodes, replace NODEs per pipeline semantics.
