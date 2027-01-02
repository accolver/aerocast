# AeroCast changelog

## Unreleased

- The launcher opens centered horizontally with its top edge about 30% down the screen.
- Linux search results now show installed application icons, including icons exported by Flatpak.

### December 30, 2026

- On Windows, launch packaged apps, set global shortcuts, search files and windows, restore layouts, and use tray and startup settings.
- Windows now supports opt-in encrypted clipboard history, verified paste, screenshots, OCR, a screen color picker, media widgets and confirmed Script Commands.
- On Windows, compress files to ZIP, send local files to the Recycle Bin, and open Git projects in PowerShell.
- Windows folder completion now keeps your choice of slash when you browse by path.
- Fixed Windows connection failures when sending Todoist and Quick AI requests.
- On Windows, use Process Killer to quit or force quit a verified app on your desktop.
- Connect Chrome, Chromium, Edge or Firefox on Windows to search the tabs, bookmarks and history you allow.
- Fixed Windows installation and startup for trusted Node extensions.
- Removing an extension now checks its manifest and refuses ambiguous matches, protecting unrelated files.
- Search matches accented letters regardless of case and stays responsive while inline answers load.
- AeroCast prepares search results before the next display refresh. Optional timing logs record paint delays without recording what you typed.
- Change the macOS launcher shortcut without restarting. If a replacement is taken, check the active shortcut in Settings.
- Review and approve each extension version before running it. Linux Node extensions can run in isolation; trusted unsandboxed execution requires separate approval.
- Check your setup in Settings, see shortcut conflicts, and find more commands in the offline Store.
- Windows now keeps your previous command shortcut if its replacement is taken. Setup & Diagnostics shows conflicts without repeating working shortcuts.
- On Windows, install, update and remove five bundled Python commands from the Store after reviewing their source.
- Added installation and update instructions for Windows, macOS and Linux.
- Extracting text with OCR from a clipboard image or screenshot now also saves the recognized text into Clipboard History and refreshes the list.
- Copy an event’s title, start date or time, calendar name, or web link from its action menu.
- Find more installed-app commands from Home, assign hotkeys and aliases in ⌘K, and use new actions tailored to browser tabs, files, clipboard items, contacts, tasks, and connected records.
- File search favors folders even when you type only part of their name. Press Enter on a folder to complete its path and browse its contents.
- Toggle Actions with Ctrl+L in Vim or Ctrl+F in Emacs. Go back like Escape with Ctrl+H or Ctrl+B, respectively.
- Search Home or open an app’s action menu to create an Obsidian note, compose email, or open Home and Downloads in supported file managers. Modified Enter shortcuts now run only explicitly assigned actions.
- Calendar events now default to **Join Meeting** only when a meeting is ongoing or starting within 15 minutes; otherwise pressing Enter opens the event in its main calendar app (such as Google Calendar in your browser, Outlook Calendar, or Apple Calendar) or shows its details in AeroCast, with View Event, Join Meeting, Open Link, Open in Maps, Duplicate Event, and Copy options in the Actions (`⌘K`) menu.
- Clipboard History metadata now stays anchored to the bottom of the preview pane (with image size shown immediately), and previously viewed clipboard images stay cached while browsing so returning to them renders instantaneously without refetching.
- The Cmd+K Actions menu no longer shrinks and hides earlier actions as you move down the list.
- Preview PDFs, images, and other Quick Look files inside AeroCast on macOS. The launcher expands for reading and returns to its previous size when you go back. Source files now have syntax highlighting.
- Top-left navigation breadcrumbs now always display human-readable names (such as "Themes") instead of internal dot-separated plugin IDs, and navigating through options in the Theme Editor live-previews each option while pressing Escape cancels and restores your previous theme.
- Keyboard focus and the selected result are easier to see across themes.
- Settings now shows the same primary action for Enter, the row and the footer.
- Desktop widgets give meeting times, room names and long event titles more space.
- Empty Files and Notes searches now show examples of what to type.
- Color Picker tiles keep HEX codes readable and show RGB and HSL for the selected color.
- Results and form fields stay above the launcher controls as you move through them.
- Settings and command shortcuts now open from compact mode even when the command isn’t a favorite.
- Searching Settings for “Background Opacity” now finds the percentage control.
- Manage Aliases & Hotkeys prioritizes available commands and groups unavailable bindings for repair.
- Theme pickers open on the saved preset and mark it while you browse.
- Clipboard image previews load in the background as you move through history.
- You can move the caret, select and replace text, and paste into launcher searches and forms.
- Screen readers can identify launcher controls, selected results and validation messages.

### December 29, 2026

