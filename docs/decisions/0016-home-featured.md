# 0016: Home shows featured titles full screen

**Decision.** Home is a film or series full screen, with its title (its
logo when it has one, else in text), a line
of details (year, film or series, genres, running time or seasons, age
rating) and a short overview at the lower left, above the apps along the
bottom. Focus starts on the apps, so an app is one press away. The titles
take turns every 10 s, the picture dissolving into the next (0.9 s, none
with Reduce motion); the marks under the overview say which of how many.
They only turn while Home is what's on screen: not under Quick settings, a
dialog, or the screen saver.

**Where they come from.** A folder with `featured.toml` (title, kind,
year, genres, running time or seasons, rating, overview, backdrop file,
optional logo file)
and the backdrops next to it: `$MATTE_FEATURED_DIR`, else
`/usr/share/matte/featured`. For now it is a fixed stand-in of three
titles (`assets/featured`), details from TMDB, overviews written for it.
Its pictures are promotional art and stay out of git; the image takes
whichever are in the tree. An online catalogue will fill a folder of the
same shape later. No folder, or no picture that loads: Home shows its
apps on the plain ground.

**Pictures.** Decoded once at start, off the UI thread (WebP, JPEG, PNG),
scaled to fill the 1920x1080 stage and cropped in the middle, so drawing
one is a copy. The three shades that keep the text readable (from the
left, the bottom and the top, into the ground colour) are laid into the
picture's pixels when it is decoded, not drawn over it on every frame:
the same look, a third of the work per redraw, and the dissolve is
unchanged (shading by a constant colour commutes with the cross-fade).
Each title is handed to Home as soon as it is decoded, so the first one
shows without waiting for the others. A logo (transparent around the title) is trimmed of its
clear margins and scaled down to fit 540x240, from the left where the
text title would start; a text title wraps within the same 540 px, so
every title is about as wide. A picture that would take more than 96 MB to
decode is refused: a logo then gives way to the text title, a backdrop
drops the title from the list. On a 4K screen they are scaled up with the rest of the UI.
