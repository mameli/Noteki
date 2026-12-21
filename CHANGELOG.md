# Changelog

## 0.4.10 — 21 December 2026

Lower memory churn and fragmentation across Vault refreshes and long editing sessions.

- `Corpus::refresh_in_place` updates only changed, added, removed, or renamed Notes without cloning unchanged Note texts, and skips rebuilding the Tag tree when nothing in the corpus changed.
- Calls `malloc_zone_pressure_relief` on macOS after Vault refreshes that change the corpus, returning unused dirty pages to the system.
- `prune_docs` now prunes undo histories of closed Tabs from `NoteEditor`.
- Removed the duplicate KaTeX font face cache in `src/editor/math.rs`, reusing `core::math::glyph_outline`.

## 0.4.9 — 21 December 2026

Dependency updates, including `gpui-kit 1.1.0`.

- Updated `gpui-kit` from `0.10.0` to `1.1.0` (`gpui 0.3.0`, `gpui-fast 0.1.24`, `gpui-component 1.1.0`, `gpui-base 1.1.0`), adapting window opening to the new async `open_window` API and removing redundant `IntoElement` implementations.
- Updated `notify` to `9.0.1` and `imagesize` to `0.15.0` (removing duplicate versions from `Cargo.lock`), updated `htmd` to `0.8.1`, and bumped patch/minor versions of `serde`, `serde_json`, `unicode-segmentation`, `chrono`, and `memchr`.
- Kept `similar` at `2.7.0` and `two-face` at `0.4.5` to stay deduplicated with `gpui-component 1.1.0`.

## 0.4.8 — 21 December 2026

