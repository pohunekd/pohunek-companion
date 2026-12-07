# Verification

## Gate set

`scripts/gates` runs, in order and each with its own exit code:

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
3. `cargo test --workspace --locked`

CI runs the same set, so a green local run is the expected predictor of a
green PR. Run it on the final revision before every push and report each
gate's real result. Never report a gate as passed when it was skipped or its
output was cut off.

## Testing policy

The app changes fast, and tests that pin UI or internal structure only slow
it down. Write the minimum set of tests that catch real regressions.

Write a test only for:

- **Non-trivial pure logic** where a bug is silent and costly: reconciling the
  daemon snapshot with the event stream, layout ordering and persistence, tray
  state derivation, config validation.
- **A fixed bug in such logic**, as a regression test that fails without the
  fix. Do not add a regression test for UI glitches or one-line fixes.

Do not write:

- tests for UI layout, Slint components, styling, or rendering;
- tests per function, getters, trivial mappings, or anything the type system
  already guarantees;
- mocks of the Pohunek daemon. Test logic on plain data (snapshots and event
  sequences as values); exercise the real daemon only through manual
  verification;
- coverage targets.

Delete a test that keeps breaking on intentional changes without ever having
caught a bug, and say so in the PR.

## Manual verification

UI and integration changes are verified by running the app against a real
local Pohunek daemon (`cargo run -p pohunek-companion`). The PR records what
was done and observed (and a screenshot for visible changes). On Linux the
session runs Wayland; macOS behaviour that was not run on a Mac is reported as
unverified, not as passed.

Agent sessions share the owner's live desktop. Never inject synthetic input
there (uinput, ydotool, wtype, xdotool, `swaymsg seat`): it lands in whatever
window has focus.

The default agent UI check is Slint's embedded MCP server, driven through
`scripts/ui-agent`. It builds a debug binary with the command-line feature
`slint/mcp` into `target/ui-agent/` (never a `Cargo.toml` feature, never in
release builds or packaging) and runs it on the headless software backend: no
window, no display, and an isolated daemon with synthetic sessions (see
"Published evidence" below). The tray icon is not part of the
backend, so a headless run still registers a tray icon on the owner's panel
while it runs.

```bash
scripts/ui-agent start                  # isolated daemon; prints http://127.0.0.1:<port>/mcp
scripts/ui-agent start --sessions 120   # plus 120 generated sessions (124 in total)
scripts/ui-agent start --showcase       # realistic synthetic dataset for README screenshots
scripts/ui-agent start --sub-sessions   # plus a sub-session tree (manager, workers, fallback)
scripts/ui-agent screenshot shot.png    # PNG of the window
scripts/ui-agent tree                   # element tree with ids
scripts/ui-agent find SessionRow::row-touch
scripts/ui-agent click SessionRow::row-touch 0
scripts/ui-agent call TOOL '{"json":"args"}'   # any other Slint MCP tool
scripts/ui-agent pohunek ARGS...        # the pohunek CLI against the isolated daemon only
scripts/ui-agent restart                # stop and start only the app
scripts/ui-agent stop                   # always stop it when done
```

`scripts/ui-agent start [options] -- <app args>` runs the app with those
arguments (for example `-- new-session --project <id>`). `restart` keeps the
environment, the arguments, the MCP port, the isolated daemon, and the layout
file: session ids and `scripts/ui-agent layout` content survive it, which is how
a restart-persistence check runs in isolated mode. `stop` after a `restart`
still removes the daemon and the isolated directory.

A dialog the sidebar spawns (`new-session`, `assistant`, `confirm`) inherits the sidebar's
MCP port, cannot bind it, and runs with no MCP endpoint. To screenshot, read, or
click a dialog, start it through the script instead:

```bash
scripts/ui-agent dialog new-session --project <project id>   # prints "N http://127.0.0.1:<port>/mcp"
UI_AGENT_DIALOG=N scripts/ui-agent screenshot dialog.png      # also tree, find, click, call
scripts/ui-agent dialogs                                      # running dialogs and endpoints
scripts/ui-agent dialog-stop [N]                              # one dialog, or all
```

The dialog runs the same binary with the sidebar's recorded environment (isolated
daemon, config, backend) on its own free port; `stop` and `restart` stop every
dialog it started.

### Board owner API stub

Board features are checked against `scripts/board-stub` (python3 standard
library only), never against a real board. It serves made-up data, in memory
only, on a loopback address:

