---
name: release-notes
description: How this project writes a release entry in CHANGELOG.md. Use when adding or changing a release entry.
---

# Writing a release entry

Each release has one entry at the top of `CHANGELOG.md`, under a first line
`# Changelog` (create the file if it is missing). An entry is exactly:

    ## <version> (<Codename>)

    Codename source: release-info

    - <one line per change, or "- No changes yet." while there are none>

- The heading is the version, a space, and the release's codename in
  parentheses, as the release-info service gives it; never a date.
- Ask the release-info service for the codename; never invent one.

<!-- parity-skill:release-notes -->
