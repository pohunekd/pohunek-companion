# Changelog

User-facing changes of Pohunek Companion. Each version section is folded from
the fragments in `changelog.d/` when its release is prepared.

## 0.1.11 - 2026-12-23

Pohunek Companion 0.1.11 makes the sidebar easier to live with: the project filter stays one button, messages you have read can be closed, names show what they contain, and a newer agent release no longer gets refused just for being newer than tested.

**What's new**

- **One project filter.** A single button names the selected project and opens a searchable list (Ctrl+P, or Cmd+P on macOS), however many projects you have.
- **Messages you can close.** Every error and status line in the main window has a dismiss control.
- **Cleaner names.** Invisible characters are removed from session titles, group names, Work links and board text, so a name shows what it contains.
- **Newer agents stay available.** With a pohunek 0.49 daemon, the New session dialog no longer refuses an agent only because its release is newer than tested, within the same major version.

**Optional: a manager board**

The companion can show what needs you on one manager board (its "Needs you" list) and answer simple questions there. Its rows appear below the sessions that need you and the tray counts them too. A choice, a yes or no, or a one-line answer can be sent from a dialog, and every other row opens on the board. Without a `[board]` section nothing changes.

**Upgrading**

The companion is built against pohunek 0.49, and the setup screen's Install downloads pohunek v0.49.0. It speaks the same daemon protocol as 0.1.10. With a 0.49 daemon, the app does not show yet that a new session started without its repository scripts; `pohunek project hooks <project>` lists them and takes your answer. The board is optional: to use it, add a `[board]` section (`url`, `name`, and `token_file` or `token_store`) and store its device token with `pohunek-companion board token set`.

**Full changelog**

### Added