Bug fixes across window activation, saving, the editor, the embedded terminal, and Markdown/Vault handling (#1–#14).

- **Windows & activation**: opening a Note or Loose file from Takku, Finder or the terminal now brings Noteki itself to the front (`cx.activate(true)`), restores minimized windows (`deminiaturize`) on macOS, reveals the Vault window if opening a Loose file fails, and prevents `reopen` from opening an unwanted Vault window when a Loose or Settings window is already open.
- **Loose files & Settings**: Loose file windows now deduplicate by canonical path, reconcile external changes before saving, handle clicked URL links, and support `⌘W`, Format shortcuts, zoom, Print, and HTML/PDF export. `SettingsWindow` avoids duplicates, holds a weak reference to its parent Vault window, and closes when its parent closes; switching Vault from a secondary window resets the session slot to `0`.
- **Data safety & Vault**: the watcher now ignores hidden/temp noise, detects external folder changes for open Notes, updates link context/backlinks/tree after followed renames, and queues merged results for saving. `save_note` distinguishes missing/unreadable files instead of silently recreating or overwriting them. Closing a window warns about deleted/conflicted Notes; `keep_mine`/`save_again` preserve save errors; `rename`/`trash` stop on unresolved conflicts. Fixed same-second Trash collisions, symlink/long-name atomic writes, Unicode case-only renames, attachment renames doubling extensions, and `.MD` case handling.
- **Export & printing**: canonicalized Vault paths in `export_page` to block `..` traversal and symlink escapes, tightened HTML export scheme sanitization (including `file:`), checked `NSPrintOperation` success, stopped attaching print panels to the hidden window when `keyWindow()` is `None`, and percent-encoded *Open in Preview* PDF URLs.
- **Editor & core**: cleared stale multi-cursor offsets on `set_text`/`replace_all`, fixed a UTF-8 slicing panic in quoted numbered-list renumbering, fixed `FrameKey` raw-pointer ABA caching and bounded the Mermaid diagram cache, clamped short-image/narrow-chip dimensions, cleared transient drag/completion/context state on note switch, preserved cursor on rename/trash, prevented duplicate Tabs on Back/Forward, fixed Unicode `is_indicator` truncation in frontmatter, fixed `[[Old|Alias]]`/`[[Old#Heading]]` completion cursor placement, fixed wikilink `/` boundaries and relative fallbacks, handled balanced parens and `<...>` spaces in Markdown links/images, ignored `%%` inside inline code, fixed consecutive indented code blocks, aligned Setext underlines (`>= 2`), added CRLF support in list renumbering and three-way merge, prevented `toggle_comment` from merging separate comments, and tightened `url_to_path`/`route`/`prepare_for_command`.
- **Terminal**: fixed SGR mouse release button tracking and middle-click handling, stopped swallowing legacy mouse clicks, aligned wide CJK/emoji characters cleanly, fixed `Option`/`Alt` encoding for both readline (`Option+f`/`b`/`d`) and Italian/EU layouts (`[`, `]`, `{`, `}`, `@`, `#`, …), added `Ctrl+/`, reaped exited PTY children (`wait()`), moved PTY writes to a dedicated writer thread, and added IME preedit rendering anchored at the cursor.

## 0.4.7 — 2 December 2026

An embedded terminal in the right sidebar, and faster sidebar shortcuts.

- A native terminal pane (`alacritty_terminal` + `portable-pty`) in the right sidebar opens your login shell in the Vault root on demand, matches Noteki's theme and monospace font, supports mouse selection, scrollback, bracketed paste, `Shift+Enter` for CLI agents, and a *Note path* button to paste the active Note's path into the prompt.
- New sidebar shortcuts: `⌘\` toggles the left sidebar, `⇧⌘\` toggles the right sidebar, and `⌘J` toggles the terminal (while `⌘B` stays Bold).

## 0.4.6 — 24 November 2026

Noteki from the terminal.

- The `noteki` command opens files in Noteki as the Finder does: `noteki Idea.md`, `noteki a.md b.md`, `noteki .`; with no argument Noteki opens. A Markdown or text file that is missing is created, empty: in the Vault it opens as a new Note, outside it as a file of its own. Other kinds of files outside the Vault are refused, with a message. Homebrew links the command; otherwise `ln -s /Applications/Noteki.app/Contents/Resources/noteki /opt/homebrew/bin/noteki`.
- A Note made in the Vault by another app opens at once when handed to Noteki, before Noteki has noticed the new file.

## 0.4.5 — 24 November 2026

A Markdown file from outside the Vault opens on its own, and in front.

- A Markdown file outside the Vault, opened from the Finder (*Open With → Noteki*) with Noteki already open, comes forward in its own window: the Vault's window came back in front of it and hid it.
- With Noteki closed, or every window closed, such a file opens alone, without opening the Vault, so it shows at once. ⌘N, ⇧⌘N, ⌘O, Today's Note and *Open Vault…* in its window, or the Dock icon, bring the Vault's window.

## 0.4.4 — 20 November 2026

Calm windows, lighter scrolling, and a line that stays put while Takku writes.

- In a Note longer than the window, the line you are typing on stays where it is on screen when Takku writes above it: the Summary goes above, out of view.
- A Note Takku or the Finder hands over opens in a Noteki window that is open, or in a new one: with the first window closed, nothing happened.
- With every window closed, clicking Noteki in the Dock opens a window, with the Vault and its Tabs as you left them.
- Closing a window saves what you typed in it in the last second, and frees it: a closed window stayed in memory, with its Notes and editor, until Noteki quit (about 5 MB each on a Vault of 700 Notes).
- Tooltips on a Tab's close button (⌘W), the Outline and Backlinks panes (⌥⌘1, ⌥⌘2) and the find bar's Done (Esc) show their shortcut.
- Faster scrolling in long Notes: list numbers, checked tasks, code-block languages and the Properties header are shaped once instead of at every frame, and painting and highlighting only look at the lines in view.

## 0.4.3 — 20 November 2026

Takku's Summary kept while you type, and renames that reach every window.

- The Search button puts the cursor in the search field, as ⇧⌘F does: you can type right away.
- Takku's Summary is no longer lost when Noteki saves by itself in the quarter of a second after Takku wrote it, before Noteki had noticed: Noteki reads the file before each save, and merges what Takku wrote, or shows the Conflict.
- A Note renamed, moved or put in the Trash in one window follows in the other windows of the Vault at once, a whole folder's Notes too. What you typed in the other windows is saved first, as 0.3 did.
- YAML in the Frontmatter that Noteki cannot read has a red wavy line under the line where reading stopped, as 0.3 had.
- When Takku or another app writes above the line you are typing on, the cursor stays where you were typing. It no longer jumps into the new text.

## 0.4.2 — 19 November 2026

The participants of a Meeting in a few lines, and typing that draws only the text.

- Typing and moving the cursor draw only the editor: the sidebars, the title, tab and status bars are drawn again only when what they show changes. An arrow key takes 0.5 ms instead of 1.3, a key in a long Note written in paragraphs 1.2 ms instead of 2.1.
- A list in the Properties (the participants of a Meeting, not the Tags) is drawn on its key's row, its items side by side and wrapping, as 0.3 drew it; one item per line again when the cursor goes into the Frontmatter.

## 0.4.1 — 19 November 2026

Lighter and faster: half the memory at rest, typing in long Notes takes half the time.

- A Note open and left alone uses about 90 MB less: the caret stops blinking ten seconds after the last key or click, and a window that draws nothing gets its graphics memory back. An idle window no longer uses any processor.
- A key in a long Note takes half the time: Live preview styles again only the paragraph typed in, the Outline and Backlinks lay out only their rows in view, the window around the editor is drawn at a pause in typing, and the line being typed is spell-checked at that pause.
- A Note with a Mermaid diagram or an image uses about 45 MB less while it loads, and diagrams are rasterized at the size they are shown.
- A Note with a large integral, sum or radical uses about 20 MB less: they are drawn as small images, not as paths that took a window-sized texture.

## 0.4.0 — 19 November 2026

Noteki is rewritten in Rust, drawn by GPUI: no web page inside, the same Notes, Vault and shortcuts.

- The whole window, the editor included, is native: it opens at once and types without delay on long Notes.
- LaTeX formulas (`$…$`, `$$…$$`) are typeset and Mermaid diagrams drawn in the Note, without a browser; the source comes back when the cursor goes into it.
- Updating from 0.3 keeps the Vault, the theme, the text's font, size and line length, the Excluded folders, the Daily note and the recent Notes.
- *Settings* is one page, with *Updates* and *Support*.
- Return in a list writes the next item (`2.` after `1.`, the numbers below moving on; the same bullet, a new task, a quote); Return on an empty item ends the list, ⇧Return goes to a new line without one.
- *Files* has *New Note*, *New Folder* and *Expand All* / *Collapse All* beside the panes' buttons; an empty folder is a folder, not a Note that is not found.
- The Command palette (⇧⌘P) runs every command of the menus, with its shortcut and its tick, and the theme and interface size besides; *View → Format Bar* shows or hides the Format bar.
- ↑ and ↓ in a table stay in their column, over the header's rule and past cells that wrap.
- Noteki also builds on Linux (Wayland or X11), from the same code.
- Everything 0.3 had is here too: *Export as PDF…* and *Print…* (⌘P), with formulas and diagrams drawn in the page (in *Export as HTML…* too), spelling checked and corrected, *Focus Mode* and *Typewriter Mode*, the Format bar, the interface size, text copied with its formatting pasted as Markdown, *Open Vault in Ghostty* (or the terminal installed).

## 0.3.1 — 12 November 2026

Noteki can be supported, if you want.

- *Help → Support Noteki…*, and a *Support* section in *Settings*: an optional payment that supports Noteki. The app is free, open source and the same without it; the Command palette lists it with the rest of Help.

## 0.3.0 — 12 November 2026

Noteki updates itself, tables are edited in place, and a Command palette finds every command.

- Noteki updates itself (Sparkle): *Check for Updates…* in the Noteki menu, or *Settings → Updates*, shows the new version and installs it; a daily check, which can be turned off, never opens a window by itself. Every Note is saved first, as when quitting. Versions up to 0.2.3 are updated by hand once more.
- The disk image opens on a window to drag Noteki into Applications. With Homebrew: `brew tap mameli/noteki && brew trust mameli/noteki && brew install --cask noteki`.
- Tables stay drawn while the cursor is in them, as in Obsidian: the cell being edited shows all its text, wrapped in its column. Tab and ⇧Tab go from cell to cell, ↑ ↓ and Return to the cell above and below; Tab after the last cell and Return on the last row add a row. Their sides are straight, and when a table is wider than the text only its widest columns shrink.
- *Command palette* (⇧⌘P, *View → Command Palette…*): every command of the menus, found by part of its name, with its shortcut. *Help → Keyboard Shortcuts* opens it.
- Text copied with its formatting (a web page, Mail, Outlook, Teams, Word) is pasted as Markdown: headings, bold, italic, links, lists, quotes, code and tables. *Edit → Paste and Match Style* (⇧⌘V) pastes the text alone.
- Footnotes: `[^1]` is a small raised number, its definition shows the number; a click goes from one to the other.
- *File → Export as HTML…*, *Export as PDF…* and *Print…* (⌘P): the Note as one page, in light colours, with its images, tables, callouts, formulas and diagrams.
- *View → Focus Mode* fades everything but the paragraph being written; *View → Typewriter Mode* keeps the line being written in the middle of the window.
- `---` is drawn as a line; selected code is visibly selected; *Make a Copy* in the menu of a file in *Files*.
- A Markdown file opened with Noteki from outside the Vault has the Format bar, if chosen in Settings, and its menus (Format, Find, Export) work.
- Shortcuts as other apps have them: ⌘T opens a Note in a new Tab, ⇧⌘T reopens the Tab closed last, ⌥⌘F replaces, ⇧⌘] and ⇧⌘[ change Tab, ⌘0 is Actual Size. The sidebars are ⌃⌘S and ⌃⌥⌘S, *Files*, *Tags* and *Search* ⌃⌘1, ⌃⌘2 and ⌃⌘3.
- *Files* no longer scrolls under the window's buttons, and *Settings* shows Noteki's icon centred over the page.

## 0.2.3 — 5 November 2026

Opening a Note from Takku is calmer, and Files shows it higher.

- A Note opened from Takku, its notification or the Finder no longer looks like a new window opening: the window used to pulse (SwiftUI answered the event as well), now it only comes to the front.
- *Files* puts a Note that comes in front from elsewhere near the top of the list, not at the bottom of a long folder. A click on a row does not move the list.

## 0.2.2 — 4 November 2026

Files keeps up with the Note you are reading.

- *Files* shows the Note in front wherever it was opened from (the Quick switcher, a link, Search, Tags, another Tab, Takku): its folders open and the list scrolls to its row, selected.

## 0.2.1 — 3 November 2026

A fix, and a smaller download.

- ⌘-click follows a link that wraps onto a second row from anywhere on it, not only from its last row.
- The DMG is a quarter smaller (3.6 MB instead of 4.9): the app without its debugging symbols, compressed with LZMA.

## 0.2.0 — 2 November 2026

Themes and a simpler window: Ayu, Everforest and One Dark Pro, sidebars in their colours, Settings on one page, and text that never runs off the side.

- One Light's text a little softer: its near-black is a dark grey.
- LaTeX drawn by KaTeX: `$…$` in the text, `$$…$$` on its own; a click edits it. KaTeX is loaded only for a Note that has a formula.
- Mermaid diagrams drawn from ```` ```mermaid ```` code blocks, in the theme's colours; a click edits the source. Mermaid is loaded only for a Note that has one.
- *Open in Ghostty* (or the user's terminal) in the menu of a folder in Files, and *File → Open Vault in …*.
- The sidebars and the Quick switcher in the theme's panel colour, solid, not translucent.
- *Settings* on one page, grouped as System Settings does: Appearance, Text, Writing, Excluded folders and the Daily note; nearly square at first.
- *Help*: Keyboard Shortcuts (⇧⌘/), and Noteki's page, release notes and issues on GitHub.
- Spelling: Settings and *Edit → Spelling and Grammar* are the same two switches, WebKit's own.
- *Settings → Theme*: Ayu, Everforest or One Dark Pro, each light and dark; *Settings → Appearance*: as the Mac is, or always light or dark.
- *Settings*: a font for code, no limit to the line length, and spelling check and correction each switched on or off.
- *Settings → Line length* in characters, not points: a line keeps its number of characters when the text size or zoom changes. A width chosen before is kept as wide.
- The text never scrolls sideways: a wide table has its columns shrunk to fit, and a table's source or the Properties' YAML longer than the text wraps while the cursor is in it.
- *Settings → Interface size*: Small, Medium or Large for the sidebars, the Tabs, the panes and the Quick switcher; Medium at first, a little larger than before.
- Images on the web (`![](https://…)`) are drawn, as Obsidian does.
- A middle click closes a Tab.
- SVGs written in a Note (`<svg>…</svg>`, as web clippers save diagrams) are drawn.
- A Property's single item below its key (`author:` then `- "[[name]]"`) no longer breaks letter by letter.

## 0.1.0 — 1 November 2026

The first release, as a notarized DMG on GitHub (`scripts/release.sh`).

Since Milestone 1: the Tags, Search and Outline panes, Backlinks, Tabs and windows restored at launch, Wikilink completion, Properties, Callouts, tables and tasks drawn in place, the Format menu and bar, the find bar, text zoom, and a quieter window: icons for both sidebars and the Tabs in the toolbar (tickets 11–43).

Milestone 1, read and write (tickets 01–10): open a Vault, Files with Excluded folders, images and PDFs, writing with autosave, External changes reloaded or merged, Conflicts, Followed renames and Deleted Notes, opening files and folders from the Finder and Takku, Loose files.

### Budget

`scripts/measure`, 22 October 2026, Release build, generated Vault of 5,000 Notes, MacBook (Apple Silicon, macOS 26):

| | Measured | Limit |
|---|---|---|
| App on disk | 1.5 MB | 20 MB |
| Cold start to a Note shown, opened from the Finder as Takku does (restoring the last Note is ticket 25) | 0.72–0.83 s | 1 s |
| Listing 5,000 Notes (the index is ticket 11; the window is usable meanwhile) | 0.17 s | 3 s |
| Memory at rest, one window, one Note | 126 MB | 150 MB |

Memory by process: Noteki 55 MB, WebKit's WebContent 51 MB, GPU 13 MB, Networking 7 MB. WebKit is 71 MB of the 126, as the SPEC's known risks expected. WebKit's processes are the ones that appeared while Noteki started, so another app starting a web view at the same moment would be counted too. The first launch of a freshly built app takes about 1.3 s, because macOS checks and registers the new binary.

### Budget at M2 (tickets 11–15)

`BACKGROUND=1 scripts/measure`, 22 October 2026, Release build, generated Vault of 5,000 Notes with 45 links each. Launched in the background, so the WebKit figures are not those of the M1 table, which were foreground: compare only with the same method. The last commit before Backlinks (ticket 14), measured the same way, is the baseline.

| | Ticket 14 | Ticket 15, sidebar hidden | Ticket 15, sidebar shown | Limit |
|---|---|---|---|---|
| App on disk | 2.0 MB | 2.0 MB | 2.0 MB | 20 MB |
| Cold start to a Note shown | 0.95 s | 0.76 s | 0.73 s | 1 s |
| Listing 5,000 Notes | 0.16 s | 0.22 s | 0.20 s | 3 s |
| Listing and reading the links | | | 1.5 s | 3 s |
| Memory at rest | 146 MB | 149 MB | 155 MB | 150 MB |

With the sidebar shown the memory is over by 5 MB: Noteki 75 MB (59 hidden), of which the links are about 4 MB and the sidebar about 10 MB. Reading the links the first time after a Vault is generated takes 16 s (macOS looks at new files); every later launch, 1.5–1.9 s. Hidden, the margin is 1 MB.

### Budget with the Tags pane (ticket 16)

`BACKGROUND=1 scripts/measure`, same Vault and method, run in turn on the same build:

| | Default (Files, sidebar hidden) | `SIDEBAR=1` | `TAGS=1` | Limit |
|---|---|---|---|---|
| Noteki's own process | 59 MB | 70 MB | 60 MB | |
| Memory at rest, all processes | 108 MB | 117 MB | 109 MB | 150 MB |
| Cold start to a Note shown | 0.84 s | 0.89 s | 0.90 s | 1 s |
| Listing 5,000 Notes | 0.30 s | 0.26 s | 0.26 s | 3 s |
| Listing and reading links / Tags | | 2.2 s | 2.0 s | 3 s |

Correction to the M2 table above: WebKit's processes were 60 to 69 MB of the totals there, and are 30 MB in this run, on the same method. The WebKit figure varies from run to run on this Mac (other apps, the state of WebKit's caches), so the totals of the two tables are not comparable. Noteki's own process is the steady figure: 55 MB at ticket 14, 59 MB now, 70 MB with the right sidebar shown. At worst WebKit's 69 MB, which has been seen, makes the sidebar-shown total 155 MB. Reading the links of 5,000 Notes is 1.5 to 2.2 s, slower than before the reading was shared with Tags (1.5 s); the Tags take 1.8 to 2.0 s.

### Search (ticket 17)

Search keeps nothing in memory: each search reads the files. On 5,000 generated Notes, Release build, files in macOS's cache: 0.19–0.24 s, whether it finds nothing, two Notes or all 5,000 (75,000 lines, of which the first 300 Notes and 10 lines each are listed). A search typed over is stopped where it is, not only its answer dropped.

### Outline (ticket 18)

`BACKGROUND=1 scripts/measure`, same Vault, one run each:

| | Default | `SIDEBAR=1` (Outline) | `BACKLINKS=1` | Limit |
|---|---|---|---|---|
| Noteki's own process | 60 MB | 70 MB | 76 MB | |
| WebKit's processes | 90 MB | 80 MB | 80 MB | |
| Memory at rest, all processes | 150 MB | 150 MB | 156 MB | 150 MB |
| Cold start to a Note shown | 0.80 s | 0.85 s | 0.84 s | 1 s |

In these runs WebKit was at its high (WebContent 60–69 MB, against 30 MB in the Tags runs), which puts even the default at the limit. Noteki's own process at first launch went from 55 MB (ticket 14) to 60 MB over tickets 15–18. The memory budget is the open question of M2: it holds or not depending on WebKit's state.

### Memory budget raised to 180 MB

At the user's request, 23 October 2026: the memory at rest limit goes from 150 to 180 MB. WebKit's processes alone vary from 50 to 90 MB from run to run, which put even the default at the old limit. The tables above keep the limit they were measured against.

### Tabs (ticket 25)

`scripts/measure` in the foreground, same Vault, 26 October 2026. `TABS=20` brings back 20 Tabs at launch and brings each in front once. Two window sizes: the default one (1100 × 750) and the whole screen (1512 × 949).

| | Default size | `TABS=20` | Whole screen | `TABS=20` | `TABS=20` | Limit |
|---|---|---|---|---|---|---|
| Noteki's own process | 62 MB | 66 MB | 63 MB | 67 MB | 66 MB | |
| WebKit's WebContent | 69 MB | 102 MB | 94 MB | 105 MB | 132 MB | |
| WebKit's GPU and Networking | 120 MB | 119 MB | 121 MB | 121 MB | 124 MB | |
| Memory at rest, all processes | 251 MB | 287 MB | 278 MB | 293 MB | 322 MB | 180 MB |
| Cold start to a Note shown | 1.00 s | 1.04 s | 0.92 s | 1.06 s | 1.05 s | 1 s |

Twenty Tabs add 4 MB to Noteki's own process (their Notes' text) and one web view for all of them. WebContent with 20 Tabs is 11 to 38 MB above the runs without, inside its spread from run to run (69 to 132 MB today). Bringing back 20 Tabs adds 0.04–0.14 s to the start.

