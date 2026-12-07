# 0030: Seeking moves the playhead first; trickplay pictures

**Decision.** On the progress bar, Left and Right (and Rewind and Fast
forward) no longer seek at once. They move the playhead, −10 s and +30 s
a press from where it was taken last, not past the title's ends; the time
under it and "Ends at" follow it, while the bar's fill (with a mark at its
end) stays where the title plays. The seek happens once the viewer stops,
1 s after the last press, or at once with OK; Back leaves the title where
it plays (the next ones hide the controls, then stop it: decision 0026). The controls stay up
while the playhead is being moved. This is the same for every title.

**Trickplay.** An app may give pictures of the title over time
(`PlayRequest::trickplay`, optional like `about` and `chapters`): each has
the time it starts at and an absolute path the shell can read (PNG, JPEG or
WebP, as the About poster), and optionally a rectangle of that file. While
the playhead moves, the picture for its time (the last one that starts at
or before it) shows above it, framed in white, in a 384 × 216 box (its own
shape kept), kept inside the screen's margins; the badges, the title and
the buttons step aside for it. Without pictures the time alone is shown.

- **Sheets of tiles** (Jellyfin's trickplay: 10 × 10 pictures a file) are
  given as one entry per tile, the same path with each tile's rectangle.
  The last file read is kept decoded, so the tiles of a sheet are read
  once; a rectangle past the file's edges stops at them.
- **Read when needed.** A picture is made on a thread when the playhead
  reaches it; only the last one asked for is shown (the viewer may be
  pressing faster than they're made), the one before stays meanwhile. The
  app can write the files after `play`: one missing is skipped.
- Entries without a path or with an empty rectangle are dropped; the rest
  are put in time order.

Code: `src/bin/shell/src/app/trickplay.rs` (tested), the playhead and the
picture in `src/ui/player.slint`.

**Why.** Seeking at every press made the player seek (and the TV's picture
jump, sound restart) for each step of a long jump; moving the playhead and
seeking once is quicker and is what a picture to aim with needs. Paths
rather than URLs keep the shell from fetching anything for an app: the app
already downloads its posters, and the shell never sees its credentials.
