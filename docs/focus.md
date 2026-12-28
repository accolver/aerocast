# Timers & Pomodoro Focus

Open **Timers & Pomodoro Focus** in AeroCast. Select a default or type:

- `timer 90s` for a countdown with a desktop notification.
- `focus 45m` for a focus period followed automatically by one break. AeroCast
  notifies you at both transitions. Start the next round when you're ready.
- `stop` to see the remaining times and stop a specific session. Times are
  snapshots; reopen the view or retype the query to refresh.

Use whole seconds (`s`), minutes (`m`, also the default), or hours (`h`),
from one second to 24 hours. Up to 16 sessions can run together, including
one Pomodoro. The daemon keeps time while the launcher is closed. Locking
the session, replacing the plugin on reload, or exiting cancels the timers.

Notifications use `/usr/bin/osascript` on macOS and `/usr/bin/notify-send`
on Linux. Delivery depends on desktop notification settings and, on Linux,
a running notification service.

## Optional app blocking

In `~/.aerocast.toml`, use string preferences:

```toml
[plugins."builtin.focus".preferences]
focus_minutes = "25"
break_minutes = "5"
blocked_apps = "com.tinyspeck.slackmacgap,com.hnc.Discord" # macOS example
```

On Linux X11, use exact, case-sensitive window classes instead, for example
`blocked_apps = "Slack,discord"`. Run `xprop WM_CLASS` and click the window
to check its second quoted field. On macOS, use bundle identifiers.
List up to 16 identifiers consisting of letters, digits, dots, underscores
or hyphens.

Choose **Block apps** explicitly for each Pomodoro. During focus, AeroCast
checks the foreground app about once a second. It hides matching apps on
macOS or minimizes matching windows on X11 (requires `/usr/bin/xdotool` and
`/usr/bin/xprop`). This is best effort; the window manager can decline.
Ordinary sessions never check foreground apps. Wayland supports timers and
Pomodoros without blocking.

Stop the session or wait for the break to end enforcement. Restore windows
normally from the Dock or taskbar. No apps are terminated, and there are no
system settings, network rules or privileged helpers to undo.
