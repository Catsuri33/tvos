# 0047: One search for the whole box

**Decision.** The search is a screen of the shell. It opens with the
remote's Search key, from anywhere but the system keyboard, with S on a
keyboard, or with the magnifier in Home's top bar. The keys are on the left
and what is found on the right, a row for each place it comes from, changing
as the viewer types. OK on a title opens its link with the app that handles
it, as a card on Home does. Back from there comes back to the results.

**Why the shell, and not an app.** The shell already has what the search
needs: the keyboard, what apps publish, the runs without a screen (decision
0034) and the player to pause. An app gets actions, never key presses
(decision 0022): it couldn't show results while the viewer types.

## Where titles come from

| Source | How |
|---|---|
| Apps | By name, from the shell's registry |
| Home's cards | What apps published (`/data/content`) |
| Live TV | Channels, and programmes on now or in the next 24 hours, read once on a thread when the search opens |
| Settings | Its pages, by their name and by what they hold ("Bluetooth") |
| Apps that answer the search | Asked with `Search` ([docs/apps/search.md](../apps/search.md)): Files looks through the drives; any app can, with `provides = ["search"]` |

What the shell has shows at once. Apps are asked once no key came for
300 ms, four at a time, and have 5 s (`policy/search.toml`). An app that
doesn't run is started without a screen, as a channel provider is, and kept
while the search is on screen. It is stopped when the viewer leaves. A
letter more drops the old question: late answers to it are ignored.

Questions to apps, for live TV and for the search, are one piece of code
(`app/providers.rs`).

## What answers, and in which order

- Accents, capitals and punctuation don't count ("ete" finds "L'Été"). The
  comparison is `tvos_app::search`, which apps can use too.
- The title itself comes first, then titles starting with the query, then
  those with a word starting with it, then those with each of its words, then
  those with it inside a word (from 3 characters).
- A title an app found by something else (an original title, an actor) goes
  last in its row.
- "Best matches", the first row, takes the best 8 from all the others. It is
  there only when there are several to choose from.
- **Nothing moves under the viewer.** Answers that come later go after what a
  row has. The focus stays on its title if a row comes above it, and Best
  matches isn't chosen again while the focus is among the results.
- A programme that hasn't started can't be opened: OK says when it starts.

## Over a film

The film pauses. Back goes to it and plays on, unless the viewer had paused
it. Opening a title stops it, and its app hears where. A title still opening
waits, paused. A live channel pauses if the box keeps it (decision 0034);
otherwise it plays on.

## Privacy

What is typed isn't logged, even on development builds, nor kept: there is no
history. It goes to the apps that answer the search, and an app may send it
to its server. Settings > Apps > the app > Show in search takes an app out: it
isn't asked, and its titles on Home aren't found.

## Compatibility

Systems before this one refuse an app whose manifest `provides` something
they don't know. So an app released with `"search"` doesn't load on them.
From now on, an unknown value is logged and left out.

## Not done

Voice. Searching the App Store's catalogue. The same film from two apps
shown as one. A history of searches. A title's page before it opens.
