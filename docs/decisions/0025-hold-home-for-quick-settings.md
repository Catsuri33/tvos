# 0025: Holding Home opens Quick settings

**Decision.** Holding Home for half a second opens Quick settings over
whatever is on screen: Home and its tabs, an app, the keyboard screen, the
player. A shorter press goes Home, as before. A dialog open at the time
closes; a tile being moved along Home's row goes back to its place.

**Why.** It is what TV remotes already do (Google TV), and some remotes
have Home but no Menu key. Menu keeps meaning Quick settings everywhere
but the player (where it goes to the player's buttons, decision 0026); a held Home
reaches Quick settings from the player too.

**How a hold is told from a press.** As for OK on an app tile (decision
0023): the shell waits for Home's release. Released within 0.5 s, it goes
Home; still held then, Quick settings open and the release does nothing.
So Home acts on release now, not on press. The evdev reader reports
Home's release (as OK's); the desktop window reports its Home key's and
the `h` shortcut's; headless scripts have `home-tap` and `home-hold`.
Asleep, Home only wakes the box, as any key does.

**HDMI-CEC.** cecd forwards releases too once the TV has sent one
(decision 0058): holding Home on the TV's remote opens Quick settings. A
TV that never reports releases gets each press with its release at once:
Home goes Home and Menu opens Quick settings.
