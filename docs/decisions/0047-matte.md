# 0047: The system is called Matte

**Decision.** The system is called **Matte**, with its own identity: the
cascade glyph, the drawn wordmark, the Graphite, Chalk and Sky palette
and a voice ([docs/brand.md](../brand.md)). Everything a person reads says
Matte: the screens, the messages, the docs, the name other devices see
(Bluetooth, HDMI-CEC, the hostname). The names only code reads stay as
they were.

**Why.** "TV OS" described a category, not a product: it can't be told
apart from the others, can't be searched for and ties the system to one
kind of screen. Matte is one short word, said the same in English and
French, and its idea (a finish that doesn't shine back at you) is the
system's own: quiet, plain, there when asked.

## What changed

- Every "TV OS" in text: UI strings, errors, Settings' version row, the
  official repository's name (`tvos-repo.toml`), docs, comments.
- The name the box gives itself: hostname `matte`, Bluetooth `Matte`, the
  CEC OSD name `Matte` (five bytes, as "TV OS" was).
- The boot splash and Home's top bar draw the glyph and the wordmark
  (`Glyph`, `Wordmark`, `Lockup`, generated into `brand.slint` by `tools/brand.py`).
- The design tokens (`theme.slint`, design system 0.2): warm Graphite and
  Chalk neutrals in place of the blue-greys. The blue accent stays, named
  Sky, and is the colour of the glyph's back panel. Focus stays pure white.

## What didn't, on purpose

- Crate and binary names (`tvos-*`), the `@tvos` Slint library, the
  `org.tvos.*` varlink interfaces, the `vnd.tvos.*` media types, the
  `TVOS_*` environment variables and the `/etc/tvos`, `/run/tvos` and data
  paths. Apps built today import and talk to these: renaming them breaks
  every app and every box already installed, for a name nobody sees.
  When a breaking change of the app API comes anyway, it can take them
  along.
- netd's VPN files keep their `# TV OS name:` line: boxes have files with
  it on disk.
- The GitHub repository and the release file names.
