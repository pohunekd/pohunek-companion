---
kind: fixed
---
The sidebar catches up at once when the daemon reports that it dropped events
for a slow connection, instead of waiting for the next periodic refresh.
