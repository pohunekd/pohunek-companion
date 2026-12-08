# Architecture

Authoritative design for Pohunek Companion. Change it deliberately, in the same
PR as the code that departs from it, and say so in the PR.

## Product

A narrow, always-available sidebar for the owner of a Pohunek daemon:

- every session with its live state (working, needs the owner, idle, ended);
- a layout the owner arranges by drag and drop: own groups and order;
- Pohunek Work context (linked issue/PR, role) and herd structure (manager,
  members, nesting) shown on the sessions;
- a tray icon that summarises which sessions need the owner and which sit idle,
  with a menu to jump to them;
- opening a session attaches to it in the owner's terminal;
- a standalone dialog creates a session in a chosen project (see Creating a
  session);
- what needs the owner on the manager board, as an attention surface only (see
  Manager board).

Non-goals: an embedded terminal, managing issues or PRs, editing herds or work
links, a replacement for the Pohunek web control center.

Targets: Linux (Wayland) and macOS. Small binary, fast compile, near-zero idle
CPU.

## Stack

- Rust, toolchain pinned in `rust-toolchain.toml`.
- Slint (winit backend, software renderer, no `accessibility` feature) for UI,
  drag and drop (`DragArea`/`DropArea`), and the tray (`SystemTrayIcon`:
  StatusNotifierItem on Linux, `NSStatusItem` on macOS). The Slint
  Royalty-free License requires attribution: the app shows an "About Slint"
  entry. Release profile: fat LTO, `opt-level = "s"`, `panic = "abort"`; the
  Linux release binary is 20.7 MB against a 25 MB target. See "Renderer and
  release profile" for the measurements behind the choice.
- `pohunek-client`, pinned to a Pohunek git tag, as the protocol dependency,
  and `pohunek-assistant` at the same tag for starting assistant sessions.

Alternatives considered: Qt via cxx-qt (most mature tray and DnD, heavy
deployment and build), GPUI with gpui-component (no tray, slow compile,
snapshot-pinned API), egui (fast, non-native look), Iced (no DnD or tray).
Qt + cxx-qt is the fallback if Slint fails the M0 spike on maturity, egui if
it fails on size or speed.

## Layout

```
crates/
  core/   no UI dependency: daemon connection and reconcile, session model,
          layout store, tray state derivation, config, attach launcher
  app/    Slint UI and tray; thin layer that maps core state to models
```

`core` is introduced with the first real logic; until then `app` is the only
crate.

## Data from Pohunek

All facts come from the public protocol (Pohunek `docs/public-api.md`):

- Seed with `session.list` and `notification.list`; keep current with one
  `subscribe` connection. On connect, reconnect, or a lagging stream, re-seed
  and reconcile, as the protocol requires.
- A `subscription_lagged` notice re-seeds at once: any channel, and a payload
  that does not decode included, because the notice stands for events the
  subscriber never saw. The notice is logged with `channel` and `skipped`; the
  re-seed line that follows carries the same fields and the outcome. The notice
  is never applied as a model event. A notice buffered behind a seed or a fetch
  makes the loop re-seed again, since that seed may predate the gap.
- The periodic re-seed is the fallback for daemons that do not send the
  notice: every `daemon.reseed_interval_secs` while connected, buffering events
  during the fetch and applying them after the seed, as on reconnect. It also
  covers a stream that stalls without a notice. A re-seed that corrects
  anything is logged at `warn`.
- A session's `agent_options` (option id to choice id, defaults included;
  events carry it) is shown as chips on the row's detail line: the choice ids
  only, sanitized and clipped, in option-id order, none for an empty map. The
  sidebar has no `host.inspect` inventory, so it shows no labels (owner
  decision D10).
- `agent_state`, `subagent_state`, and `background_state` events are applied
  only when their runtime identity matches the session snapshot and their
  revision is newer.
- Sessions are keyed by `(host, session_id)`. `host` is `local` for the local
  daemon and, for a remote one, the `target` of its `[[hosts]]` entry in
  `companion.toml` verbatim (a Pohunek host route as `pohunek --host` accepts
  it); it never comes from a display value. The local daemon is always
  followed; every configured remote host gets its own connection loop (seed,
  stream, re-seed timer, reconnect backoff) through
  `Client::connect_with_options`, and the overlay route is resolved again on
  every connection, never cached. A failure of one host never interrupts
  another. A target that names this machine, is empty, is `local`, or repeats
  another entry is refused at startup with a message naming the entry. The
  sidebar shows the union of every host's latest list; a remote row carries its
  host label (the configured `label`, else the `target`) on its detail line and
  offers no Open folder, because its path exists on the other machine.
