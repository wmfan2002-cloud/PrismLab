# Security Policy

## Local-First Security Model

PrismLab is designed as a **local-first** desktop and loopback Web workbench:

- The local backend (`prismlab-web`) binds exclusively to loopback (`127.0.0.1`) and requires per-launch random bearer-token authentication.
- API keys, channel secrets, and remote MCP OAuth credentials are stored strictly in private user directories with owner-only filesystem ACLs — never inside shared project folders, prompts, logs, or diagnostic exports.
- The frontend enforces a strict Content Security Policy (zero inline scripts or styles).
- Built-in updater downloads verify **SHA-256** checksums strictly before launching installers.

> **Important Note on Agent Execution**: External coding agents (Claude Code, Codex, OpenCode, Pi, etc.) execute with your local user permissions when authorized. Workspace boundaries and approval modes (**Auto** vs **Fine**) are workflow controls, not an OS-level sandbox.

---

## Supported Versions

Security fixes are provided for the latest released version:

| Version | Supported |
| --- | --- |
| `0.2.x` (Latest) | :white_check_mark: Yes |
| `< 0.2.0` | :x: No |

---

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Instead, report them privately via:

- **GitHub Private Security Advisories**: Open a private report under the repository's **Security → Advisories** tab (`https://github.com/wmfan2002-cloud/PrismLab/security/advisories/new`).

Please include:
- A clear description of the vulnerability and potential impact.
- Affected PrismLab version and platform (OS / Web vs Desktop).
- Step-by-step reproduction instructions or a minimal proof of concept.

We aim to acknowledge reports within **72 hours** and coordinate disclosure responsibly once a fix is ready.
