# Engine DJ

Format `engine` (the `Engine Library` folder with `Database2/m.db`, on the desktop or on a
USB stick/SD card). Read: yes. Write: create, upsert, replace. Status: **experimental**
write, unverified with a real app.

Close Engine DJ before writing. `create` refuses to replace an existing library.

```text
truelib convert --from rekordbox-xml=rekordbox.xml --to engine=E:\ --map-path "C:\Music=E:\Music" --dry-run
```

## Known limits

- The database schema and the binary blobs (beat data, quick cues, loops) were built from
  public descriptions. A newly created `m.db` may be rejected by Engine DJ or by a player.
- Stores 8 hot cues, no memory cues, no track colours, no play counts; dropped on write.
- Cue names are cut to 63 characters.
- Performance data in the old `p.db` (Engine Prime 1.x) is not read.
