# Testing

## Headless

Any app runs without the shell:

```sh
hello --headless --script "down down ok shot:list.png back" [--data DIR] [--id ID]
```

Time is simulated: animations settle the same way on every run. The steps:

| Step | |
|---|---|
| `up`, `ok`, `back`, ... | An action (`Action`'s names: `play-pause`, `fast-forward`, ...). |
| `wait:<ms>` | Let time pass. |
| `shot:<file.png>` | Write the screen (1920x1080) once animations end. |
| `open:<uri>` | `Event::Open(Some(uri))` (as the first step: instead of `Open(None)`). |
| `event:<file.json>` | Any event, as the shell would send it (`matte_ipc::app::AppEvent` in JSON), e.g. `{"type":"system","news":"display","display":null}`. |

What the app asks (play, publish, notify...) is written to the log
instead. `matte_app::headless()` says the app runs this way: do at once
what would otherwise go to a thread, so pictures don't depend on timing.

An app can add steps of its own for made-up data with
`app.on_script_step(|step| ...)`: Settings has `tv`, `net-demo`,
`audio-demo`, `bt-demo`, `input-demo`, `wifi-demo`, `apps-demo`; Files has
`volume:LABEL=/dir`; the App Store has `index:<file>`,
`installed:<id>@<version>`, `release:<id>@<version>`, `busy:<id>@<percent>`
and `typed:<text>` (run headless, it never uses the network); Jellyfin, in its own
repository, has `server-demo`, `code-demo`, `library-demo`, `search-demo`
and `page-demo`, a made-up server (run headless, it never makes a request).

`src/apps/*/tests/render.rs` run the system's apps this way and check
pixels the design system pins down.

## With the shell

`just run-desktop` runs everything on a PC, the shell in a window;
`MATTE_APPS_DIRS` says where the apps are. The shell's headless backend
starts real apps too (waiting in real time while one runs):

```sh
MATTE_APPS_DIRS=$PWD/src/apps matte-shell --backend headless --script "boot ok wait:1500 shot:files.png"
```
