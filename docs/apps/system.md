# System API

For system apps only: the apps in the first folder of `policy/apps.toml`
(`/usr/share/tvos/apps`, on the read-only root). An installed app that
asks is killed.

```rust
app.system(SystemRequest::Subscribe);
```

| Request | |
|---|---|
| `Subscribe` | Get the news below now, and whenever it changes. A system app is subscribed from the start: the news comes before its first `Open`. |
| `SetUiMode { resolution, refresh_hz }` | Run the menus at this resolution and refresh rate (`None`: Auto, the policy's). The shell switches, asks the viewer to keep it and goes back by itself after 15 s without an answer: an app can never leave a black screen. Saved only if kept. |
| `PowerMenu { focus }` | The power menu (Sleep, Restart, Power off), on that choice: the viewer confirms there. |
| `ReloadApps` | Read the apps' folders again, after an app was installed, updated or removed (the App Store). Home, All apps and the `Apps` news follow. |
| `OpenApp { id }` | Open that app at its start screen, over this one, as Home would; Back comes back to this app (the App Store's Open). |

| News (`Event::System`) | |
|---|---|
| `Display { display }` | The output: connector, modes offered, the UI's and Auto's, HDR and VRR, the driver, the TV's EDID (raw: parse it with `tvos_display::edid`). `None` in a desktop window. |
| `InputDevices { devices }` | The remotes, keyboards and controllers read; `None` where keys come from a window. |
| `Apps { apps }` | Every app: id, name, version, system or installed, folder, URIs it opens and those apps.toml gives it, running, its rows on Home; and the folders that failed, with why. |
| `ModeResult { kept, message }` | How `SetUiMode` went (the viewer was told). |

System apps also talk to the services themselves (netd, btd, audiod,
init, cecd, devd: `tvos_ipc`), and change `settings.toml` with
`tvos_settings::Store`, which applies each change to the file as it is,
under a lock, as the shell does.
