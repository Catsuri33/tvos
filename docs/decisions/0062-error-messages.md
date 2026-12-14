# 0062: What the viewer reads when something fails

**Decision.** A message on screen says what failed, in plain words:
"Couldn't install Foo. Try again later.", "This disc can't be read." The
technical reason (a signature that doesn't match, an HTTP status, an errno,
a varlink error) goes to the log, and on screen only when Settings >
Diagnostics > Show error details is on. It is off by default (issue #147).

**Why.** "Signature mismatch" tells a viewer nothing they can act on and
makes a failure look worse than it is. A developer or a tester still needs
the reason without reading the log: the switch gives it back.

**How.** `matte-settings` has the helpers every first-party program uses
(`src/lib/settings/src/errors.rs`): `failure(what, reason)` gives "what" or
"what: reason", `why(reason)` gives nothing or " (reason)" inside a
sentence, `reason_or(reason, plain)` gives one or the other, and
`error_details()` answers the switch itself. They read the settings file at
most once a second, so a change in Settings shows within a second, in every
process, without a message between them. The reason is wrapped where the
message is shown, not where the error is made, so the log keeps it whole.
A message kept as text (an IPTV playlist's status, an entry a repository
lists wrong) is made with the switch as it was: it follows a change at its
next refresh.

**Not hidden.** What the viewer can act on stays as it is: a wrong
password, an address that isn't one, an app that needs a newer Matte. A
daemon that already words its failures for the viewer (netd's Wi-Fi and
VPN replies, btd's pairing advice) is shown as it is: the daemon wraps its
own technical fallback (an iwd or BlueZ error it has no words for). The
Diagnostics page shows its data as it always did.

**Not done here.** Sandboxed apps can't read the settings file: the SDK
doesn't tell them about the switch yet.
