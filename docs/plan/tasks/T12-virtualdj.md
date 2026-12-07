# T12: VirtualDJ
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet · Read `_FORMAT_COMMON.md`

## Format ID: `virtualdj`
Locations: `Documents/VirtualDJ/database.xml` (Windows & mac home folder); playlists in `Documents/VirtualDJ/Folders/**/*.vdjfolder` (folders = directories). External drives have their own `<drive>/VirtualDJ/database.xml` holding tracks on that drive: detect() lists those too; reading a home library should optionally merge drive databases (`ReadOptions`/extras flag).

## Format notes (verify!)
```xml
<VirtualDJ_Database Version="8.x">
 <Song FilePath="C:\Music\a.mp3" FileSize="123">
  <Tags Author="" Title="" Genre="" Album="" Composer="" Remix="" Year="" Label="" TrackNumber="" Grouping="" Stars="0..5" Flag="" User1="" User2=""/>
  <Infos SongLength="sec" FirstSeen="unix" FirstPlay="" LastPlay="" PlayCount="" Bitrate="" Cover="" Color="0xAARRGGBB?"/>
  <Comment>text</Comment>
  <Scan Version="801" Bpm="0.468750" AltBpm="" Volume="" Key="Am" Flag=""/>   <!-- Bpm is SECONDS PER BEAT (0.46875 = 128 BPM) -->
  <Poi Pos="1.000" Type="beatgrid" Bpm?="" />          <!-- grid anchor; may repeat for variable tempo -->
  <Poi Name="" Pos="1.000" Num="1" Type="cue" Color=""/>  <!-- hot cue Num 1..N (VDJ supports many) -->
  <Poi Pos="" Type="automix" Point="realStart|realEnd|cutStart|cutEnd|fadeStart|fadeEnd|tempoStart|tempoEnd"/>
  <Poi Pos="" Size="beats or sec" Type="loop" Num="" Name=""/>  <!-- saved loops -->
  <Poi Type="remix" .../>  <Poi Type="action" .../>  <!-- preserve -->
 </Song>
</VirtualDJ_Database>
```
`.vdjfolder`:
```xml
<VirtualFolder noDuplicates="no"><song path="C:\Music\a.mp3" size="" songlength="" bpm="" key="" artist="" title="" idx="0"/></VirtualFolder>
```
Filter folders (`*.vdjfilter`) = smart playlists (native expression text, keep in `SmartRules.native`).

- Confirm units of `Scan Bpm`, loop `Size`, and Poi `Num` base (0 or 1) from fixtures and document.
- Cue Num → slot: map so VDJ cue 1 = slot 0 (A). VDJ supports many cues; set `hot_cues` to the real limit you find documented (likely 128) but note most controllers show 8.
- Automix points → `CueKind::Intro/Outro` where they map cleanly (fadeStart/fadeEnd etc.), else extras.
- Stars 0–5 direct. Track colour from Infos/Tags color attribute: verify.
- Paths are stored as-is (OS native). Use `truelib_paths::virtualdj`.
- Upsert: edit the DOM in place (VirtualDJ must be closed; it rewrites database.xml on exit).
