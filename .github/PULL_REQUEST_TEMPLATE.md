## Summary

<!-- Briefly describe what this PR changes and why. -->

## Related Issue(s)

<!-- Fixes #... -->

## Verification

- [ ] `cargo test` passes for affected crates
- [ ] `npm --prefix web run build` passes with zero TypeScript / Vite errors
- [ ] Relevant frontend Vitest suites pass
- [ ] No inline `style={{ ... }}` attributes added in production TSX (strict CSP)
- [ ] Verified Light & Dark theme appearance (if UI changed)
- [ ] No personal paths, credentials, or internal scratch artifacts included