```bash
scripts/board-stub --token-file T --log L   # prints http://127.0.0.1:<port> as the first stdout line
  [--bind 127.0.0.1|::1]                    # loopback IP literal; other addresses and hostnames are refused
  [--port N]                                # default: a free port
  [--mode ok|unauthorized|forbidden|version-mismatch|slow] [--delay-ms N]
curl -H "Authorization: Bearer $(cat T)" http://127.0.0.1:<port>/api/v2/collections/needs
```

- Endpoints: `GET /api/versions` (`{"owner":{"minimum":2,"maximum":2}}`),
  `GET /api/v2/collections/needs` (`ETag`, 304 on a matching
  `If-None-Match`), and `POST /api/v2/questions/<id>/answer` with
  `{"values":{...},"note":...}` and `If-Match: <item etag>` (428 missing,
  412 stale, 404 unknown or already answered, 400 values that do not fit the
  schema). A valid answer removes the item and bumps `rev` and the collection
  etag.
- Every request needs `Authorization: Bearer <token>` with the content of
  `--token-file`; anything else is 401 with `{"error": "..."}`. When the file
  does not exist, the stub writes a random token into it (mode 0600) and never
  prints it. Keep it in a scratch directory.
- Data set: one question per field kind (single choice with `recommended`,
  confirm, short text, multi-line text, number, multiple choice), one with
  `grant_scope`, one `request` row, and one whose title and body hold hostile
  text (markup, `javascript:` links, control and bidi characters, 10 000
  characters). Restart the stub to restore it.
- Modes: `ok`; `unauthorized` (every request 401); `forbidden` (answers 403,
  reads 200: a token without scope `answer`); `version-mismatch`
  (`/api/versions` answers owner `{"minimum":3,"maximum":3}`); `slow` (each
  answer waits `--delay-ms`, which that mode requires).
- `--log` gets one JSON line per request (`ts`, `method`, `path` without the
  query, `status`), never a header or the token.
- Stop it with Ctrl-C, or by the PID recorded when it was started.

## Published evidence

The repository is public. Screenshots, logs, and PR or issue text must not
show the owner's real sessions (names, ids, working directories, Work links).

- `scripts/ui-agent start` (the default) runs the app against an isolated
  Pohunek daemon: its own `XDG_RUNTIME_DIR`, state, config, data, and cache
  directories in a temporary directory, and four synthetic `shell` sessions
  (`alpha-agent`, `beta-review`, `gamma-docs`, `delta-build`, two with fake
  Work links) spread across three synthetic git projects (`proj-alpha`,
  `proj-beta`, `proj-gamma`, registered with `pohunek project add`;
  `delta-build` has no project). `scripts/ui-agent start --sessions N` adds N
  generated `shell` sessions (`<word>-<word>-<n>`, rotating over the projects
  with every fourth left without one, every fifth with a fake Work link), for
  example `--sessions 120` for 124 sessions in total; it needs the isolated
  daemon. `scripts/ui-agent stop` stops the app, the daemon, and its
  sessions and deletes the directory. Everything published comes from this
  mode.
- `UI_AGENT_TMPDIR` names the root the isolated directory is created under
  instead of the resolved `/tmp`: an absolute path, created when missing. The run
  records the root it resolved in `$UI_AGENT_DIR/isolated-root`, so `stop`
  removes a run started with the variable without it; the deletion guards accept
  only `<root>/ph-ui-agent.<suffix>` (and the `/tmp` form of older runs). Keep it
  short: the daemon refuses a worker socket longer than 107 bytes on Linux (103
  on macOS) and the longest socket of a run sits 87 bytes below the root, so the
  root may be at most 20 characters on Linux (16 on macOS); `start` refuses a
  longer one before the build. The root must be owned by the current user and
  must not be writable by group or others; `start` refuses a shared root and
  names `UI_AGENT_TMPDIR` in the reason.
