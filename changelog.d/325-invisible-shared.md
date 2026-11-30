---
kind: security
---
A group name that sanitizes to an empty display is refused, and the session detail paths drop every character that renders as nothing, such as the Hangul filler and U+2800 BRAILLE PATTERN BLANK, while keeping spaces as they are.
