---
kind: added
---
`token_store = "keyring"` in the `[board]` section keeps the board device token in the OS keyring (the Secret Service on Linux, the Keychain on macOS) instead of `token_file`, and `pohunek-companion board token set`, `status` and `clear` work with either store. A missing or locked keyring is reported as an error, never replaced by a file.