- `scripts/ui-agent start --sub-sessions` adds a sub-session tree to the four
  fixed sessions: `demo-manager` (`work.role=manager`, `manager=demo`, group
  Managers), `worker-one` and `worker-two` that it spawned (`worker-two`
  blocked, so it is in Needs you), `worker-one-helper` that `worker-one`
  spawned, `worker-by-key` tied to the manager only by `manager=demo`, and
  `alpha-helper` spawned by `alpha-agent`; the workers carry the group
  Workers. A sub-session is created with its parent's origin pair in the CLI
  environment, so the daemon records `spawned_by`; the daemon id of the pair
  is the fixed `ui-agent-isolated` (no public method reports a daemon id, and
  the daemon never resolves it). The script strips the caller's `POHUNEK_*`
  first, so no real session id can reach the dataset. The workers run the
  showcase profiles (`base = "shell"`). It cannot be combined with
  `--showcase` or `--setup`. The expand control is
  `SessionRow::sub-sessions-touch`.
- `scripts/ui-agent start --showcase` replaces the four fixed sessions and three
  projects with the showcase dataset (`showcase_projects`, `showcase_groups`,
  `showcase_sessions` in the script): six projects named after Pohunek and
  well-known open source projects, thirteen sessions with task names, Work links
  to plausible public issue and PR numbers, groups (Inbox, Now, Reviews, Later),
  and a mix of Needs owner, Working, Idle, Ended and no-agent-state rows. The
  `claude` and `codex` labels come from two synthetic host agent profiles in the
  isolated `config/pohunek/agents/`: `base = "shell"`, a `program` that draws a
  working, blocked or idle screen (chosen by the first input line) and sleeps,
  and a detection manifest (`manifests/showcase.toml`) that maps those screens
  to the daemon's activities. No real agent runs and no token is spent; the
  profiles never point at the claude or codex packages. The layout is written
  before the app starts (sessions marked `manual` so placement rules leave them
  in their groups; the app writes them to the sessions' `companion.group` on its first start), and `tray.idle_threshold_secs` is set to 1 so idle sessions
  show as Idle at once. Resume cannot be shown: a shell-based profile cannot
  declare a resume spec and a real runtime needs the agent's own hook to report
  a conversation id, so the details view of an ended session shows the refusal
  sentence instead. It cannot be combined with `--sessions`; with `--remote-host` it adds the synthetic
  remote host (not exercised together so far). `stop` removes everything it created (it all lives in the isolated directory).
  Screenshots are taken with `scripts/ui-agent screenshot docs/screenshots/NAME.png`
  and optimised with `optipng -o4`; the dialogs go through `scripts/ui-agent dialog`
  (type into a multi-line request with the `dispatch_key_event` MCP tool).
- `scripts/ui-agent start --board [MODE]` also runs the app against
  `scripts/board-stub --mode MODE` (default `ok`; `slow` needs
  `UI_AGENT_BOARD_DELAY_MS`) on a free loopback port. The stub's token file
  (mode 0600, generated by the stub and never printed) and request log live in
  `<isolated dir>/board`, and the isolated `companion.toml` gets a `[board]`
  section (`url` of the stub, `name = "stub"`, `token_file` in that directory).
  The Board section's open icon
  (`BoardRow::open-touch`) shows only while the row is hovered: call the
  `hover_element` MCP tool on its `BoardRow::row-touch` first.
  The run never reads or writes the owner's keyring or any token file outside
  the isolated directory; `start` refuses a `UI_AGENT_CONFIG_EXTRA` that sets
  `board.token_store`. It combines with the default mode, `--sessions`,
  `--showcase`, and the other isolated options, and is refused with
  `--owner-daemon` and `--setup`. Board evidence comes only from this mode:

  ```bash
  scripts/ui-agent board-needs [--reads N]   # pohunek-companion board needs with the isolated config
  scripts/ui-agent board-log                 # the stub's request log (method, path, status)
  scripts/ui-agent board-restart [MODE]      # restart the stub in MODE, same port and token, data set restored
  ```

  `restart` keeps the stub; `stop` stops it and deletes its directory with the
  token file.
- `scripts/capture-screenshots` regenerates the published set
  (`docs/screenshots/*.png` and `manifest.json`, the file pohunek.dev reads) from
  isolated ui-agent runs at 2x; one file per shot in `scripts/screenshots/`. Run
  it on committed `crates/`; it refuses otherwise.
- The isolated run never discovers the owner's overlay hosts: the daemon and
  the app get a `netbird` stub first on `PATH` (`<isolated dir>/bin/netbird`).
  The daemon's machine-wide `host.discover` reads `netbird status --json`, so
  the stub fails it (the daemon serves local-only) unless `--remote-host` is
  used; then it forwards the real status with every peer except the synthetic
  remote host removed. A screenshot from `--owner-daemon`, or from any run
  that shows a host-tagged session other than the synthetic remote, must not
  be published.
- For a manual `cargo run` that is meant to be published, set the same
  isolated environment instead; the owner's socket is `$XDG_RUNTIME_DIR/pohunek`.
- `scripts/ui-agent start --remote-host <ssh destination>` also starts a
  synthetic remote host for multi-host checks: an isolated daemon on the macOS
  machine `<dest>`, in its own temporary directory with its own overlay port
  (`--remote-port N`, default a random free port; never 18722), one project
  `remote-proj` and two sessions `remote-alpha` and `remote-beta`. The local
  isolated daemon and the app get the same `POHUNEK_REMOTE_PORT`, and the script
  prints the route (`netbird:<fqdn>@<port>`), also available as
  `scripts/ui-agent remote-route`, and lists it in the isolated `companion.toml` as a `[[hosts]]` entry labelled `remote`. Check it with the isolated environment:
  `POHUNEK_REMOTE_PORT=<port> pohunek --host <route> session list`.
  `remote-stop` stops only the remote daemon (a lost host: the route then
  refuses connections) and `remote-start` starts it again with the same session
  ids; the restarted daemon lists those sessions as `running` although their
  workers died with it. `stop` stops the remote daemon and its sessions and
  deletes the remote directory, then checks that no process and no directory is
  left.
  Prerequisites: NetBird up on both machines, `pohunek` and `pohunekd` (same
  version as the local CLI) and `netbird` on the remote PATH (the nix and
  homebrew profiles are added; `UI_AGENT_REMOTE_PATH` prepends more), and
  non-interactive ssh to `<dest>`. `UI_AGENT_REMOTE_EXEC` replaces the
  `ssh -o BatchMode=yes` command with another that takes the destination and
  `sh -s -- ARGS` and feeds stdin to the remote `sh`. The option never touches
  the owner's daemon on that host: the remote daemon is a `--dev-subprocess` one
  (plain child processes, no launchd jobs; the script aborts if launchd holds a
  job for one of its sessions), only processes whose environment carries the
  isolated `XDG_RUNTIME_DIR` are signalled, and the owner's port stays bound.
  Describe checks against the owner's real remote daemons in words only.
- `scripts/ui-agent start --owner-daemon` connects to the owner's real daemon,
  for diagnosing a problem that only the real data shows. Describe what was
  checked in words only; never attach or paste its screenshots, element trees,
  logs, or session lists. Do not click rows or edit anything through it.
- `scripts/ui-agent start --setup STATE` shows one state of the setup screen
  and starts no daemon, in an isolated directory with its own `HOME` and a
  session bus address that leads nowhere, so no `pohunek service` command can
  reach the owner's service manager. `cli-missing` points `pohunek_bin` at a
  path that does not exist. `not-installed` (Linux only: launchd is not isolated by `HOME`) runs the real CLI against the empty
  isolated config (its pre-install check refuses without a service manager,
  which the screen shows). `not-running` runs a synthetic CLI script that
  reports an installed, stopped service, passes the check and only logs its
  calls to `<iso>/setup-cli.log`, which proves that nothing ran before the
  confirmation. `version-mismatch` serves a socket that answers every request
  with `version_mismatch` (a real older daemon is not at hand). The setup
  buttons are the `DialogButton::touch` elements of `SetupPanel`: index 0 is the
  action, then Check again; while a confirmation shows, 0 is Cancel and 1 is
  Run. For "the screen gives way to the list", start the isolated daemon by
  hand in the run's environment (`<iso>/bin/pohunek daemon start
  --dev-subprocess`, with the `XDG_*`, `HOME` and `PATH` of the run). Never
  press the real Install or Start against the owner's service: the owner's
  daemon is checked manually, in words only.
- `scripts/ui-agent start --setup install` shows the missing-CLI screen with the
  Install button wired to the real release download. Linux only; in the isolated
  `HOME` the unpacked CLI's pre-install check refuses (no service manager), which
  the screen shows. `--setup install-tampered` serves a loopback mirror whose
  `.sha256` file is altered, to show the checksum refusal. The full install
  (Run) needs a real systemd user manager and is exercised only in a
  throwaway qemu/KVM VM, never on the host and never in a container:
  `UI_AGENT_SANDBOX=1` (accepted only when `/etc/ui-agent-sandbox` exists, a
  file that belongs in the VM image only, and `systemd-detect-virt --vm`
  reports a virtual machine) keeps the VM's `HOME`, runtime
  directory and bus, and `UI_AGENT_NO_BUILD=1` runs a prebuilt binary under
  `$UI_AGENT_DIR/cargo-target`. Never set either on the owner's machine.
- Raw MCP output (`tree`, `find`, `call`) can contain session names: treat it
  like a screenshot.

Element ids are `Component::id` from the `.slint` source (for example
`SessionRow::row-touch`, `SessionRow::name-text`, `AppWindow::session-list`,
`AppWindow::status-text`); give new elements that agents need to target a
stable id. Attach PR screenshots taken this way. `start --windowed` uses the
real winit backend for checks that need it; it opens a window on the owner's
screen, so use it only when headless cannot show the behaviour.

Rules for the MCP route:

- Needs `jq`, `python3`, and `curl` 7.76 or newer on the host, and for the
  isolated daemon the `pohunek` CLI plus its `pohunekd` (`POHUNEK_CLI` and
  `POHUNEKD` override the lookup).
- The server binds 127.0.0.1 without authentication, so any local process can
  drive the app while it runs. Stop it when the check is done.
- `scripts/ui-agent` runs the app with a temporary `XDG_CONFIG_HOME` whose
  `attach_command` is `["true"]`, so clicking a session row logs an `attach`
  line (`target/ui-agent/logs/companion.json`) instead of opening a terminal.
  Never click a row with the owner's real `attach_command`.
  `open_command` is `["true", "{target}"]`, so "Open folder", "Open link" and
  "Open on board" log an `open` line instead of opening a file manager or browser, and
  `UI_AGENT_CONFIG_EXTRA` cannot override it.
- It also sets a temporary `XDG_STATE_HOME` (inside the isolated directory in
  the default mode), so the run reads and writes its
  own layout file (`scripts/ui-agent layout` prints the path), never the
  owner's `layout.toml`. Edit that file between runs to check restore and
  corrupted-file behaviour. The path override works on macOS too: an absolute
  `XDG_STATE_HOME` wins over the platform default.
- Not covered, left to the owner as a manual check with exact steps on the
  issue: the tray icon and menu (native, not Slint-rendered) and anything that
  needs the real compositor. For compositor-level checks a nested headless
  compositor with its own socket (for example `WLR_BACKENDS=headless sway`) is
  the only allowed automated route.

macOS: the same script works on a Mac from a shell session (the headless image
is rendered in process, so no Screen Recording permission is involved). Run it
in a scratch checkout with its own `UI_AGENT_DIR`, never in the owner's
checkout.

## CI

`.github/workflows/ci.yml` is built to finish a PR in a few minutes:

- One Linux job runs the gate set with `Swatinem/rust-cache`. Only `main`
  writes the cache; PRs restore it, so a PR builds only its own changes.
- A `changelog` job on pull requests validates every changelog fragment and
  requires one unless the pull request carries `no-changelog`; see
  [changelog.md](changelog.md).
- A macOS job runs clippy and tests on every push to `main`, on manual
  dispatch, and on PRs that touch platform-sensitive paths (see the `changes`
  job filter). Add a path there when a new file holds platform-specific code.
- Workflows install apt packages only through `scripts/apt-install`, which retries past a short archive or DNS outage; its tunables live in the workflow `env:` block.
- A newer event on the same PR (push, label change, reopen) cancels its older run.
  The cancelled run's `ci` ends `cancelled` (its job force-cancels its own run),
  never `failure` or `success`; only the newest run's `ci` counts for the merge.
- The aggregate `ci` check is the only required status check. It names each
  job that did not succeed. A job that GitHub abandoned (no hosted runner took
  it within GitHub's 15-minute acquire window, so it has no log; seen on
  `macos-15` under macOS arm64 capacity limits) is reported as such. On a pull
  request an abandoned `macos` job is a warning and does not fail `ci`, so a
  runner shortage does not block merging; a `macos` job that ran and failed
  still fails it. On `main` an abandoned `macos` job fails `ci`: re-run the
  failed jobs instead of debugging the change.
- The Release workflow also runs on pull requests, but only for
  release-specific files (see `on.pull_request.paths` in `release.yml`). Each such run queues three macOS jobs, so add a path there
  only when a release job reads it.

Keep CI fast: before adding a job or a step, measure its cost on a PR run and
state it in the PR. A slow or flaky CI is a bug: file it.
