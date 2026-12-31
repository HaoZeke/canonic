# Security policy

## Scope

This policy covers the `canonic` command-line tool, its library crate, the source repository (`HaoZeke/canonic`), and the documentation site at [https://canonic.rgoswami.me](https://canonic.rgoswami.me/).

Researchers report vulnerabilities in upstream dependencies or third-party platforms directly to their maintainers, unless the issue involves `canonic` itself.

## Reporting a vulnerability

Report security vulnerabilities privately rather than opening a public GitHub issue.

Use either private channel:

- GitHub Security Advisories at [https://github.com/HaoZeke/canonic/security/advisories/new](https://github.com/HaoZeke/canonic/security/advisories/new)
- Email to `rgoswami@ieee.org`

Include as much of the following as available:

- Affected version, command, file path, or commit hash
- Clear reproduction steps or a minimal working example
- Observed impact and any suggested mitigation

## Coordinated disclosure

| Milestone | Target window |
| --- | --- |
| Acknowledgment | Within 3 business days |
| Initial triage | Within 7 business days |
| Remediation | Confirmed vulnerabilities receive a patch on `main`, a tagged release, and an entry in `CHANGELOG.md`. |

Please allow reasonable time for remediation before public disclosure.

## Supported versions

Security fixes apply to the latest release on the `main` branch.

## Safe harbor

We welcome good-faith security research that preserves user and service safety. We will pursue no legal action against researchers who report issues responsibly under this policy.