The budget is over today with or without Tabs: WebKit's GPU process is 112–116 MB in every run, against 13 MB at the first measure (M1). The cold start without Tabs is 0.92–1.00 s, against 0.72–0.90 s before.

### WebKit's GPU process while the editor has the keyboard

Why the GPU process is at 113 MB in the Tabs runs and was at 13 MB before, 26 October 2026, nothing recording the screen:

| WKWebView, window of 600 × 400 on the Mac's own display | GPU process |
|---|---|
| A page with one line of text | 10 MB |
| Noteki's editor, no Note | 9 MB |
| Noteki's editor with a Note, the editor having the keyboard | 106–108 MB |
| The same, the keyboard taken from the editor | 10 MB |
| A bare `<textarea>` or `contenteditable`, with the keyboard | 110–111 MB |
| The same, in a window shown but not the active one | 11 MB |

About 100 MB of the GPU process are WebKit's on macOS 26 whenever a text field of a web view has the keyboard in the active window. Any text field costs it, a transparent caret too, and it does not shrink over time. It goes when another app is active or the window is minimized. Neither the window's size nor the Note's length change it, and the build of ticket 18 costs the same today. Noteki's editor needs the keyboard to be typed into, so this is the cost of typing in a web view, not of Noteki's code.

The earlier measures had the keyboard elsewhere. At M1 a Note loaded did not take the keyboard; from ticket 14 it does, but those measures were launched in the background, where no window opens. The Tabs runs are the first in the foreground since ticket 14, so the first to count it. Without it, today's runs without Tabs come to about 150–180 MB, at the limit as before.

### Memory budget raised to 280 MB

At the user's request, 26 October 2026: the memory at rest limit goes from 180 to 280 MB, counting WebKit's cost while the editor has the keyboard (about 100 MB, above). The measure keeps the keyboard in the editor, as a Note shown at launch takes it. The runs of the Tabs table are then within the limit without Tabs (251–278 MB), and over with 20 Tabs (287–322 MB).
