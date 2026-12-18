# Release notes

Each release has one hand-written, user-facing notes file in this directory,
named after its version: `0.2.0.md` for `Cargo.toml` version `0.2.0`.

- The app embeds the file of its own version at build time and shows it in
  the What's New sheet once on the first launch of a new version, and at any
  time from Help › What's New. Building a version without its file fails.
- The release workflow publishes the tagged version's file as the GitHub
  release body, and fails before creating the release if the file is missing.

## Writing rules

- At most about five items per version, most important first.
- Group fixes in one closing item.
- Each item is a short title plus one sentence that says what the user can now
  do, in plain words: no pull request numbers and no internal names.
- Write one item per line, as a Markdown list item:
  `- **Short title:** One sentence.`
- The first release may describe what monirust is and does.
