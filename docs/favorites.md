# Launcher Favorites

Select an app or command in the launcher, open the action panel, and choose
**Pin to Favorites**. Clear the search to see **Favorites** above the other
apps and commands. New pins go at the end. Typing a query uses normal search
ranking, and each result appears only once.

Open a favorite’s action panel to **Move Favorite Up**, **Move Favorite Down**,
or **Unpin from Favorites**. Moves follow the saved order, skipping unavailable
items. Pins survive restarts and return when a missing app or plugin returns
with the same identifier.

Only root catalog entries can be pinned. For example, pin the emoji picker
command rather than an individual emoji. File results, clipboard entries,
inline answers, and fallback actions are excluded.

To hide Favorites and its actions without clearing the saved order, add this
to `~/.aerocast.toml`:

```toml
[plugins."builtin.favorites"]
enabled = false
```
