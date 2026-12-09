# 0039: System APIs over Varlink, one socket per API and app

**Decision.** Sandboxed apps (decision 0037) reach the system through
Varlink interfaces, one per API, versioned in the name
(`org.matte.lifecycle.v1`, `org.matte.ui.v1`, `org.matte.storage.v1`). The IDL
files are in `api/` and are the source of truth. appd itself is
`org.matte.appd.v1`, for the shell, the App Store and `matte-appctl`.

**One socket per (app, API).** When it launches an app, appd creates a
listening Unix socket for each API the app may use, in
`/run/appd/<id>/<api>.sock` (`0600`, owned by the app's uid), and binds it
into the container at `/run/matte/<api>.sock`. It hands the listening fd
to the service that serves the API, with the app's id; the service knows
which app a connection is from by which listening socket it arrived on,
and checks `SO_PEERCRED`'s uid against the app's. A permission the app
doesn't have is a socket that doesn't exist. An app never sends its id.

**Who serves what.** The plan draws separate `ui` and `lifecycle`
services. On Matte the shell already owns the display, input, focus and
the stack of apps (decisions 0002, 0022), and splitting that state across
processes would make every focus change a round trip. So the shell serves
`ui.v1` and `lifecycle.v1`; it is the one that asks appd to launch an app
(`Launch` returns those two listening fds to it). `storage.v1` is served
by `matte-storaged` (`src/bin/storaged`), a new service of its own, which
appd gives its listening fds through `org.matte.service.v1.Attach`.

**Our own Varlink implementation.** The Rust options are `varlink`
(old, generated code, no fd passing) and `zlink` (async only). Matte's
daemons are threads and blocking calls on purpose (decision 0020), and fd
passing with hard bounds is the part that matters most here. The wire
protocol is small: JSON objects ended by a NUL byte,
`{"method", "parameters", "more", "oneway"}` → `{"parameters", "error",
"continues"}`. `matte-api` (`src/lib/api`) implements it, blocking, with fds
by `SCM_RIGHTS` beside the message they belong to, and hand-written
`serde` types per interface. The IDL is not generated into code; instead
a test parses every `api/*.varlink` and checks that each method, field and
error the Rust types use is declared there with the same types (and
`varlinkctl validate-idl` passes when the host has it). Bounds, per
connection: a message is at most 64 KiB, at most 8 fds a message (appd hands the shell one socket per API it serves, up to 5),
at most 16 requests in flight; past any of them the connection is closed.

**`org.matte.service.v1`** (appd → services): `Attach(app, uid, api,
socket fd)` and `Detach(app)`. Services listen for it on
`/run/matte/<service>.varlink`, root only.

**Reference.** `docs/apps/api.md` documents each interface for app
developers; the SDK client is `matte-sdk` (`src/lib/sdk`).
