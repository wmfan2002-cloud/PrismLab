# Desktop dependency notices

This directory independently integrates Tauri; it does not incorporate reference-repository source or artwork. `icon.svg` is original PrismLab artwork. Exact package versions and registry integrity records are preserved in `src-tauri/Cargo.lock` and `package-lock.json`.

## Direct dependencies

| Package | Version | Purpose | License |
| --- | --- | --- | --- |
| tauri | 2.12.5 | Native window and WebView | Apache-2.0 OR MIT |
| tauri-build | 2.7.4 | Build assets and sidecar resources | Apache-2.0 OR MIT |
| tauri-plugin-opener | 2.7.2 | Open explicit HTTP(S) source links in the system browser | Apache-2.0 OR MIT |
| @tauri-apps/cli | 2.12.4 | Development/build tooling | Apache-2.0 OR MIT |
| serde | 1.0.228 | Typed local records | MIT OR Apache-2.0 |
| serde_json | 1.0.150 | Local JSON and HTTP DTOs | MIT OR Apache-2.0 |
| ureq | 3.1.4 | Authenticated loopback lifecycle requests, no TLS or proxy defaults | MIT OR Apache-2.0 |
| url | 2.5.8 | Validated local navigation and external links | MIT OR Apache-2.0 |
| getrandom | 0.3.4 | Unique launch identifiers | MIT OR Apache-2.0 |
| tempfile | 3.27.0 | Isolated smoke workspace, retained until service exit | MIT OR Apache-2.0 |
| rfd | 0.17.2 | Windows-only non-navigating close fallback dialog (`common-controls-v6`) | MIT |
| windows | 0.62.2 | Windows notification API, XML payload and click callbacks | MIT OR Apache-2.0 |

The authenticated local `prismlab-web` service also uses **rfd 0.17.2** on
Windows to open the existing-directory picker. It is the upstream crate from
<https://github.com/PolyMeilex/rfd>, licensed **MIT**; its upstream copyright
and license text must remain with any redistribution. The crate is a
Windows-only dependency for this feature and does not install a separate
system component. The exact version and checksum are recorded in the root
`Cargo.lock`.

## Transitive licenses requiring distinct attribution

Windows x86_64 inventory was read from `cargo metadata --locked --offline --filter-platform x86_64-pc-windows-msvc` on 2026-11-02. Other targets have additional packages and require their own distribution inventory.

- **MPL-2.0**: cssparser 0.37.0, cssparser-macros 0.7.1, dtoa-short 0.3.5, option-ext 0.2.0, selectors 0.38.0. These upstream library files are unmodified; preserve the Mozilla Public License notice and source availability when distributing binaries. MPL is file-scoped, not permission to relicense PrismLab or other dependencies.
- **BSD-3-Clause**: alloc-no-stdlib 3.0.0, alloc-stdlib 0.3.0; brotli 9.1.1 is BSD-3-Clause AND MIT, brotli-decompressor 6.2.0 is BSD-3-Clause/MIT. Preserve their copyright, license, and disclaimer texts in a distribution notice bundle.
- **Unicode-3.0**: ICU4X 2.4.0 components/data, litemap 0.8.3, potential_utf 0.1.6, tinystr 0.8.5, writeable 0.6.4, yoke/yoke-derive 0.8.4, zerofrom/zerofrom-derive 0.1.8, zerotrie 0.2.5, zerovec 0.11.9/zerovec-derive 0.11.7. `unicode-ident 1.0.27` combines MIT OR Apache-2.0 with Unicode-3.0. All selected Unicode copyright/permission notices must accompany redistribution.
- **Zlib**: foldhash 0.2.0 and zlib-rs 0.6.8; other packages offer Zlib as one license alternative (raw-window-handle, static_vcruntime, miniz_oxide, tinyvec). Choose and retain the applicable upstream notice rather than treating Zlib-only packages as MIT.
- Remaining enabled packages declare MIT, Apache-2.0, their alternatives/combinations, Unlicense/MIT, or CC0/MIT-0/Apache-2.0. Their original notices remain in registry sources; complete the platform-specific notice bundle before external installer distribution.

The sidecar and Web resources keep their existing license requirements in the root `THIRD_PARTY_NOTICES.md`. This batch builds a local executable; it does not publish or sign installers or install WebView2/system prerequisites.