- All notifications and confirmations (such as "System command completed") now use the same top-right toast component as Settings and automatically disappear after 3 seconds.
- Manage Connections now uses official brand icons for Google, Microsoft, and Spotify services, opens AeroCast automatically once browser sign-in finishes, and returns to the existing multi-select checklist if you haven't saved a selection yet.
- Manage Connections is easier to read: tools are grouped by account, connected tools show a "Connected" tag, permissions are described in plain words, and choosing calendars (or labels and lists) after sign-in is a checklist with a selected count and a Save button (⌘↵).
- Fixed Google Desktop OAuth token exchange by supporting Google's required desktop client secret (`AEROCAST_GOOGLE_DESKTOP_SECRET`), removed the truncated "Add account ·" prefix in Manage Connections, and surfaced failed browser sign-in errors when returning to Manage Connections.
- Create events in a cleaner form with attendee addresses and an end-time preview. Enable event creation in Manage Connections to save directly to selected Google calendars.
- Search selected Google and Outlook calendars alongside local events. From 15 minutes before a meeting, press Enter on the launcher’s top result to join it.
- Browse selected calendars, mail headers, tasks and files in builds configured for those tools, or open local bookmarks without connecting an account.
- Open Manage Connections from Settings or the launcher to review permissions and choose private resources in builds with registered tools.
- Fixed macOS `Ctrl+K` opening Actions (now `Cmd+K` only on macOS, `Ctrl+K` on Windows/Linux), made `Keyboard Navigation` searchable by `vim`/`emacs` regardless of the current value with a dropdown selector, and exposed AeroCast settings in global home search.
- The Rust theme now uses a lighter orange with black icons and toggle knobs.
- Typing a new search selects the first result, even after scrolling down.
- Clipboard History shows sharper image previews, source, copy time, and the paste destination when available.
- Background calendar refreshes skip Calendar.app when it’s closed. The simpler event form can save locally, open an iCalendar import, or prepare a Google Calendar draft.
- The macOS menu bar icon, macOS app icon, and Linux system tray and desktop icons now use AeroCast's folded-A logo instead of generic system placeholders.
- Improved the **Rust** theme with the higher-contrast Forge Ember palette (warm sandstone secondary text, clearer borders, softer off-white primary text, and a brighter ember accent) and updated the AeroCast logo to match.
- Replaced mismatched text and emoji placeholders with a uniform, theme-aware Lucide vector icon pack across launcher rows, grid tiles, Settings, and menus so all icons and backdrops share consistent dimensions.
- Keep enabled widgets on your desktop, refresh them on a schedule or by shortcut, and open Widget Previews for actions.
- Turn on Auto-Join Meetings to open verified links at the start or up to 15 minutes early. Locking your session or requiring confirmation pauses auto-join.

### December 28, 2026

- Settings stays in place when you change a toggle. “Config reloaded” appears in the top-right for three seconds, and common controls and menus use subtle motion on macOS when Reduce Motion is off.
- Reopening AeroCast after pressing Enter to run an item now starts back at home, while clicking away or dismissing without acting returns you to where you left off.
- Fixed clipped outer window corners on macOS, overly fast trackpad scrolling in the theme picker and action dropdowns, macOS transparency and glass blur visibility, hidden `core.root` header, and floating bottom action buttons.
- Record, clear or reset shortcuts and edit aliases in **Settings → Shortcuts**. Press F2 in Actions to bind a secondary action or an operation on the current selection.
- On macOS, assign ⌃⌥⌘C to Clipboard History and ⌃⌥⌘T to Todoist Quick Add. Repeating the shortcut keeps your search or draft.
- Search, create, complete and reschedule Todoist tasks. Filter tasks locally by label.
- Choose Vim, Emacs or Both under **Settings → Keyboard**. With Vim keys enabled, Ctrl+K moves up and Ctrl+Shift+K opens Actions.
- Use Page Up and Page Down to move through results and actions, and choose whether Escape hides main search immediately.
- Recall the last app or command prefix with ↑ in an empty launcher when Search History is on.
- On macOS, switch input sources while the launcher is open and display four-modifier shortcuts as Hyper.
- On macOS, if a replacement command shortcut is unavailable, AeroCast keeps the previous shortcut when possible and shows the failed chord when you open the launcher.
- Manage individual commands and action shortcuts in Settings, choose which files and contacts appear in root search, and reorder fallback commands.
- Configure encrypted backup exports and schedule local backups from Settings → Sync.
- Filter Clipboard History while items load, bind sequential paste and reset, and set clipboard limits, recognition and app exclusions.
- Choose snippet variants and copy-only expansion.
- Expand launcher keywords immediately or after Space, choose word matching and a delay, and confirm snippet deletion from the Actions panel.
- Filter My Schedule, confirm meeting links, and choose which calendar, Todoist and media previews appear in Widget Previews and in what order.
- Customize calculator highlighting, color conversions, REM/EM size, and stock and crypto searches.
- Choose folders, exclusions and hidden files for File Search, browse saved screenshots, and customize emoji grid columns, skin tone and copy or paste behavior.
- Set the screenshot grid to 3–6 columns, switch to All Media with the keyboard, and find emoji using your own keywords.
- On macOS, turn on Spotlight content matches separately for Search Files and Root Search.
- Follow your system’s appearance with separate light and dark themes, resize the interface, or open in compact mode with optional favorites.
- On macOS, open AeroCast at login, toggle its menu bar icon, and choose the primary display or the display under the pointer. The launcher opens on the active Space.
- Bind shortcuts to volume presets, playback, mute, desktop visibility, and app or power controls. Commands show platform requirements, and quitting apps or ending a session asks for confirmation.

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
