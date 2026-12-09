# Restructuring Matte

A review of the whole tree (about 100,000 lines: 43 crates, the Slint UI,
the Buildroot external tree) for what to refactor, and how the project
would be laid out if it were started again today with the features it
has. Written on branch `refactor/restructure`. The first part lists what
that branch changed. The rest is a proposal: nothing in it is done yet.

The constraint throughout is the external app API: the `matte-app`,
`matte-app-build`, `matte-sdk` and `matte-api` crates, the wire protocols
under them (`matte_ipc::app`, `api/*.varlink`), `app.toml`, the OCI
manifest and `matte-repo.toml`. Apps such as Jellyfin build against these
from another repository, by git.

## Done on this branch

Every change keeps behaviour and public paths as they were. Each commit
builds with no warnings, and `cargo test --workspace` passes.

| Commit | What |
|---|---|
| `build: share third-party dependency versions` | `slint`, `slint-build`, `png`, `image`, `fontique`, `drm`, `zbus`, `sha2`, `p256`, `flate2`, `tar`, `cc` are declared once in `[workspace.dependencies]`. The exact Slint pin used to be repeated in 9 manifests. |
| `refactor(app): share update_model` | The `VecModel` diffing helper was copied into the shell and all 6 system apps. It is now `matte_app::update_model` (new public API, documented in `docs/apps/ui-and-input.md`). |
| `refactor(ipc): one protocol module per service` | `proto.rs` (1,585 lines) is now `proto/{input,player,net,bluetooth,init,audio,devd,cec}.rs`, all re-exported. The network link types had been sitting under the Bluetooth header; they are in `net.rs` now. |
| `refactor(ipc): split the app protocol` | `app.rs` is now `app/{request,content,live,event,system}.rs`, re-exported under the same `matte_ipc::app::*` paths. |
| `refactor(playback): split the engine` | `engine.rs` (3,617 lines) is now `engine.rs` (shared state), `decode.rs`, `sound.rs`, `session.rs` and `tests.rs`. |
| `refactor(shell): split navigation by screen` | `nav.rs` is now `nav/{mod,home,overlays,player,tests}.rs`. The shell's private copy of `step` is replaced by `matte_app::step`. |
| `refactor(shell): the display host…` | `Host`, `DisplayState` and `NoHost` move to `app/host.rs`. The player's sync methods move out of `app/mod.rs` into `app/player.rs`. |
| `refactor(btd)`, `refactor(netd)`, `refactor(init)` | The daemons' large `main.rs` files are split along their existing sections. btd: agent, commands, auto, profiles, testbed. netd: ctl, lease, manage. init: config, mounts, logs, services, shutdown, control. |
| `refactor(settings): one rows module per page` | `rows.rs` (2,056 lines) is now `rows/{mod,devices,network,display,sound,system}.rs`. |
| `refactor(policy): one module per policy file` | `matte-policy` gets a module per TOML file, all re-exported. |

How the API was checked: rustdoc JSON (nightly) was generated for
`matte-app`, `matte-sdk`, `matte-api`, `matte-ipc`, `matte-app-manifest`,
`matte-storage`, `matte-policy` and `matte-playback`, on `main` and on this
branch. A script walked every public path (re-exports included),
recording field and variant names, inherent methods and function
signatures. The two sets are identical, except for the added
`matte_app::update_model`. `examples/hello` and `examples/hello-sandboxed`,
which build outside the workspace, still compile.

Not checked: a QEMU boot. The changes move code between files and don't
change logic, but `just image qemu` followed by `tools/qemu-smoke.py`
should still be run before merging.

## Refactors worth doing next

These are listed by value for the effort. None of them breaks the app API.

1. **Separate the app protocol from the daemons' protocol.** `matte-app`
   depends on `matte-ipc`, so every third-party app compiles every
   daemon's message types (player, net, Bluetooth, CEC…). Moving
   `matte_ipc::app` and `Action` into a crate of their own
   (`matte-app-proto`) would fix that, and `matte-ipc` would re-export it so
   that `matte_ipc::app::*` keeps working. It also makes the boundary
   visible: changing that crate means changing the app API.
