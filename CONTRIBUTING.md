# Contributing to PrismLab

Thank you for your interest in contributing to **PrismLab**! Whether you are reporting a bug, proposing a new coding agent adapter, helping with upcoming **i18n (multi-language)** support, or submitting a pull request, we appreciate your help.

---

## Ways to Contribute

- **Report Bugs**: Open a [Bug Report](https://github.com/wmfan2002-cloud/PrismLab/issues/new?template=bug_report.yml) with your PrismLab version, OS, agent runtime, and clear reproduction steps.
- **Suggest Features & Agent Adapters**: Open a [Feature Request](https://github.com/wmfan2002-cloud/PrismLab/issues/new?template=feature_request.yml) or start a thread in [GitHub Discussions](https://github.com/wmfan2002-cloud/PrismLab/discussions).
- **Code & UI Contributions**: Submit focused pull requests with clear motivation and verification.
- **Translations (Upcoming i18n)**: Multi-language UI support is on our roadmap — reach out in Discussions if you want to help localize PrismLab into additional languages.

---

## Development Setup

### Prerequisites

- **Rust** `1.90.0+` (`rustup`)
- **Node.js** `22+` and `npm`
- **Git**

### Building & Testing Locally

```bash
# 1. Build Rust workspace
cargo build --workspace --bins --lib --locked

# 2. Run Rust tests
cargo test --workspace

# 3. Install frontend dependencies and verify Web UI
npm --prefix web ci
npm --prefix web run build
npm --prefix web test

# 4. (Optional) Verify Tauri 2 desktop scripts
npm --prefix desktop ci
npm --prefix desktop test
```

---

## Engineering Guidelines

Please keep these core principles in mind when submitting pull requests:

1. **Agent-Agnostic Design**: PrismLab decouples agents from roles (Coordinator vs Worker). Never hardcode a single vendor or runtime as the only supported coordinator.
2. **Strict Local-First Privacy**: Never store API keys, OAuth tokens, or private runtime credentials inside user workspace directories, prompts, logs, or exported diagnostics.
3. **Strict CSP on the Frontend (`web/`)**:
   - Do **not** introduce inline `style={{ ... }}` attributes in production TSX components; use CSS classes, custom properties, and `data-*` attributes instead.
   - Preserve both Light and Dark themes, `prefers-reduced-motion`, and keyboard accessibility.
4. **No `unsafe` Rust**: All workspace crates and the Tauri shell deny `unsafe_code`.
5. **Focused PRs**: Keep pull requests scoped to a single bug fix or feature so review stays fast and predictable.

---

## Pull Request Process

1. Fork the repository and create a topic branch from `main`.
2. Make your changes and add/update relevant unit tests.
3. Verify `cargo test` and `npm --prefix web run build` succeed cleanly.
4. Open a pull request filling out the PR template clearly.

---

## License

By contributing to PrismLab, you agree that your contributions will be licensed under the [MIT License](./LICENSE).
