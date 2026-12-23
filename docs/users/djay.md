# djay Pro

Format `djay`. Read: no (an experimental reader exists only behind the `djay-experimental`
build feature). Write: create, **via rekordbox XML import**. Status: **experimental**,
unverified with a real app.

TrueLibrary writes a rekordbox-style XML file that djay Pro imports; it does not edit djay's
own database. Whether djay imports memory cues, colours or ratings is unknown. The conversion
drops memory cues, Load/Fade cues, cue colours, the beat grid (BPM kept), track colours,
ratings and play counts (see [CAPABILITIES](../CAPABILITIES.md)).

```text
truelib convert --from traktor --to djay=djay-import.xml --dry-run
```