2. **A shared state cell for the system apps.** Each of the 6 apps
   repeats the same 20 lines: a `thread_local!` holding its state, then
   `with` and `later`. A `macro_rules!` in an internal crate (not in
   `matte-app`, so the public API doesn't grow) would remove the
   repetition.
3. **A `Policy` trait in `matte-policy`.** Every policy type repeats
   `load`, `load_from` and `parse`, each calling `validate`. A trait with
   `const FILE` and `fn validate` would provide the three. The inherent
   methods can stay as one-line wrappers, so callers don't change.
4. **The render-test harness.** The PNG `pixel` helper is copied into 5
   crates' `tests/render.rs`, along with the code that runs the binary in
   headless mode. A small dev-dependency crate (`matte-test-render`) could
   hold both.
5. **The shell's app host.** `apps/sandbox.rs` (1,267 lines) and
   `apps/process.rs` implement the same idea twice: a running app, with
   the surface, input and lifecycle. One is for the legacy socket pair,
   the other for Varlink. An `AppConnection` trait with two
   implementations would let the rest of the shell stop branching on the
   app's kind.
6. **Daemon service skeleton.** 9 daemons repeat `Server::bind`, a
   `Subscribe` arm that registers with a `Publisher`, and
   `Arc<Mutex<State>>`. A small `matte_ipc::service` helper (bind, serve,
   and status plus subscription driven by one closure) would shorten each
   `main`. This is optional: the duplication is shallow.
7. **Decision numbering.** `docs/decisions` has two 0035s
   (`network-time`, `oci-app-artifacts`) and two 0036s
   (`device-batteries`, `app-signatures`). Renumbering would break links,
   so the better fix is a note in each file and a check in `just test`
   that refuses a new duplicate.
8. **Still large, but coherent:** `lib/display/src/kms.rs` (1,380 lines)
   is already split into output, planes and properties `impl` blocks.
   `shell/app/live_view.rs` and `platform/headless.rs` are each one
   concern. Splitting them would add files without making anything
   clearer.

## If it were started again

The current structure grew feature by feature: the legacy app model
(decision 0022) and then the sandboxed one (decisions 0035–0040) on top of
it. The JSON-lines IPC and then Varlink. The shell as one binary that
also became the app host and the compositor. With everything known now,
the tree would look like this:

```
api/                    Varlink IDL: the only definition of every protocol
crates/
  # The platform: what apps build against, published and semver'd
  sdk/                  matte-sdk: Varlink client, surface, events (today's matte-sdk)
  sdk-slint/            matte-app: the Slint layer on sdk (today's matte-app)
  sdk-build/            matte-app-build: @matte design system import
  design/               the .slint design system (today's lib/app/ui)
  # The system's internals
  proto/                internal message types, generated or checked against api/
  rpc/                  one transport: Varlink with fd passing (today's matte-api)
  core/                 run dir, logging, Wake, watch, settings store, policy
  media/  av/  playback/  display/  input/  alsa/  ...   (unchanged roles)
  apps/                 manifest, OCI, trust, store, sandbox (today's 5 app-* crates)
services/
  init/  appd/  storaged/  netd/  btd/  devd/  audiod/  cecd/  player/
  shell/                UI and focus only
  compositor/           KMS, planes, video, frame pacing (out of the shell)
apps/                   system apps, built like any third-party app
tools/  external/  policy/  docs/
```

What changes compared with today, and why:

* **One app model.** Every app, the system's own included, is an OCI app
  that talks Varlink (`lifecycle`, `ui`, `storage`, `player`, `content`,
  `notify`). Today there are two: system apps on the fd-3 JSON protocol
  and installed apps on Varlink. That doubles the shell's app host, the
  docs (`docs/apps` has a section for each) and the testing. `matte-app`
  would stay the API apps write against, rebuilt on `matte-sdk`. That is
  how the existing app API survives: it becomes a library over the new
  transport, not a protocol of its own. System apps would get their extra
  rights from manifest permissions (`system`), not from a separate
  channel.
* **One IPC stack.** Daemons speak Varlink too, with the IDL in `api/` as
  the single contract and the same bounds and fd passing everywhere.
  Today the daemons' protocol (`matte_ipc::proto`) is hand-written enums
  without an IDL, next to a second, stricter stack. `socat` debugging
  stays possible with `varlinkctl`.
* **The compositor out of the shell.** The shell (16,500 lines) does
  three jobs: focus and screens, app hosting, and display (KMS, planes,
  video, HDR, GPU and CPU paths). The display part is
  performance-critical and hardware-specific, and it rarely changes along
  with the UI. Making it a crate the shell links (or a process, if crash
  isolation is wanted) would let the UI change without touching frame
  pacing, and the other way round. The `Host` trait is already most of
  the seam.
* **A real core crate.** Run and data dirs, the logger, `Wake`, the
  inotify watcher, the settings store and policy loading are spread over
  `matte-ipc`, `matte-watch`, `matte-settings` and `matte-policy`, and every
  service depends on most of them. One `matte-core` with feature flags
  would be the one place to find "how a Matte process behaves".
* **Fewer, broader app crates.** `app-manifest`, `app-trust`, `oci`,
  `appstore` and `sandbox` are only ever used together by appd, appctl
  and the shell. One `matte-apps` crate with those modules would keep the
  layering without five `Cargo.toml` files.
* **The design system as its own crate.** The `.slint` files under
  `lib/app/ui` are used by the shell, every app and the SDK build helper.
  A `design/` directory, versioned with the SDK, would make it clear that
  changing a token is changing the public API.
* **The public API marked by location.** Anything under the "platform"
  crates is semver'd and documented in `docs/apps`. Everything else is
  free to change. Today you have to know that `matte-ipc::app` is public
  while the rest of `matte-ipc` isn't.
* **Unchanged:** `external/` (Buildroot), `policy/` as data, the
  decision records, the thread-and-blocking-call daemons (decision 0020),
  the `nav` state machines kept separate from the Slint views, and the
  headless render tests. All of these work well and would be kept.

### Getting there without breaking apps

1. `matte-app-proto` split out of `matte-ipc`, re-exported (refactor 1
   above).
2. Port `matte-app` onto `matte-sdk`. The shell already serves `ui.v1` and
   `lifecycle.v1`, so system apps can move to Varlink one at a time while
   `matte-app`'s API stays as it is. Its `Event`, `App` methods and
   `headless` mode map onto the Varlink calls.
3. Once no app speaks fd-3 JSON anymore, the shell's `apps/process.rs`
   path and `matte_ipc::app` become a compatibility shim for third-party
   apps built against old versions. They can be dropped when
   `APP_PROTOCOL` is next bumped.
4. Daemon protocols move to Varlink service by service. `api/` gets
   their IDL first, then the code follows.
5. Extract the compositor behind the existing `Host` trait.
