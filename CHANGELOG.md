# Changelog

All notable changes to `canonic` appear in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this repository follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.3] - 2026-12-30

### Fixed

- Aligned `CITATION.cff`, `flake.nix`, and Sphinx `release` version metadata with `Cargo.toml`.

## [0.1.2] - 2026-12-30

### Fixed

- Consolidated the documentation homepage onto a single top-level heading while keeping every section anchor intact.
- Replaced incorrect social preview metadata, `llms.txt`, `llms-full.txt`, and `og-card.png` copy with the actual Jira canned-response corpus description and explicit preview image alt text.
- Removed production `unwrap` and `expect` calls in `src/check.rs` and `src/jira_import.rs`, and defaulted the Jira fixture server host to `127.0.0.1` unless overridden by `CANONIC_JIRA_FIXTURE_HOST`.

### Added

- Repository standards configuration (`.editorconfig`, `cog.toml`, `rustfmt.toml`, `deny.toml`, `SECURITY.md`, `CHANGELOG.md`, and advisory auditing in CI).

## [0.1.1] - 2026-12-13

### Fixed

- Hardened atomic file writes, path confinement, and the Jira fixture server.
- Published documentation metadata, sitemap generation, and pinned workflow actions.
