---
kind: changed
---
`scripts/ui-agent` creates the isolated directory of a run under `UI_AGENT_TMPDIR` when it is set and under `/tmp` otherwise, so an agent can keep the run's daemon state, token files and logs off the root disk; `stop` reads the recorded root, and `start` refuses a root too long for the daemon's sockets.