- An optional `[board]` section in `companion.toml` names a manager board, and `pohunek-companion board token set`, `status` and `clear` keep its device token in a private 0600 file read from stdin, never shown or logged. ([#296](https://github.com/pohunekd/pohunek-companion/issues/296))
- `pohunek-companion board needs` lists the manager board's Needs you rows, marks which ones the companion can answer, and reports an unreachable board, a refused token or an unsupported board version with its own message and a non-zero exit; the new optional `board.response_max_kib` caps a board response. ([#297](https://github.com/pohunekd/pohunek-companion/issues/297))
- With a `[board]` section the sidebar shows the manager board's Needs you rows below the sessions that need you, marks the ones to answer on the board, and opens a row's board page with a click; a missing or refused token, an unreachable board or an unsupported board version shows in the status line while the last rows stay dimmed. ([#299](https://github.com/pohunekd/pohunek-companion/issues/299))
- With a `[board]` section the tray counts the board's Needs you items in its badge and tooltip and lists them in its menu after the sessions, opening an item's board page with a click; while the board is not connected its needs are not counted and the tooltip says so. ([#300](https://github.com/pohunekd/pohunek-companion/issues/300))
- A row the companion can answer in the Board section opens an answer dialog: one dialog per question, with a choice, a yes/no confirm or a one-line text, sent to the board from the dialog; every other row still opens on the board. ([#301](https://github.com/pohunekd/pohunek-companion/issues/301))
- `token_store = "keyring"` in the `[board]` section keeps the board device token in the OS keyring (the Secret Service on Linux, the Keychain on macOS) instead of `token_file`, and `pohunek-companion board token set`, `status` and `clear` work with either store. A missing or locked keyring is reported as an error, never replaced by a file. ([#303](https://github.com/pohunekd/pohunek-companion/issues/303))
- Every error and status line in the main window has a dismiss control, reachable with the pointer and the keyboard. A dismissed host, board or layout line stays hidden while the same failure repeats and returns when the failure changes or comes back after a recovery. ([#339](https://github.com/pohunekd/pohunek-companion/issues/339))

### Changed

- The project filter is one button that names the selected project and opens a searchable list, so its height no longer grows with the number of projects. Typing narrows the list, Up, Down, Enter and Escape work in it, and Ctrl+P (Cmd+P on macOS) opens it from anywhere in the window. ([#340](https://github.com/pohunekd/pohunek-companion/issues/340))
- The companion is built against pohunek 0.49, and the setup screen's Install downloads pohunek v0.49.0. With a 0.49 daemon, the New session dialog keeps an agent available when its release is newer than tested within the same major version, instead of showing it as unsupported. ([#346](https://github.com/pohunekd/pohunek-companion/issues/346))

### Fixed

- The sidebar catches up at once when the daemon reports that it dropped events for a slow connection, instead of waiting for the next periodic refresh. ([#19](https://github.com/pohunekd/pohunek-companion/issues/19))

### Security

- Session titles, Work links, group names and board text drop every invisible Unicode format character, such as the soft hyphen and tag characters, so hidden text cannot sit inside a displayed name; a group name holding one is refused like a name with a control character. ([#308](https://github.com/pohunekd/pohunek-companion/issues/308))
- Session titles, Work links, group names and board text also drop the other invisible characters that render as nothing, such as the variation selectors, the Hangul fillers and U+2800 BRAILLE PATTERN BLANK; a presentation selector still keeps an emoji text or emoji presentation when it follows an emoji. ([#313](https://github.com/pohunekd/pohunek-companion/issues/313))
- A group name that sanitizes to an empty display is refused, and the session detail paths drop every character that renders as nothing, such as the Hangul filler and U+2800 BRAILLE PATTERN BLANK, while keeping spaces as they are. ([#325](https://github.com/pohunekd/pohunek-companion/issues/325))

## 0.1.10 - 2026-11-24

### Fixed

- The sub-session chip in a session row can be clicked again: the row stays put while the hover actions appear, and chips sit right after the session name. ([#255](https://github.com/pohunekd/pohunek-companion/issues/255))
- The changelog check refuses only a link to the fragment's own issue or pull request in the folded repository, so a link to another repository's issue with the same number is accepted. ([#259](https://github.com/pohunekd/pohunek-companion/issues/259))
- A click on a project or state chip in the sidebar is no longer lost when a session update arrives at the same moment. ([#287](https://github.com/pohunekd/pohunek-companion/issues/287))

## 0.1.9 - 2026-11-15

Pohunek Companion 0.1.9 makes busy hosts easier to read: sessions that other sessions start now sit under their parent, a parent tells you when something below it needs you, and the New session dialog knows about agent profiles and their launch options.

**What's new**

- **Sub-sessions fold under their parent.** A session started by another session, or tied to a manager session, is listed under that parent, which shows how many sub-sessions it has and expands them in place. The Sub-sessions chip puts every session back in its own place.
- **Attention rolls up to the parent.** A parent row shows "N need(s) you" when sub-sessions below it are waiting for you, folded or expanded, and those sub-sessions still show in Needs you and the tray. A parent flagged with `pohunek.attention.children=isolate` keeps its sub-sessions out of Needs you, the tray and that count.
- **Profile picker with options.** The New session dialog lists agent profiles by their display name and keeps profiles meant for agents or hidden behind a "Show all" chip. A profile's launch options show as rows of choices, prefilled from the profile or preset, with "Reset to defaults". The dialog remembers the agent and choices you last used per host and project, and sidebar rows show the chosen options as chips.

**Upgrading**

The isolation flag, profile display names and audiences, and launch options need pohunek 0.43.0; the setup screen's Install downloads it. The companion still works with pohunek 0.41 and 0.42 daemons: there it folds sub-sessions and shows the attention count, isolates nothing, and the dialog lists agents as before while still remembering your last agent.

**Full changelog**

### Added

- The New session dialog lists agent profiles by their display name, keeps profiles meant for agents or hidden behind a "Show all" chip, and shows a row of choices for each launch option a profile offers, remembering the agent and choices per host and project. Sidebar rows show the chosen options as chips; with a pohunek 0.42 daemon the dialog works as before. ([#242](https://github.com/pohunekd/pohunek-companion/issues/242))
- Sessions started by another session, or tied to a manager session by its `manager` key, are folded under that parent: the parent shows how many sub-sessions it has and expands them in place. A sub-session that needs you still shows in "Needs you", and the new Sub-sessions chip shows every session in its own place again. ([#243](https://github.com/pohunekd/pohunek-companion/issues/243))
- A parent row shows how many of its sub-sessions need you, folded or expanded. A session flagged with `pohunek.attention.children=isolate` keeps its sub-sessions out of Needs you, the tray and that count, on hosts whose pohunek daemon supports the flag (0.43 or later); their own rows still show their state. ([#244](https://github.com/pohunekd/pohunek-companion/issues/244))

### Changed

- The companion is built against pohunek 0.43, and the setup screen's Install downloads pohunek v0.43.0. It still works with pohunek 0.42 daemons; a 0.43 daemon additionally enables the flag that keeps a session's sub-sessions out of Needs you and the tray. ([#244](https://github.com/pohunekd/pohunek-companion/issues/244))

## 0.1.8 - 2026-11-12

### Changed

- The companion works with Pohunek 0.42 and keeps showing sessions that wait for you, whichever kind of wait the daemon reports. ([#245](https://github.com/pohunekd/pohunek-companion/issues/245))

## 0.1.7 - 2026-11-10

### Fixed

- The companion connects to Pohunek 0.41 daemons again, and the assistant dialog now uses the daemon's plugin-assistant context package. ([#235](https://github.com/pohunekd/pohunek-companion/issues/235))
