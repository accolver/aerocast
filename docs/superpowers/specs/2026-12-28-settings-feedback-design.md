# Settings feedback and launcher motion

Approved behavior: changing a Settings toggle keeps the current view and scroll position stable. A successful reload shows “Config reloaded” in the top-right for 3 seconds. Common hover states fade in and out, and menus open with a short entrance. No whole-window animation. Respect Reduce Motion.

## Approach

Refresh the visible Settings list from the newly committed configuration before publishing it. This avoids both the transient empty view and the alternative of keeping stale controls live while async results arrive. Use GPUI for local motion rather than adding a dependency or changing the theme, layout, or menu behavior.

Keep the Settings query and selected item when possible, but retire old action and search generations. Keep other reload behavior intact. Expire only the reload toast; unrelated errors and progress indicators retain their current behavior. Repeated successful reloads restart the timeout.
