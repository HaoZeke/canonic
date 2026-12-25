# Changelog

What changed in each release of `HaoZeke/canonic`.

- - -
## [v0.1.1](https://github.com/HaoZeke/canonic/compare/v0.1.0..v0.1.1) - 2026-12-19
#### Features
- `canonic.toml` and `canonic.local.toml` hold the prefix of the identifiers and the settings for Jira. The options `--prefix` and `--config` override them for one call, and the variables `CANONIC_PREFIX` and `JIRA_*` are gone.

#### Security
- Write files in one step, so that an interrupted run leaves no half-written response.
- Refuse a path that leads outside the folder of the responses.

#### Documentation
- Add a tutorial with a script that runs its steps, and the reference of the Rust interface.

- - -
## [v0.1.0](https://github.com/HaoZeke/canonic/releases/tag/v0.1.0) - 2026-07-08
First version.

#### Features
- Keep canned responses for Jira as Markdown files, search them, and find duplicates.
- Check the prose of a response, and convert it for Jira Server and Jira Cloud.
- Import responses from Jira as drafts, and write a comment to an issue.
- Browse the responses in the terminal.
