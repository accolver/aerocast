# AeroCast changelog

## Unreleased

### December 28, 2026

- Settings stays in place when you change a toggle. “Config reloaded” appears in the top-right for three seconds, and common controls and menus use subtle motion on macOS when Reduce Motion is off.
- Reopening AeroCast after pressing Enter to run an item now starts back at home, while clicking away or dismissing without acting returns you to where you left off.
- Fixed clipped outer window corners on macOS, overly fast trackpad scrolling in the theme picker and action dropdowns, macOS transparency and glass blur visibility, hidden `core.root` header, and floating bottom action buttons.
- AeroCast now has a folded orange “A” logo in the README.
- Choose from 25 light and dark themes in Settings → Appearance, customize colors with hex codes, adjust background opacity, and enable glass blur on supported desktops.
- Select **Rust** to use the warm charcoal and orange colors of the AeroGrid logo.
- Press **⌘,** on macOS or **Ctrl+,** on Linux and Windows to search and edit preferences in a grouped Settings panel.
- External extensions now require an explicit [trusted execution opt-in](docs/extensions.md). Removing a plugin clears its grants and saved data.
- Fixed stale launcher views, ignored search exclusions, and missing confirmation details when opening links.
- Fixed backup imports, favorites refresh, and sync conflicts. The CLI now checks plugin manifests and reports configuration errors.
- Fixed clipboard fallbacks, search results, extension forms, and browser integration.
- On Linux, you can enable start at login and use the tray icon on supported desktops. In launcher search, type a snippet keyword and press Space to expand it when enabled.
- Added Windows Start Menu shortcut discovery and local CLI communication.
- Linux shortcuts now use X11 or the desktop portal. Run `aerocast doctor` to check registration.
- Use `aerocast plugin set-password <id> <name>` to configure an extension password without putting it in your config file.
- Plugin installs now protect unrelated files. `plugin dev` installs a snapshot, so rerun it after editing the source.
- Selecting an app in Uninstall Applications now opens a formatted review screen with direct **Move to Trash** and **Move App Only to Trash** actions, and detail screens now render formatted Markdown with clickable confirmation buttons.
- Scroll through launcher result lists with your mouse wheel or trackpad.
- Opening the launcher now shows a Suggestions section balancing your recently opened and frequently opened apps.
- Pick dates and times or mark an event as all-day when creating a calendar event.
- Resume an unfinished form and see which fields need fixing.
- On macOS, press `Cmd+1` through `Cmd+9` to open one of the first nine results.
- The AeroCast and Actions menus now float over the results.
- The text cursor now blinks so you can see where you’re typing.
- Fixed a macOS issue where the launcher could disappear just after opening.
- Application results no longer show their file path; paths are only shown for file search results.
- Emoji results now show "Emoji" instead of "Symbol" and no longer display Unicode code points.

### December 27, 2026

**Launcher and search**

- Set keyboard shortcuts, give commands shorter names, and save favorites.
- Customize the launcher’s colors and choose which commands to offer when a search has no matches.
- Browse folders, preview files, and copy file paths from the launcher.
- On macOS, search the active app’s menus and find text in screenshots saved to clipboard history.
- Filter clipboard history by type and preview images, links, files, and colors.

**Everyday tools**

- Check upcoming events, join meetings, and create calendar events.
- Search contacts, Markdown notes, open windows, and Git repositories.
- Start a focus session or open a saved workspace.
- Look up definitions and synonyms, translate text, or send a question to an AI service.
- Convert more units offline, choose a default currency, and look up stock prices.
- Calculate dates and time differences, and revisit past calculations.
- Pick a color from the screen, format JSON, and generate UUIDs.
- Check your camera, take screenshots, and review leftover files before uninstalling an app.

**Extensions and settings**

- Install extensions and scripts from the store, including compatible Raycast extensions.
- Back up settings with a passphrase or sync settings, snippets, and workspaces through Git.

### December 26, 2026

- Open the launcher with a keyboard shortcut and search for apps and commands. Frequently used results move up the list.
- Search for files without adding them to your usage history.
- Do math, convert units, and open saved links from the search bar.
- Find emoji and symbols offline.
- Save reusable text snippets and optionally expand them as you type.
- Run Raycast scripts and fill in their inputs in the launcher.
- Adjust the volume, switch audio devices, lock the screen, and quit processes.
- Turn on encrypted clipboard history to search, preview, pin, and delete copied items.
- Fixed an issue where pressing Enter while results were updating could open the wrong item.