- Hosts are also learned from the local daemon's `host.discover`
  (`HostDiscoverParams { force: false }`), asked at startup and every
  `daemon.discover_interval_secs`; the owner chose to connect every reachable
  one without configuration (#139 Q1: A). The target rule is the Pohunek CLI's
  host fan-out rule, rebuilt from `pohunek_client` items: only
  `reachable_daemon` records with an IP address and a peer id (else fqdn)
  qualify. The host key is `<overlay>:<identity selector>`, without the port;
  the route that is dialled (and handed to the attach command) is the key with
  the record's port, kept in a process-wide key-to-route table so layout
  positions survive a port change. The label is the record's name, else its
  fqdn, else the key, sanitized, and never enters a key or an argv. A
  configured `[[hosts]]` entry that names the same peer (its target, without
  `@port`, equals the key or the peer id, fqdn or name, bare or prefixed with
  the overlay) keeps its configured key and is not followed twice; without an
  explicit `@port` it dials the record's port. A
  `version_mismatch` peer is listed in the status line as incompatible, and
  `unreachable` and `candidate` peers are ignored. A peer that leaves the answer
  is treated like a lost host: its loop stops, its rows stay marked
  unreachable and its placements are kept. A failed discovery (no overlay
  configured, no local daemon) is logged once at `warn` per distinct cause and
  leaves local and configured hosts working.
- Pohunek Work metadata: `work.link.provider|kind|id|url|branch`, `work.role`,
  `work.rev`, and the legacy `link.*` family.
- Sub-session structure: the session's `spawned_by` (the session whose
  request created it), `work.role=manager`, and the `manager` metadata key
  (see "Sub-sessions"). A daemon herd record (Pohunek #1300-#1307) is not
  shipped and is not read.

## Layout model

Owner decisions of 2026-10-19 (epic #3):

- **Client-side state.** Group order, session order, collapse, views,
  filters and rules live in
  `$XDG_STATE_HOME/pohunek-companion/layout.toml` (`~/.local/state/...` when
  unset; `~/Library/Application Support/pohunek-companion/` on macOS unless an
  absolute `XDG_STATE_HOME` is set), keyed by `(host, session_id)`. Reordering
  and collapsing never touch session metadata: that would broadcast every drag
  to all clients and put one client's view into shared state.
  *Revised 2026-10-24 (decision on #216, option A):* the one fact that is
  shared is which group a session is in, held in its `companion.group`
  metadata (see "Shared groups"); moves and group edits write it.
- **Metadata drives placement.** A valid `companion.group` key places the
  session in the group of that name. Without the key, a local manual placement
  in the layout file applies (sessions that cannot carry the key), then the
  owner-defined rules, which map session metadata (project, `work.link.*`,
  `work.role`, agent, later herd) to a group so a new session lands there
  without a drag. A rule applies only while the key is absent and never writes
  it. Sessions that match no rule land in Inbox. A sub-session keeps its own
  placement; the fold only changes where it is shown (see "Sub-sessions").
- **Four views** over the same sessions: My groups (default, the only view
  that accepts drag and drop), By state, By project, and By Work item / herd.
  The derived views are read-only as views (no drag and drop, no group
  editing), but a session's context menu offers "Move to group", "New
  group..." and "Return to rule placement" in every view; they change the My
  groups layout and persist like a drag. The selected view survives a restart.
- **Needs you** is a separate section above all groups in every view. A session
  that needs the owner is lifted out temporarily and returns to its place when
  it no longer does.

Storage and reconciliation:

- The file has a format version (2; version 1 is still read and counts as
  migrated for no host) and `migrated_hosts`, the client host keys whose
  manual placements were written to metadata. Groups carry a stable id, a name, and a
  fractional sort key; items carry the session key, a group id, and a sort
  key, so a move rewrites exactly one item. Sort keys are short lowercase
  strings that order lexicographically, so repeated inserts between the same
  two neighbours never run out of precision.
- Inbox always exists (created on first start) and is first by default.
  Sessions the layout does not know are appended to the end of Inbox in list
  order. Every seeded `LiveUpdate::Sessions` list is one host's full current
  set, so a session of that host missing from it is pruned, which also covers
  sessions removed while the companion was disconnected. Pruning is per host:
  a list seeded from host H reconciles only H's keys, and a host that is
  disconnected or has never been seeded prunes nothing, so a lost host keeps
  its placements. Resume keeps the session id and therefore the position; a fork
  is a new session that copies its source's metadata, so it lands in its
  parent's group.
- Writes are atomic (temporary file in the same directory, then rename), the
  directory is `0700` and the file `0600`, and a write happens only when the
  content changed.
- An unreadable or invalid file is shown as an error in the window and is
  never overwritten; the app runs with an unsaved Inbox-only layout until the
  next start.
- An item is a session. A parent and its sub-sessions are not a block: each
  keeps its own item, and a drag moves only the dragged row.
- A drag across groups, "Move to group" and "New group..." with a move write
  `companion.group` (the target group's name, `Inbox` for Inbox) to the
  session first and store the sort key of the drop position once the daemon
  accepted it; the key is then the record, so the item's `manual` flag stays
  clear. A drag inside a group writes nothing and rewrites that item's sort
  key only; it sets `manual = true` only for a session without a key, which
  placement rules must respect. The drop is addressed by session key, so a
  daemon update during a drag cannot lose it. "Return to rule placement"
  removes the key (`null`) and hands the session to the rules.
- Group operations: create appends after the last group (no write), collapse
  changes that group's field, a header drag rewrites its sort key. Rename
  writes the new name to every member session on every host and renames the
  group here only when every write that could be sent succeeded; delete
  writes `Inbox` the same way and then appends the group's sessions to the end
  of Inbox. Members are the sessions whose key folds to the group's name plus
  the ones the group holds locally without a key. A member on an unreachable
  host is not written and counts as not updated; the owner sees one line
  through the layout error line (how many of how many sessions, the first
  failure's host and reason), and repeating the rename writes only to the
  sessions that still carry the old name. There is no retry queue. Renaming
  into the name of a learned group merges it. Names are trimmed, non-empty,
  within `layout.group_name_max_bytes`, free of control characters, and unique
  among created groups ignoring case (placement rules select a group by name);
  Inbox cannot be renamed or deleted. A collapsed group keeps its sessions
  that need the owner in the Needs-you section.
- Drag never changes herd or Work state: no herd add/remove, no work relinking.
- **A session created from a row's menu** starts in that row's group. The
  dialog is a separate process, so the sidebar passes the group id as
  `new-session --group <id>`. At submit the dialog reads `layout.toml`
  read-only, resolves the id to the group's name and, for any group but
  Inbox, puts `companion.group` into the `session.new` metadata. An unknown id,
  Inbox, an unreadable file or a name no value can hold sends no key (the last
  two are logged). The session therefore shows in that group on every client
  as soon as it is listed. Without `--group` (tray, sidebar button,
  standalone command) no key is sent.

### Sub-sessions

Decided on #243 and #244 (owner decisions of 2026-11-11 on the session
inheritance design, Pohunek epic #2167): sub-sessions are hidden under their
parent by default, with a toggle.

- **Parent.** In this order: a `work.role=manager` session is always a root,
  so a nested manager is never folded into the coordinator that spawned it;
  else the session its `spawned_by` names, on the same host (matched by
  session id only: a worker keeps the daemon id it was launched by); else the
  one `work.role=manager` session of the same host whose `manager` value
  equals the session's (the fallback for sessions created outside their
  manager's session); else none. A session whose spawner is gone (removed,
  or on another host) is an orphan and shows as a root. Two manager sessions
  of one host with the same `manager` value give that value no parent, logged
  once at `warn`. A `spawned_by` cycle makes each of its sessions a root. The
  rules live in `crates/core/src/sub_sessions.rs`.
- **Fold.** The Sub-sessions chip (after the state chips, stored per view in
  the view's filter as `show_sub_sessions`, off by default) selects the
  display. Off: a sub-session is shown only under its parent, in the section
  that shows the parent, whatever group holds the sub-session; the parent row shows
  "N sub-sessions" (direct ones), and that control expands and collapses them
  in place, indented by depth. The row body still attaches. The expanded
  parents are kept while the app runs and never written. On: every session is
  in its own place, and parents still show their count.
- **Needs you and filters.** The fold runs on what is displayed, after the
  Needs-you lift and the filter. A folded sub-session that needs the owner is
  in Needs you and counts in the tray like any session, and is not shown a
  second time under its parent. A sub-session whose parent is not shown in a
  group section (the parent is in Needs you, or the filter hides it, for
  example an ended parent under the default state filter) is shown in its own
  place. Rows in Needs you show their count but no expand control.
- **Attention mark.** A row shows "N need you" when N sessions below it in
  this tree, at any depth and through `spawned_by` or the `manager` fallback,
  need the owner and are not isolated (below). The mark is computed from
  every session, not from what the filter shows, so it stays folded,
  expanded, with the Sub-sessions chip on or off, and on a row in Needs you.
  The sessions themselves stay in Needs you and the tray.
- **Attention isolation.** A session whose metadata holds
  `pohunek.attention.children=isolate` (exactly that value) keeps the
  attention of its descendants from the owner. The rule is the daemon's
  (`crates/daemon/src/session/attention_isolation.rs` in Pohunek): walk
  `spawned_by` upward from a session, skipping the session itself; the
  nearest flagged ancestor isolates it; an ancestor missing from the host's
  sessions ends the walk (not isolated), and so does a session seen twice.
  Only `spawned_by` counts, never the `manager` fallback: the daemon still
  notifies for a worker tied to a flagged manager only by its `manager` key,
  so the companion keeps it in Needs you too. An isolated session is never
  lifted into Needs you (the By state view shows a blocked isolated session
  in a Needs owner section), counts in no tray number or entry, and marks no
  ancestor; its own row keeps its state label. The walk lives in
  `crates/core/src/attention_isolation.rs`.
- **Isolation capability.** Each host loop reads
  `session_attention_isolation_supported` with `host.inspect`
  (`skip_runtime_probes`, so no agent runtime is probed) once per connection,
  after subscribing and before the seed; a daemon upgrade always reconnects,
  so the value is never stale. A daemon that predates the flag (Pohunek 0.42)
  stores the key and ignores it, so nothing is isolated on that host. A failed
  read logs one `warn`, adds "isolation unknown for <host>" to the status
  line, and leaves isolation off for that connection: more attention, never
  less.
- **Why the companion walks.** The daemon reports its result as
  `attention_isolated_by` on `session.list` only; events and
  `session.inspect` never carry it, and the store keeps whatever the latest
  event sent, so the field would vanish on the next `session_updated`. The
  companion therefore walks the rows of one host after every change
  (metadata and `spawned_by` come with every event). On each seed from a
  daemon with the capability it compares the daemon's annotation with its own
  walk and logs one `warn` with the number of disagreeing sessions (no
  session ids or values).
- **Search.** While the filter searches (query, project or host) nothing is
  folded, so every match shows. A state-only filter keeps the fold.
- **Sections.** A section that only the fold emptied (for example a group
  that holds only workers) is hidden while folded; a group that is empty
  anyway keeps showing. Group bookkeeping (learned groups, collapsed
  sections, placement rules) always sees every session.
- **Drag and drop.** A sub-session shown under its parent usually belongs to
  another group, so it is neither dragged nor a drop anchor; "Move to group"
  in its context menu still works.

### Shared groups

Decided on #216 (option A) and implemented in #217 to #219; the Android
companion implements the same semantics. This subsection states the read side
(#217), the writes and the migration (#218), the not-shared marker and the
new-session key (#219), and the known limitation.

- **Key and value.** Group membership is the session metadata key
  `companion.group`; its value is the group's display name. No other key is
  added. The value is trimmed; a value that is empty, longer than
  `layout.group_name_max_bytes` UTF-8 bytes (default 64, at most the daemon's
  4096) or that contains a control or invisible format (Unicode Cf) character is
  treated as absent and logged once at `warn` with the host, session id and
  reason, never the value. A valid value is shown through `badge::sanitize`.
  The rules live in `crates/core/src/group_key.rs`.
- **Merging.** Names merge ignoring case across all sessions of all hosts.
  The value `Inbox` (ignoring case) means the owner put the session in Inbox;
  a missing key means the session is unplaced.
- **Precedence.** A valid key places the session. With no key, a local
  `manual` placement places it. With neither, the first matching rule places
  it, else Inbox. When a session carries a valid key its local `manual` flag
  is cleared, so removing the key later returns it to the rules or Inbox
  instead of a stale local group. Rules never write the key, so two desktops
  with different rules never fight over it.
- **Learned groups.** Each group has an origin, `created` (by the owner on this
  client or by a rule) or `learned`, and only a learned one is written to the
  file. A valid key naming a group this client does not have
  appends a learned group after the last group. A learned group with no member
  is dropped once every host is seeded; a created group stays until the owner
  deletes it, even when empty. When another client renames a group, this
  client's created group with the old name stays, empty, until deleted.
- **Order.** Session order inside a group is per client. A session that
  arrives in a group without a local position (a new session, a session moved
  by another client, one that got its key from the CLI) goes to that group's
  end.
- **Concurrency.** The daemon applies each metadata patch under its sessions
  lock, so the last write wins per key. A client re-derives membership from
  the next `session_updated` event, and the periodic re-seed corrects a missed
  event; there is no membership state of its own to reconcile.
- **Writes.** The operations above call `session.set_metadata` with
  `{"companion.group": "<name>"}` (`null` removes the key) one session at a
  time, from the layout worker thread and never while holding the layout lock
  (`crates/core/src/group_write.rs`, `crates/app/src/group_edit.rs`). A row
  changes group when the daemon's `session_updated` event or the call's
  result arrives, not before. Sessions known to be external are never sent a
  request.
- **Sessions that cannot carry the key.** A refusal that says so (an external
  session, a runtime that is not launchable on the host, a daemon without the
  method) keeps the move as a local manual placement and puts the session in
  an in-memory `not_shared` set of the layout store. Any other failure leaves
  the session where it is and is reported.
- **Migration.** After a host's first seed of a connection, the manual
  placements of that host's sessions that have no key (an unusable value
  counts as a key) are written: the group's name, or `Inbox` for a manual
  item in Inbox. A refusal as above marks the session as not shared and is
  not retried; a failed write keeps the local placement and is retried at the
  host's next connection. The host goes into `migrated_hosts` only when every
  candidate was written or refused. Rule-placed items are not migrated.
- **Not-shared marker.** A session is not shared when it is external or in the
  store's `not_shared` set. Its row shows a small "local" marker and its
  details a "Group: only on this computer" line.
- **New sessions and forks.** A session created from a group other than Inbox
  gets `companion.group` in the `session.new` metadata; a fork copies its
  source's metadata and so lands in its parent's group.
- **Known limitation.** At v0.35.2, `session.set_metadata` is persisted only
  for sessions with a native reference (zajca/pohunek#1556). A group written
  to a plain shell, or to an agent session before it reports its native id,
  may be lost on a daemon restart; the session then shows by the precedence
  above. Nothing in the companion works around it.

## Setup screen

While the local daemon has never answered in this process and no host lists
sessions, the window shows a setup screen over the list (`SetupPanel`,
`crates/app/src/setup.rs`, derivation in `crates/core/src/setup.rs`). It is
driven by the local connection loop: every `Reconnecting` update triggers one
probe on a worker thread, so probes follow the reconnect backoff and there is
no timer of their own. The probe finds the `pohunek` CLI (`pohunek_bin`, then
`~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`) and reads
`pohunek service status --json`. `derive` maps the facts to one state:

| State | Screen |
| --- | --- |
| CLI not found | "Install Pohunek" on Linux x86_64 (release archive) and on macOS 14+ with Homebrew (`brew install`); manual steps on macOS without Homebrew; "platform not supported" with the install guide link elsewhere |
| service not installed | "Install service" |
| installed, daemon not running | "Start service" when `pohunek service --help` lists `start`, else the job name to start by hand |
| job running, daemon silent | the connection error |
| interrupted install or upgrade | pointer to `pohunek service status` |
| `version_mismatch`, `daemon_protocol_too_old` | the daemon's message and the companion's `pohunek-client` version and protocol range |

An action is two clicks. The first runs the read-only `pohunek service check
--json` and shows the exact command and what it touches; a refused check shows
its error and leaves Run disabled. Run executes one fixed argv
(`service install` or `service start`, with `--json`), bounded by
`setup.action_timeout_secs`, and shows the CLI's error code and message, cleaned
and clipped to `setup.message_max_chars`, or "finished". `integration install`,
`--accept-runtime-loss`, `--stop-sessions` and `--purge` have no representation
in `SetupAction`. When the daemon answers, `LiveUpdate::Connected` closes the
screen. After the first connection a later outage keeps the list and the
status line, as before. A remote host that lists sessions keeps the list
visible. Remote hosts never use this screen.

### Installing Pohunek

`SetupAction::InstallRelease` (Linux x86_64) and `BrewInstall` (macOS) are
offered from the CLI-missing state; the machine's `InstallPlan` comes from
`plan_for_host` (`crates/core/src/install.rs`). The version is the git tag of
`pohunek-client` in `Cargo.lock`, read by `crates/core/build.rs`, never
"latest". The first click of the Linux install runs everything that does not
touch the machine, in a fresh 0700 directory below the state directory (it is
on disk and not `noexec`, unlike `/tmp` on hardened systems), removed on every
path by a drop guard:

1. download `pohunek-daemon-<version>-x86_64-unknown-linux-gnu.tar.gz` and its
   `.sha256` from `<setup.release_base_url>/<tag>/` with `ureq` (rustls and the
   bundled webpki roots); `https` only, redirects capped, bodies capped by
   `setup.download_max_mib`, `http` accepted only for a loopback base URL;
2. parse the checksum file (exactly `<64 hex>  <archive name>`) and compare it
   with the archive's sha256; any difference refuses the install;
3. `gh attestation verify <archive> --repo zajca/pohunek` when `gh` is on the
   machine and signed in (a failure refuses; otherwise the screen says "not
   checked" and why);
4. unpack with `flate2` and `tar`, entry by entry: only regular files and
   directories below the archive's single root directory with plain path
   components, exclusive file creation, modes reduced to 0755 or 0644, and caps
   on entries and unpacked size;
5. run the unpacked `pohunek service check --json` and show its plan.

Run then executes the archive's `packaging/install-daemon.sh` with no
argument (never `--accept-runtime-loss`), which installs under `~/.local` and
starts the login service; the screen then follows the normal detection to the
list. `pohunek assistant setup` and `pohunek integration install` are named in
text and never run. The macOS action runs `brew install
zajca/pohunek/pohunek`; the formula's current release can be newer than the
pinned tag, and the screen says so. The service step is the existing "Install
service" action.

## Tray states

| State | Rule |
| --- | --- |
| Needs owner | open attention notification (`agent_blocked`, `approval_required`), or `activity = blocked` as a fallback |
| Working | `activity = working`, or `idle` while subagents or background tasks still run |
| Idle | `idle` with no subagent or background work for longer than the configured threshold |
| Runtime problem | runtime state `conflict` or `incompatible` (not running as far as the daemon can tell, not lost); wins over activity and attention. `reconnecting` stays with its activity |
| Ended / lost | `stopped`, `done`, `failed`, or `session_runtime_lost` |
| (not counted) | the session's attention is isolated by a flagged ancestor (see Sub-sessions), whatever its state |

The icon is the Pohunek herder figure in the colour of the most urgent state,
with a badge digit for the count of sessions needing the owner; the menu lists
them and attaches on click. Icon files derive from `assets/pohunek-icon-master.svg`
(`scripts/build-icons`, origin and licence in `assets/README.md`). Runtime problem, Ended and
no-agent-state sessions never count in the tray, and neither does a session
whose attention a flagged ancestor isolates. The state filter shows a
"Problem" chip while some session is in that state, and the row's detail line
adds the runtime state and its `loss_reason`. The tray is a passive summary:
desktop notifications stay with Pohunek's own notification command.

Each followed host has its own connection state: connected, reconnecting
(attempt and reason), or refused with a typed protocol error such as
`version_mismatch` or `daemon_protocol_too_old` (shown with the daemon's
message). The window status area gives every host that is not connected its
own line with the host's label and reason; the local host keeps its own
wording. Each line has a dismiss control: a dismissed line stays hidden while
the same failure repeats (a growing attempt count is not a new failure) and
returns after a different failure, or after a reconnect followed by a failure.
Dismissals live in memory only, and neither the row dimming nor the Hosts
dropdown follows them. A remote host
that is not connected keeps its rows with their last-known facts: the rows are
dimmed, say "host unreachable" on the detail line, offer no attach or row
action, and are not updated until the host's next seed. An outage does not
imply the sessions stopped, so they are never shown as ended. Unreachable-host
rows never count in the tray and its menu; the tooltip adds "N hosts
unreachable". A tray entry of a remote session carries its host label. The
local daemon's outage keeps the offline tray and unmarked rows.

A small "Hosts" button at the end of the view chip row opens a dropdown: "All
hosts", then every followed host with its connection state (connected or
unreachable). Picking a host narrows every view to that host's sessions. The
selection is part of the per-view filter stored in `layout.toml` (`host`, the
host's target), like the project and states. The button is absent while only the
local host is followed and no host is selected.

The project filter is one button under the view chips, so its height does not
depend on the number of projects. It names the selected project ("All
projects" while none is selected; drawn like a selected chip otherwise) and
opens a list over the sidebar: a search field in the button's place and the
entries under it. "All projects" and "No project" lead the list and stay
listed whatever is typed; the projects of the selected host follow by label,
each with the number of sessions in the shown states that it selects,
sub-sessions included. A count therefore counts sessions, not rows, so "All
projects" can show a larger number than the rows listed while sub-sessions are
folded. Typing narrows the
projects with the dialogs' fuzzy match, Up and Down move the highlight, Enter
picks, and Escape, Tab or a click outside closes the list without a change.
Ctrl+P (Cmd+P on macOS) opens it from anywhere in the window, as do Enter,
Space and Down on the focused button; focus returns to the button when the
list closes. Picking the selected entry again keeps it selected. The list
shows at most `Theme.project-list-max-rows` rows, never reaches below the
window, and scrolls; a name its row elides is shown in full under the list
while that row is highlighted or hovered. The selection is stored per view
(`project_label`, `no_project`).

## Creating a session

Creating, renaming, stopping and removing a session are the companion's only
mutations of daemon state (see "Renaming a session" and "Stopping or removing
a session"). Creation runs
from `pohunek-companion new-session [--host <target>] [--project <id>]
[--group <id>]`, a subcommand of the
same binary that runs as its own process: `slint::set_xdg_app_id` is per
process, so the dialog sets the app id `pohunek-companion-new-session` and a
compositor rule can float it apart from the sidebar. It creates no tray icon
and does not follow the session stream.

- The Host select at the top offers Local, then every `[[hosts]]` entry, then
  every peer the local daemon discovers (the sidebar's labels). The window and
  the Local choices never wait for discovery. The sidebar passes the hosts it
  already follows (targets, labels, routes, and why a peer is unpickable) as
  `--known-hosts <json>`; the dialog lists them at once and registers their
  routes. Without it (a standalone launch, or a sidebar whose first discovery
  has not answered) the dialog asks `host.discover` itself in the background
  with the same derivation as the sidebar (`discovery::plan`, shared core
  code), shows "Looking for other hosts..." under the select, and fills it when
  the answer arrives; a peer that is this machine is left out. A remote host's
  choices load only after its route is registered, so picking a remote host
  early waits for discovery, never Local. A `version_mismatch` peer is listed
  but cannot be picked, with a note naming the protocol version, like an
  unlaunchable agent. A failed discovery is logged and leaves Local and the
  configured hosts. `--host <target>` preselects `local`, a configured target
  or a discovered key; a target not listed yet is shown as a pending entry and
  selected once discovery lists it, unless the owner picked another host
  meanwhile. An unknown target or an incompatible peer shows its message in
  the window, loads Local, and keeps Create disabled until a host is chosen.
  Choosing a host reloads the choices from that host's daemon and keeps
  the project and agent when the host has them; a host that cannot be reached
  shows its error and leaves Create disabled. `session.new` goes to the chosen
  host, and "New session in ..." on a remote row passes the row's host key
  with its group, so the group's metadata is created on that host.
- Choices come from `project.list` (projects) and `host.inspect` (agents) of
  the chosen host. The projects are shown as soon as `project.list` answers;
  the agents follow when `host.inspect` does, which can take seconds on a
  daemon with many agent runtimes. The dialog logs `window shown`, `hosts
  listed`, `projects loaded` and `choices loaded` with `elapsed_ms` since the
  process entered the dialog. An
  agent is offered when its runtime is `available` and `supported` is not
  `false`.
- **Profiles in the picker** (`crates/core/src/profile_options.rs`). The
  agent select shows each profile's sanitized `display_name`, else the agent
  name; the agent name is what `session.new` receives. It lists profiles whose
  `audience` is `owner` or absent; `agent`, `hidden` and any value this build
  does not know appear only with the "Show all" chip, which is offered while
  some profile is held back. The agent already selected (a template's agent,
  a remembered agent, the agent kept across a host switch) is always listed.
  Launchable agents stay first, in the daemon's order. The assistant dialog
  applies the same filter and labels to its agent list.
- **Launch options.** When the host reports
  `session_new_agent_options_supported` and the selected profile reports
  `options` (a preset reports its parent's options with its own choices as
  defaults; a locked preset, a bare runtime and a profile without options
  report none), the dialog shows one chip row per option in the reported
  order, prefilled with each option's default. A choice the host reports as
  unavailable is disabled and its reason is shown under the row
  (`runtime_too_old` with its `min_runtime`, `runtime_version_unknown`, or a
  generic sentence for a reason this build does not know). Switching the
  agent rebuilds the rows; "Reset to defaults" sets every row back to its
  default. The daemon checks the runtime floor of every resolved choice,
  defaults included (`check_option_floors` over the full selection), so
  Create is disabled while an option's chosen choice is unavailable, naming
  the option and the reason. `agent_options` carries only the non-default
  choices that the host's current report still offers as available; the
  daemon fills the defaults and records them, so the session is the same and
  request fingerprints without options keep matching. Against a daemon
  without the capability (Pohunek 0.42) the picker shows every profile as
  owner (the field is absent), no option rows, and no `agent_options` is
  sent. The assistant dialog has no option rows: `pohunek assistant` launches
  take no options.
- **Remembered choices** (`crates/core/src/remembered.rs`). After a create
  succeeds (attached or not), the dialog records the host, project, agent
  and the non-default choices it sent in `new-session.toml` in the state
  directory of `layout.toml`, written atomically (directory 0700, file 0600)
  and only when the entry changes; the file is read again before the write,
  so a second dialog's entry is kept. Only the dialog writes this file; the
  sidebar, which writes `layout.toml`, never does. When the agents of a host
  load, and when the owner picks a project, the dialog preselects the
  remembered agent of that host and project when the host lists it as
  launchable (under any audience) and applies each remembered choice the
  current options still offer as available; the rest are dropped and only
  their count is logged. An agent kept across a host switch and a template's
  agent win over the remembered one. An unreadable or invalid file is shown
  as an error line in the dialog, is never overwritten, and the dialog works
  without it.
- The form becomes one `session.new` (`Client::session_new`): the chosen
  project and agent, the trimmed name and prompt (empty means omitted), and
  `cols`/`rows` from `[new_session]` in `companion.toml`. The daemon picks the
  working directory from the project.
- `session.new` has no idempotency key, so the request is sent once and never
  resent. A typed daemon error is shown with the daemon's message and the form
  stays editable. A failure before the request left (socket unavailable, no
  connection) is shown as is. Any other failure, a timeout included, leaves
  the outcome unknown: the dialog says so, and Create stays disabled until the
  window is reopened, after the owner checked the sidebar.
- Log lines carry the session id and the error code, never the name or prompt.

## Renaming a session

The session row's context menu has "Rename...". It opens a name editor in the
sidebar prefilled with the current name (empty when the session shows its id).
Accepting sends one `session.rename`: the trimmed text is the name, blank
clears it so the row falls back to the session id. The editor keeps no local
copy of the result: the row changes when the daemon's session event arrives. A
daemon refusal (for example an external read-only session or a control
character) or a failure to reach the daemon is shown in the window as
"Cannot rename <id>: <message>" and nothing changes. Log lines carry the
session id and the error code, never the name. For a remote session the call
goes to the daemon of the session's host and the message reads "Cannot rename
<id> on <host>: <message>", with the host's label (else its target).

## Stopping or removing a session

The session row's context menu has "Stop..." and "Remove...". An entry is
shown only when the daemon's own rule allows it for the session
(`SessionInfo::can_stop`, `SessionInfo::can_remove`): an external read-only
session or an ended session (no Stop) gets no entry. A `conflict` runtime
offers Stop and Remove and an `incompatible` one offers Remove, although the
client rule refuses them: the daemon is authoritative and refuses the records
it cannot retire. For such a session the modal says the daemon may refuse and
shows its message and `recover` hint. Choosing one opens a modal inside the sidebar
window: a dimmed backdrop over the whole window that swallows pointer and
scroll input (the list behind stays inert) and a centred card. It is an
overlay component rather than a `PopupWindow`, which gives full control of
the backdrop, focus and keys. A click on the backdrop cancels. It names the
session and the consequence: stop ends the agent and keeps the session in the
list as ended; remove deletes it from the daemon (stopped first if live)
together with any worktree checkout Pohunek created for it. The modal starts
on Cancel: Enter and Escape cancel, Tab or the
Right arrow moves the selection to the destructive button (Left returns to
Cancel), and only then Enter (or a click) sends one `session.stop` or
`session.remove`. The sidebar performs the call itself and closes the modal
when it succeeds without anything to report.

Removal first sends `session.remove`. When the daemon refuses it with
`runtime_supervision_ambiguous` (it cannot confirm that processes of the
session's runtime ended, for example because they have an unreadable
environment) the same modal shows the refusal as "Cannot remove <id>:
<message>" and turns into the "Remove anyway" step, again starting on Cancel,
that says in plain words that the daemon cannot confirm the processes ended,
that they are not signalled and may keep running unsupervised after the
session, its logs and its worktree are deleted. Only confirming it sends
`session.remove_accepting_unconfirmed` for that one session; the consent is
never remembered and the safe call is always tried first. After that removal
the modal stays open with the accepted processes (pid and command name) from
the result and a Close button. Any other refusal is shown in the modal,
which stays open (Cancel closes it, the destructive button retries). Both
calls run on a connection whose request timeout is
`daemon.session_action_timeout_ms`, because they wait for the runtime to end
and be swept. The row changes, and the layout store drops a removed session,
when the daemon's session events arrive. A request that exceeded the timeout
has an unknown outcome and may still complete in the daemon. A removal that
could not delete worktree checkouts is reported with their count in the
modal. Log lines carry the session id and the error code.

Stop and remove work on a remote session as on a local one, against the daemon
of the session's host (`Client::connect_with_options` with the session-action
timeout). The modal names the host ("Remove <name> on <host>?"), the remove
consequence adds that the worktree checkout is deleted on that host, and errors
read "Cannot remove <id> on <host>: <message>".

## Row action icons

While the pointer is on a row, small monochrome icons appear at its right
edge, each with a tooltip: Open folder, Open link, Stop and Remove. They are
shown on hover only (the sidebar has no keyboard-selected row, so the context
menu is the keyboard route); each also has a context-menu entry. Stop and
Remove use the confirmation flow above and appear under the same
`can_stop`/`can_remove` rules.

- **Open folder:** the session's `worktree_path` when it has one, else its
  `cwd`; offered only when the path is absolute and an existing directory,
  and checked again when clicked.
- **Open link:** `work.link.url`, else the legacy `link.url`; offered only for
  an `http` or `https` URL with a host and no whitespace or control
  characters. Session metadata is untrusted, so any other value is never
  offered or opened.
- **Opener:** `open_command` in `companion.toml`, an argv template whose only
  placeholder is `{target}` (default `xdg-open` on Linux, `open` on macOS).
  The target is one argv element; no shell is involved. A failure to start
  the opener, or an early failed exit, is shown in the window.

## Window placement

A Wayland client cannot position itself or stay on top. The sidebar position
comes from compositor window rules (documented per compositor in
`docs/`); layer-shell is out of scope for v1. On macOS the app positions its
window itself. The sidebar process runs as an accessory app without a Dock
icon: it sets winit's `ActivationPolicy::Accessory` through Slint's
`BackendSelector::with_winit_event_loop_builder` (`select_accessory_backend`
in `crates/app/src/main.rs`, macOS only). `LSUIElement` is not used because
it would also apply to the dialog, which is the same executable. The bundle is
built by `packaging/macos/build-app-bundle` and ad-hoc signed by
`packaging/macos/sign`. A Linux tray
needs a StatusNotifierItem host (a bar with a tray module; on GNOME the
AppIndicator extension).

The new-session dialog is a separate process (`pohunek-companion new-session`)
with its own `app_id`, started by the sidebar's "+ New session" control, the
tray's "New session..." entry, or a desktop keybinding; it outlives the sidebar.
The assistant dialog (`pohunek-companion assistant`) is started the same way.

## Starting an assistant session

`pohunek-companion assistant [--host <target>] [--project <id>] [--intent
<intent>] [--known-hosts <json>]` is a second dialog, its own process with the
app id `pohunek-companion-assistant` and no tray icon, started by the
sidebar's "+ Assistant" control, the tray's "Assistant..." entry, the desktop
entry's `assistant` action, or a keybinding. It is a separate window rather
than a mode of New session because its fields differ (intent, a multi-line
request, no name, template or branch) and a mode switch would hide half of
New session's form. The Slint controls both dialogs share live in
`ui/dialog_fields.slint`, and the assistant dialog reuses New session's host
handling (known hosts, discovery, `--host` resolution, per-host choices).

- The launch is `pohunek-assistant`'s: it picks the agent (the host's
  `pohunek-assistant` profile, then `codex`, `claude`, `hermes`), materializes
  the knowledge bundle and a redacted live snapshot (on the host itself for a
  remote launch), composes the prompt, and calls `session.new`. The companion
  runs `prepare_with_options` and `start_prepared_with_options` so that a
  failure before `session.new` (nothing exists) is told apart from one after
  it (unconfirmed, never resent), as in New session.
- Fields: Host (as in New session), Project (a remote host needs one, which
  the library requires), Intent chips (help, setup, project, update, debug),
  Agent (Automatic, or an assistant-capable runtime of the chosen host:
  launchable and not shell-backed), and a multi-line Request. Enter starts
  everywhere except in the request, where Ctrl+Enter does. The request field
  has the focus on open.
- A refusal (`no_capable_agent`, `bundle_unavailable`, an unreachable host)
  shows the daemon's message and recovery hint in the window. A host with no
  capable agent does not disable Start: the launch reports it with the hint.
  A remote launch asks for no confirmation; the dialog is the confirmation.
- After `session.new` the session reaches the sidebar through the event
  stream, and the dialog attaches to it with `attach_command` when "Attach
  after starting" is checked (initially `new_session.attach_after_create`), the
  same way New session does. `new_session.cols`, `rows` and `create_timeout_ms`
  apply.

## Attach

Opening a session launches the owner's terminal through a configured command
template (`attach_command`, argv mode, no shell interpolation of session data)
or, on macOS, a terminal app. The binary resolution and macOS edge cases follow
the existing pohunek-work native GUI (`native/crates/gui/src/attach.rs`,
`bin_resolver.rs`).

## Manager board

The companion can show what needs the owner on one manager board (its "Needs
you" list) and answer simple questions there. It stays an attention surface,
per the Non-goals: it never creates, edits or closes issues or PRs, and
anything it cannot answer is opened on the board.

- **Config:** an optional `[board]` section in `companion.toml` (`BoardConfig`
  in `crates/core/src/config.rs` documents every key). `url` is the board's
  owner listener, `https`, or `http` only to a loopback host (the same rule as
  `setup.release_base_url`); `name` labels the board; exactly one of
  `token_file` (the absolute path of the token file) and `token_store =
  "keyring"` (the OS keyring) says where the device token lives, and both or
  neither fails at startup naming the two keys. `request_timeout_ms`,
  `poll_interval_secs`, `needs_max_items`, `text_max_chars` and
  `response_max_kib` are optional
  tunables with documented defaults. An invalid value fails at startup naming
  the key. Without a `[board]` section the companion makes no board request.
- **Device token:** the owner creates it on the board with the single scope
  `answer` (which includes `read`); the companion never creates tokens. In
  memory it is a `DeviceToken` (`crates/core/src/board_token.rs`): visible
  ASCII only, so it cannot split an HTTP header, with a redacted `Debug` and
  no `Display` or `Serialize`. It never reaches a log line, an error message,
  the UI, or argv.
- **Token storage:** two stores, chosen by the config (`TokenLocation` in
  `crates/core/src/board_token.rs`). `pohunek-companion board token set`
  reads one line from stdin (never from argv) and writes the configured store;
  `board token status` reports stored or not stored, never the value; `board
  token clear` removes it. The board client reads the token from the same
  store.
  - *File* (`token_file`): the token on one line. It is used only when it is a
    regular file (not a symlink) owned by the current user with mode 0600 or
    stricter; the checks run on the opened descriptor. `set` writes it through
    an exclusively created 0600 temporary file renamed into place; `clear`
    removes the file. Headless machines and every `scripts/ui-agent` run use
    this store (the script refuses a `token_store` in its extra config).
  - *OS keyring* (`token_store = "keyring"`, `crates/core/src/board_keyring.rs`):
    one entry with the service `pohunek-companion` and the board `name` as the
    account, in the Secret Service on Linux (`keyring-core` with
    `zbus-secret-service-keyring-store` on the zbus that the tray already
    uses, encrypted session with pure-Rust crypto, no OpenSSL or libdbus) and
    in the login Keychain on macOS (`apple-native-keyring-store`). The
    companion looks up only its own service, never the board client's or
    another program's entries, and refuses to read when more than one item
    matches its service and account. The Secret Service has no per-application
    access control, so an item another program deliberately writes under the
    companion's service and account cannot be told apart. A missing, locked
    or failing keyring is an error with the store's reason; the companion
    never falls back to a file. Keyring errors are mapped to the companion's
    own type at the boundary, because some keyring-core errors carry the
    stored bytes.
- **Owner API client:** `BoardClient` (`crates/core/src/board_client.rs`)
  speaks owner API v2 over `ureq` with `board.request_timeout_ms`, redirects
  refused (the token reaches only `board.url`), and bodies capped at
  `board.response_max_kib`. Every request carries `Authorization: Bearer
  <token>`. Failures are typed (`BoardError`): `Unreachable` with the reason,
  `Unauthorized` (401), `Forbidden` (403), `VersionMismatch` naming both
  ranges, and `Protocol` for anything else the client does not expect.
- **Endpoints:** `GET /api/versions` is the version gate: the `owner` range
  must contain 2. It runs before the first read and again after any failure.
  `GET /api/v2/collections/needs` reads the Needs you list with
  `If-None-Match` of the last `ETag`; a 304 keeps the last list.
- **Needs you rows:** hand-written serde types (`crates/core/src/board_needs.rs`)
  read only the fields the companion uses and ignore unknown ones: item
  `type`, `id`, `order`, `etag`; a question's `id`, `title`, `body`,
  `manager`, `grant_scope` and `schema.fields`; a request's `title`. A
  question id must match `^q-[0-9a-f]+$`; a row that fails that or does not
  parse is dropped and logged. Rows are sorted by `order` and cut to
  `board.needs_max_items`. Board text is shown only through `inert_line`
  (control and invisible format characters removed, clipped to
  `board.text_max_chars`).
- **Answerable rule:** the companion answers a row itself only when it is a
  question without `grant_scope` (answering a grant creates a delegation)
  whose fields, at least one, are all a `choice` with `multiple: false`, a
  `boolean`, or a `text` with `multiline: false`. A field type or item type
  the client does not know, or a missing flag, makes the row "open on the
  board".
- **Sidebar section:** a "Board <name>" section follows the sessions' Needs
  you section (and leads the list while no session needs the owner); its
  collapsed state is `board_collapsed` in `layout.toml`, one state for every
  view. A worker thread (`crates/app/src/board_section.rs`) reads the list
  every `board.poll_interval_secs`; the UI thread never waits on the board.
  The token is read from its store on the first read and again after a 401
  or 403, so `board token set` takes effect without a restart. A row shows the
  title and the manager (or the item kind) as plain `Text` through
  `inert_line` (`crates/core/src/board_view.rs`), marks rows the companion
  cannot answer with "answer on board", and ends with "N more on the board"
  past `board.needs_max_items`. A click, the hover icon, or the context menu
  opens the item through `open_command`: a question opens
  `<board.url>/#question=<id>` after `^q-[0-9a-f]+$`; the board has no deep
  link for a request, so a request whose id matches `^r-[0-9a-f]+$` opens
  `<board.url>/`; any other row offers no open action. The open log line
  carries this target. A problem (no token, token store error, 401, 403,
  unreachable with the reason, version mismatch with both ranges, protocol
  error) is a line in the window's status area (`AppWindow::board-status-line`),
  dismissable under the same rule as a host line, and the last rows stay,
  dimmed and without actions, until a read succeeds.
- **CLI:** `pohunek-companion board needs` prints one line per row (id,
  `answerable` or `on board`, title) or the error, exiting 1 on an error;
  `--reads N` reads N times `board.poll_interval_secs` apart.

## M0 spike result

Decision: **go with Slint.** Tray and drag and drop work on Linux (sway,
Wayland), exercised with a virtual pointer rather than a physical mouse, and one
drag-reliability problem has a workaround whose cause is unknown (Findings). As
committed, the Linux build misses two targets (binary 17.5 MB against 15 MB, RSS
93 MB against 60 MB); scratch builds with other features and profile settings
reach 12.7 MB and, with the software renderer, 20 MB RSS at 20 s after start
(not yet measured at 5 min). Closing that gap is a configuration choice for M1.
The macOS half is unverified (see D2): the go/no-go for macOS stays open until
the owner runs the app on the Mac desktop. Qt + cxx-qt and egui stay the
fallbacks; nothing measured triggers either.

### Verified on Linux (sway 1.12, waybar tray module)

- Tray: an icon whose colour and bars change every 2 s, a tooltip and menu
  labels that follow, and a menu entry that runs a Rust callback. Observed in
  waybar (`docs/m0-spike/tray-states.png`) and over D-Bus: the
  StatusNotifierItem `ToolTip` and the DBusMenu `GetLayout` labels change at
  runtime, and `Event(clicked)` on the "Bump counter" entry advanced the count
  between two timer ticks.
- Drag and drop: rows reorder within a group, move between two groups, and
  append to a group by dropping in the empty space below it, with a drop
  indicator between rows (`docs/m0-spike/dnd-*.png`; left half mid-drag, right
  half after the drop). Payload travels as `DataTransfer::set_user_data`
  (an in-process Rust value), the model change is applied as `remove` plus
  `insert` after the drop callback returned.
- Input was a wlroots virtual pointer in a nested headless sway; a physical
  mouse was not used. Real-mouse behaviour on the owner's desktop and on macOS
  is for the owner's manual check.

### Measurements (release profile as committed: thin LTO, strip, femtovg)

| Metric | Target | Linux | macOS (arm64) |
| --- | --- | --- | --- |
| Clean `cargo build --release` | < 90 s | 37.6 s (24 cores) | 80.2 s (8 GB host) |
| Incremental `cargo build` after `touch main.rs` | < 5 s | 0.4 to 0.5 s | 1.0 s |
| Release binary | < 15 MB | 17.5 MB (17,538,648 B) | 9.8 MB |
| Idle CPU, window open, 60 s after 5 min | about 0 % | 0.033 % | about 0.5 % (CPU time 2.49 s to 2.78 s over about 60 s, at 6 min) |
| RSS after 5 min | < 60 MB | 93 MB | 99 MB (at 6 min) |

Idle numbers include the 2 s tray timer of the spike. Linux ran on the
owner's GPU desktop with the sidebar window rule applied.

Linux build variants, measured in a scratch copy with the same sources:

| Variant | Binary | RSS (20 s after start) |
| --- | --- | --- |
| as committed (femtovg, accessibility on) | 17.5 MB | 92 MB |
| femtovg, without the `accessibility` feature | 15.8 MB | not measured |
| femtovg, no `accessibility`, `opt-level = "s"`, `panic = "abort"` | 12.7 MB | 88 MB |
| software renderer, no `accessibility`, `opt-level = "s"`, `panic = "abort"` | 12.9 MB | 20 MB |

So the binary size target is reachable with release-profile and feature
choices; the 60 MB RAM target is not reachable with femtovg (the GPU driver
stack dominates RSS) but a 20 MB RSS at 20 s after start was seen with the software renderer
(5-minute idle not measured), which drew the spike UI correctly in the nested
compositor. M1 picks the renderer and the release
profile; this is a configuration decision, not a reason to leave Slint.

### Renderer and release profile (#8)

Decision: **software renderer, no `accessibility`, fat LTO,
`opt-level = "s"`, `panic = "abort"`** (`Cargo.toml` carries the reason for
each). The M1 UI is flat lists of text and badges; femtovg's GL driver stack
is what costs RAM on Linux, and the software renderer drew everything the
current UI uses. Dropping `accessibility` means no screen-reader support; the
companion is an owner-only tool and this is a deliberate omission. With
`panic = "abort"` a panic on any thread ends the process instead of only that
thread.

Linux release target: **25 MB**, measured 20.7 MB (20,669,344 B on `main`).
The limit is `linux-binary-max-bytes` in `Cargo.toml`
`[workspace.metadata.release]`, and the release workflow's Linux build fails
above it. macOS is not measured at these revisions. The size tracks the
features, so the budget follows a per-tag measurement:

| Revision | Linux release binary |
| --- | --- |
| `v0.1.0` | 15,888,048 B |
| `v0.1.10` | 19,652,160 B |
| `main` | 20,669,344 B |

74 % of the growth from the M1 UI to `main` is `.text`, and the larger part of
it is the app's own and Slint-generated UI code (1.38 MB generated) rather than
a removable dependency. The largest additions are the installer's TLS stack
(`ureq`, `rustls`, `ring`) at 712 KiB of `.text`, `pohunek-assistant` at
483 KiB, `clap` with its completions at 256 KiB, and the secret-service keyring
at 226 KiB. Profile and feature variants were measured and none reaches 15 MB:
`opt-level = "z"` gives 19.08 MB, a Wayland-only Slint backend 20.10 MB, and
both together 18.55 MB. The target is 25 MB because that leaves headroom for
the planned M5 board work while staying close enough to the measured size to
show a regression of several megabytes when it is measured (#315).

Measured on the real M1 UI (release builds of `main` at 03be559 with only the
profile and feature changes). Linux ran in a nested headless sway against the
owner's busy daemon (79 sessions) and against an isolated daemon with no
sessions; RSS and CPU were sampled 300 s after start, CPU over the next 60 s.

| Variant (Linux) | Binary | RSS, busy daemon | CPU, busy | RSS, quiet daemon | CPU, quiet |
| --- | --- | --- | --- | --- | --- |
| femtovg, no `accessibility`, thin LTO, `s`, abort | 15.3 MB | 94.0 MB | 0.32 % | 83.9 MB | 0.00 % |
| **software, no `accessibility`, fat LTO, `s`, abort** | **13.6 MB** | **29.6 MB** | **0.20 %** | **21.6 MB** | **0.00 %** |

The same software build with thin LTO is 15.5 MB and `opt-level = "z"` with fat
LTO 12.7 MB; the committed `s` sits between them and keeps more speed than `z`
for 0.8 MB. Clean `cargo build --release` takes 63 s on
Linux (24 cores).

| Variant (macOS arm64, host zajcaair) | Binary | RSS | Physical footprint | CPU |
| --- | --- | --- | --- | --- |
| femtovg, fat LTO, `s`, abort | 9.0 MB | 94 MB | 44 MB | about 0.05 % |
| **software, fat LTO, `s`, abort** | **9.0 MB** | **112 MB** | **40 MB** | **about 0.06 %** |

Both targets hold on Linux. On macOS the binary target holds, but RSS cannot
meet 60 MB with either renderer: it counts the shared AppKit and system
frameworks the process maps (the spike's thin-LTO femtovg build read 99 MB).
The software renderer reads 18 MB higher RSS than femtovg there (112 against 94
MB) but a 4 MB lower footprint, which is the figure that reflects the
process's own memory.
The target is amended there to the physical footprint (`footprint <pid>`),
which is 40 MB. The clean release build took 94.5 s on that 8 GB host, 4.5 s
over the 90 s target (the spike's thin LTO build took 80.2 s); fat LTO is the
price of the size target. The macOS window and tray were not observable from
the remote session (see D2), so the macOS figures describe a running process
whose UI nobody saw; they are not a claim that it renders.

Linux, software renderer, checked in a nested headless sway:

- The sidebar draws its rows, status dots, and text correctly
  (`docs/renderer-profile/sidebar-software-renderer.png`).
- Tray: the StatusNotifierItem registers, its `ToolTip` followed the daemon
  (`0 need you, 0 idle, 3 working` after three sessions appeared) and the
  DBusMenu layout has the labels "No sessions need you", "Show window",
  "About Slint", and "Quit".
- Drag and drop: the sidebar has none yet (M2), so the M0 spike
  (`6d83a1a`) was built with the same renderer and driven by a wlroots
  virtual pointer in the nested sway. The drop indicator shows during the drag
  (`dnd-software-renderer-mid-drag.png`) and a drop moves the row to the
  indicated place across groups (`dnd-software-renderer-after-drop.png`).
  Behaviour is identical with femtovg. In both, a release that follows the
  last motion event without one more motion event over the drop target did not
  drop in 4 of 4 and 3 of 3 attempts; with a final motion event before the
  release 6 of 6 dropped. A real mouse always sends motion, so this is a note
  for #9 and for any scripted check, not a renderer problem.

### D2: macOS (host zajcaair, run from a remote shell session)

The release binary builds and starts, stays running, and is registered with
LaunchServices (`lsappinfo list` shows `pohunek-companion`). The window and the
menu bar item could not be observed from the remote session:

- `osascript -e 'tell application "System Events" to get name of every process whose name contains "pohunek"'`:
  `execution error: System Events got an error: AppleEvent timed out. (-1712)`
- `screencapture -x shot.png`: `could not create image from display`
- the app wrote nothing to stderr.

No claim is made that the tray or drag and drop work on macOS.

### Findings that shape M1 and M2

- `SystemTrayIcon` must be the root of its own exported component, so it is
  separate from the window component and cannot read window properties
  directly; its icon and tooltip are set through properties of that component.
  The root element's own `icon` and `tooltip` have no generated Rust setters.
- A `DragArea` that has no mouse-handling child stopped starting drags after
  the first two or three drops (most later presses did not start one), in
  Slint 1.18.1. With a `TouchArea` child, every one of the roughly 20 drags
  attempted started and finished. The cause was not found; keep a child on
  every `DragArea`. Investigation (#9): the failure did not reproduce without
  the child, so no upstream issue was filed. 12 of 12 drags dropped through
  `scripts/ui-agent` `drag_element` on the real rows with the `TouchArea`
  removed, and 60 of 60 in a standalone Slint program (list of `Rectangle`
  rows with a `DropArea` and an empty `DragArea`, pointer hover moves before
  each press) with and without the child, using in-process events under
  `SLINT_BACKEND=headless-software`. Slint's `DragArea`
  (`i-slint-core-1.18.1/items/drag_n_drop.rs`) needs no child: its
  press/threshold filter and `StartDrag` do not depend on one. What stays
  untested is real Wayland pointer input through winit, which the original
  observation used; if it recurs, capture that input path first. A release
  that no `DragMove` over a `DropArea` preceded never drops: the window turns
  it into `Exit` (`i-slint-core-1.18.1/window.rs`, "No DropArea accepted the
  most recent DragMove"), so a synthetic drag needs a final motion event over
  the target.
- The dragged row is destroyed by the model change that the drop causes, so
  the model is changed after the `dropped` callback has returned.
- `slint::set_xdg_app_id` works only after the first component is created and
  before `show()`; window rules match on `pohunek-companion`
  (`docs/linux-window-rules.md`).
- A second `Window` component (the "About Slint" window) that is created at
  startup and shown later never mapped under sway; creating it on first use
  maps it. The tray menu is a `Menu` with a `for` repeater over a model, which
  DBusMenu `GetLayout` reflects at runtime.
- The spike hardcodes its few tunables as named constants, reports errors with
  `eprintln!`, and keeps a few layout literals in the Slint components; real
  code reads tunables from `companion.toml`, logs with `tracing`, and shows
  errors in the UI per `.agents/instructions/coding.md`.

## Delivery phases (milestones)

- **M0 Spike:** Slint tray and drag and drop on the owner's compositor and on
  macOS; measure clean and incremental build time, binary size, idle CPU, and
  RAM. Targets: clean build under 90 s, incremental under 5 s, release binary
  under 15 MB, idle CPU about 0 %, RAM under 60 MB. Decide go or fallback.
- **M1 Sessions and tray:** live session list with reconcile, state display,
  attach, Pohunek Work badges, tray with counts and menu.
- **M2 Layout:** owner groups, drag and drop, Inbox, persistence.
- **M3 Sub-sessions:** sub-sessions folded under their parent (`spawned_by`,
  manager key); herd blocks once Pohunek ships herd records.
- **M4 Multi-host and packaging:** `host.discover`, macOS app bundle, Linux
  package.
- **M5 Manager board:** board config and device token, the board's Needs you
  list and tray badge, answering simple questions, and the manager kit install
  on the setup screen (see Manager board).
