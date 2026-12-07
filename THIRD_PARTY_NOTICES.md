# PrismLab 第三方许可清单（草稿）

生成日期：2026-10-22。性质：只读分析 + 由采集数据自动生成。原始清单不附许可全文；后续新增组件及许可增补见§9–13。原始统计仍对应2026-10-22的采集。

本文覆盖 PrismLab 自身发行物里的第三方组件：Rust 侧 `prismlab-web` 包（含 `prismlab-web` 服务与 `prismlab-bridge` 两个二进制目标）的正常依赖，以及前端 `web/` 的生产 npm 依赖。

## 0. 采集命令

全部在仓库根目录执行；加 `--locked --offline` 与 `npm_config_offline=true`，未联网，未安装任何工具。

| # | 命令 | 作用 |
| --- | --- | --- |
| 1 | `cargo metadata --format-version 1 --locked --offline` | 取每个 crate 元数据里的 `license` 与 `repository` 原文 |
| 2 | `cargo tree -e normal --locked --offline -p prismlab-web --prefix none` | `prismlab-web` 包的正常依赖闭包（不含 dev / build 依赖），即表 1 |
| 3 | `cargo tree -e normal --locked --offline -p prismlab-web --target all --prefix none` | 补充口径：其它目标平台（Unix / wasm / UEFI）才解析出的条件依赖，即表 1b |
| 4 | `npm ls --omit=dev --all --json`（工作目录 `web/`） | 前端生产依赖闭包，即表 2 |

## 1. 范围与口径

- `prismlab-web` 包里有两个二进制目标：`prismlab-web`（服务）与 `prismlab-bridge`（`crates/prismlab-web/src/bin/prismlab-bridge.rs`）。`cargo tree -p prismlab-web` 是**包级**闭包，两个二进制共用同一份依赖集合，一条命令即覆盖两者。
- 只含**正常依赖**（`-e normal`）：不含 `[dev-dependencies]`（测试专用）与 `[build-dependencies]`（例如 `libsqlite3-sys` 的 `cc` / `pkg-config` / `vcpkg`）。
- 工作区内 6 个自研 crate（`prismlab-domain`、`prismlab-runtime`、`prismlab-application`、`prismlab-host`、`prismlab-collaboration`、`prismlab-web`）属自有代码，不入表。
- 许可表达式**照包元数据原文**，保留旧式写法（`MIT/Apache-2.0`）与例外条款（`WITH LLVM-exception`）原样。仓库 URL 仅去掉 `git+` 前缀与 `.git` 后缀，其余保持原样。
- 表 1 是本机 **Windows** 目标解析出的闭包。表 1b 是只在其它目标解析时才出现的 crate；macOS / Linux 发行物会链接其中的 `libc`、`nix`、`errno`、`signal-hook-registry`。
- 未发现缺少许可信息：Rust 103/103、npm 107/107 都有 `license` 字段；Rust 103/103 都有 `repository`。

## 2. 统计

| 项 | 数量 |
| --- | --- |
| Rust 正常依赖闭包（工作区外，表 1） | 103 |
| 其中许可不在 MIT / Apache-2.0 / BSD / ISC / Zlib / Unicode 白名单内（含组合表达式） | 12 |
| Rust 其它目标平台条件依赖（表 1b） | 18 |
| npm 生产依赖（表 2） | 107 |
| 其中许可不在上述白名单内 | 0 |

Rust 许可表达式分布（表 1，按出现次数）：

| 许可表达式（原文） | 数量 |
| --- | --- |
| MIT OR Apache-2.0 | 55 |
| MIT | 26 |
| Apache-2.0 OR MIT | 6 |
| MIT/Apache-2.0 | 3 |
| Unlicense OR MIT | 2 |
| ISC | 2 |
| BSD-3-Clause | 1 |
| CDLA-Permissive-2.0 | 1 |
| (MIT OR Apache-2.0) AND Unicode-3.0 | 1 |
| Apache-2.0 | 1 |
| Apache-2.0 OR BSL-1.0 | 1 |
| MIT AND BSD-3-Clause | 1 |
| Zlib | 1 |
| Apache-2.0 OR ISC OR MIT | 1 |
| Apache-2.0 AND ISC | 1 |

Rust 条件依赖许可分布（表 1b）：

| 许可表达式（原文） | 数量 |
| --- | --- |
| MIT OR Apache-2.0 | 13 |
| Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 3 |
| MIT | 1 |
| MIT OR Apache-2.0 OR LGPL-2.1-or-later | 1 |

npm 许可表达式分布（表 2）：

| 许可表达式（原文） | 数量 |
| --- | --- |
| MIT | 105 |
| ISC | 2 |

## 3. 表 1：Rust 正常依赖（`prismlab-web` 包，103 个 crate）

| crate | 版本 | 许可表达式（元数据原文） | 源码仓库 |
| --- | --- | --- | --- |
| `atomic-waker` | 1.1.2 | Apache-2.0 OR MIT | <https://github.com/smol-rs/atomic-waker> |
| `axum` | 0.8.8 | MIT | <https://github.com/tokio-rs/axum> |
| `axum-core` | 0.5.5 | MIT | <https://github.com/tokio-rs/axum> |
| `base64` | 0.22.1 | MIT OR Apache-2.0 | <https://github.com/marshallpierce/rust-base64> |
| `bitflags` | 2.13.0 | MIT OR Apache-2.0 | <https://github.com/bitflags/bitflags> |
| `bytes` | 1.12.0 | MIT | <https://github.com/tokio-rs/bytes> |
| `cfg-if` | 1.0.4 | MIT OR Apache-2.0 | <https://github.com/rust-lang/cfg-if> |
| `equivalent` | 1.0.2 | Apache-2.0 OR MIT | <https://github.com/indexmap-rs/equivalent> |
| `fallible-iterator` | 0.3.0 | MIT/Apache-2.0 | <https://github.com/sfackler/rust-fallible-iterator> |
| `fallible-streaming-iterator` | 0.1.9 | MIT/Apache-2.0 | <https://github.com/sfackler/fallible-streaming-iterator> |
| `foldhash` | 0.1.5 | Zlib | <https://github.com/orlp/foldhash> |
| `form_urlencoded` | 1.2.2 | MIT OR Apache-2.0 | <https://github.com/servo/rust-url> |
| `futures-channel` | 0.3.32 | MIT OR Apache-2.0 | <https://github.com/rust-lang/futures-rs> |
| `futures-core` | 0.3.32 | MIT OR Apache-2.0 | <https://github.com/rust-lang/futures-rs> |
| `futures-sink` | 0.3.32 | MIT OR Apache-2.0 | <https://github.com/rust-lang/futures-rs> |
| `futures-task` | 0.3.32 | MIT OR Apache-2.0 | <https://github.com/rust-lang/futures-rs> |
| `futures-util` | 0.3.32 | MIT OR Apache-2.0 | <https://github.com/rust-lang/futures-rs> |
| `getrandom` | 0.2.17 | MIT OR Apache-2.0 | <https://github.com/rust-random/getrandom> |
| `getrandom` | 0.3.4 | MIT OR Apache-2.0 | <https://github.com/rust-random/getrandom> |
| `hashbrown` | 0.15.5 | MIT OR Apache-2.0 | <https://github.com/rust-lang/hashbrown> |
| `hashbrown` | 0.17.1 | MIT OR Apache-2.0 | <https://github.com/rust-lang/hashbrown> |
| `hashlink` | 0.10.0 | MIT OR Apache-2.0 | <https://github.com/kyren/hashlink> |
| `http` | 1.4.2 | MIT OR Apache-2.0 | <https://github.com/hyperium/http> |
| `httparse` | 1.10.1 | MIT OR Apache-2.0 | <https://github.com/seanmonstar/httparse> |
| `http-body` | 1.0.1 | MIT | <https://github.com/hyperium/http-body> |
| `http-body-util` | 0.1.3 | MIT | <https://github.com/hyperium/http-body> |
| `httpdate` | 1.0.3 | MIT OR Apache-2.0 | <https://github.com/pyfisch/httpdate> |
| `http-range-header` | 0.4.2 | MIT | <https://github.com/MarcusGrass/parse-range-headers> |
| `hyper` | 1.10.1 | MIT | <https://github.com/hyperium/hyper> |
| `hyper-util` | 0.1.20 | MIT | <https://github.com/hyperium/hyper-util> |
| `indexmap` | 2.14.0 | Apache-2.0 OR MIT | <https://github.com/indexmap-rs/indexmap> |
| `itoa` | 1.0.18 | MIT OR Apache-2.0 | <https://github.com/dtolnay/itoa> |
| `jsonc-parser` | 0.34.0 | MIT | <https://github.com/dprint/jsonc-parser> |
| `libsqlite3-sys` | 0.35.0 | MIT | <https://github.com/rusqlite/rusqlite> |
| `log` | 0.4.34 | MIT OR Apache-2.0 | <https://github.com/rust-lang/log> |
| `matchit` | 0.8.4 | MIT AND BSD-3-Clause | <https://github.com/ibraheemdev/matchit> |
| `memchr` | 2.8.2 | Unlicense OR MIT | <https://github.com/BurntSushi/memchr> |
| `mime` | 0.3.17 | MIT OR Apache-2.0 | <https://github.com/hyperium/mime> |
| `mime_guess` | 2.0.5 | MIT | <https://github.com/abonander/mime_guess> |
| `mio` | 1.2.1 | MIT | <https://github.com/tokio-rs/mio> |
| `once_cell` | 1.21.4 | MIT OR Apache-2.0 | <https://github.com/matklad/once_cell> |
| `percent-encoding` | 2.3.2 | MIT OR Apache-2.0 | <https://github.com/servo/rust-url/> |
| `pin-project-lite` | 0.2.17 | Apache-2.0 OR MIT | <https://github.com/taiki-e/pin-project-lite> |
| `process-wrap` | 10.0.0 | Apache-2.0 OR MIT | <https://github.com/watchexec/process-wrap> |
| `proc-macro2` | 1.0.107 | MIT OR Apache-2.0 | <https://github.com/dtolnay/proc-macro2> |
| `quote` | 1.0.47 | MIT OR Apache-2.0 | <https://github.com/dtolnay/quote> |
| `ring` | 0.17.14 | Apache-2.0 AND ISC | <https://github.com/briansmith/ring> |
| `rusqlite` | 0.37.0 | MIT | <https://github.com/rusqlite/rusqlite> |
| `rustls` | 0.23.46 | Apache-2.0 OR ISC OR MIT | <https://github.com/rustls/rustls> |
| `rustls-pki-types` | 1.15.1 | MIT OR Apache-2.0 | <https://github.com/rustls/pki-types> |
| `rustls-webpki` | 0.103.16 | ISC | <https://github.com/rustls/webpki> |
| `ryu` | 1.0.23 | Apache-2.0 OR BSL-1.0 | <https://github.com/dtolnay/ryu> |
| `serde` | 1.0.228 | MIT OR Apache-2.0 | <https://github.com/serde-rs/serde> |
| `serde_core` | 1.0.228 | MIT OR Apache-2.0 | <https://github.com/serde-rs/serde> |
| `serde_derive` | 1.0.228 | MIT OR Apache-2.0 | <https://github.com/serde-rs/serde> |
| `serde_json` | 1.0.150 | MIT OR Apache-2.0 | <https://github.com/serde-rs/json> |
| `serde_path_to_error` | 0.1.20 | MIT OR Apache-2.0 | <https://github.com/dtolnay/path-to-error> |
| `serde_spanned` | 1.1.1 | MIT OR Apache-2.0 | <https://github.com/toml-rs/toml> |
| `serde_urlencoded` | 0.7.1 | MIT/Apache-2.0 | <https://github.com/nox/serde_urlencoded> |
| `slab` | 0.4.12 | MIT | <https://github.com/tokio-rs/slab> |
| `smallvec` | 1.15.2 | MIT OR Apache-2.0 | <https://github.com/servo/rust-smallvec> |
| `socket2` | 0.6.4 | MIT OR Apache-2.0 | <https://github.com/rust-lang/socket2> |
| `subtle` | 2.6.1 | BSD-3-Clause | <https://github.com/dalek-cryptography/subtle> |
| `syn` | 2.0.118 | MIT OR Apache-2.0 | <https://github.com/dtolnay/syn> |
| `sync_wrapper` | 1.0.2 | Apache-2.0 | <https://github.com/Actyx/sync_wrapper> |
| `tokio` | 1.52.3 | MIT | <https://github.com/tokio-rs/tokio> |
| `tokio-macros` | 2.7.0 | MIT | <https://github.com/tokio-rs/tokio> |
| `tokio-util` | 0.7.18 | MIT | <https://github.com/tokio-rs/tokio> |
| `toml` | 0.9.12+spec-1.1.0 | MIT OR Apache-2.0 | <https://github.com/toml-rs/toml> |
| `toml_datetime` | 0.7.5+spec-1.1.0 | MIT OR Apache-2.0 | <https://github.com/toml-rs/toml> |
| `toml_edit` | 0.24.1+spec-1.1.0 | MIT OR Apache-2.0 | <https://github.com/toml-rs/toml> |
| `toml_parser` | 1.1.2+spec-1.1.0 | MIT OR Apache-2.0 | <https://github.com/toml-rs/toml> |
| `toml_writer` | 1.1.1+spec-1.1.0 | MIT OR Apache-2.0 | <https://github.com/toml-rs/toml> |
| `tower` | 0.5.3 | MIT | <https://github.com/tower-rs/tower> |
| `tower-http` | 0.6.11 | MIT | <https://github.com/tower-rs/tower-http> |
| `tower-layer` | 0.3.3 | MIT | <https://github.com/tower-rs/tower> |
| `tower-service` | 0.3.3 | MIT | <https://github.com/tower-rs/tower> |
| `try-lock` | 0.2.5 | MIT | <https://github.com/seanmonstar/try-lock> |
| `unicase` | 2.9.0 | MIT OR Apache-2.0 | <https://github.com/seanmonstar/unicase> |
| `unicode-ident` | 1.0.24 | (MIT OR Apache-2.0) AND Unicode-3.0 | <https://github.com/dtolnay/unicode-ident> |
| `untrusted` | 0.9.0 | ISC | <https://github.com/briansmith/untrusted> |
| `ureq` | 3.1.4 | MIT OR Apache-2.0 | <https://github.com/algesten/ureq> |
| `ureq-proto` | 0.5.3 | MIT OR Apache-2.0 | <https://github.com/algesten/ureq-proto> |
| `utf-8` | 0.7.6 | MIT OR Apache-2.0 | <https://github.com/SimonSapin/rust-utf8> |
| `want` | 0.3.1 | MIT | <https://github.com/seanmonstar/want> |
| `webpki-roots` | 1.0.10 | CDLA-Permissive-2.0 | <https://github.com/rustls/webpki-roots> |
| `winapi-util` | 0.1.11 | Unlicense OR MIT | <https://github.com/BurntSushi/winapi-util> |
| `windows` | 0.62.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-collections` | 0.3.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-core` | 0.62.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-future` | 0.3.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-implement` | 0.60.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-interface` | 0.59.3 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-link` | 0.2.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-numerics` | 0.3.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-result` | 0.4.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-strings` | 0.5.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-sys` | 0.61.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-threading` | 0.2.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `winnow` | 0.7.15 | MIT | <https://github.com/winnow-rs/winnow> |
| `winnow` | 1.0.3 | MIT | <https://github.com/winnow-rs/winnow> |
| `zeroize` | 1.9.1 | Apache-2.0 OR MIT | <https://github.com/RustCrypto/utils> |
| `zmij` | 1.0.21 | MIT | <https://github.com/dtolnay/zmij> |

## 4. 表 1b：仅其它目标平台解析出的条件依赖（18 个 crate）

| crate | 版本 | 许可表达式（元数据原文） | 源码仓库 |
| --- | --- | --- | --- |
| `errno` | 0.3.14 | MIT OR Apache-2.0 | <https://github.com/lambda-fairy/rust-errno> |
| `libc` | 0.2.186 | MIT OR Apache-2.0 | <https://github.com/rust-lang/libc> |
| `nix` | 0.31.3 | MIT | <https://github.com/nix-rust/nix> |
| `r-efi` | 5.3.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later | <https://github.com/r-efi/r-efi> |
| `signal-hook-registry` | 1.4.8 | MIT OR Apache-2.0 | <https://github.com/vorner/signal-hook> |
| `wasi` | 0.11.1+wasi-snapshot-preview1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | <https://github.com/bytecodealliance/wasi> |
| `wasip2` | 1.0.4+wasi-0.2.12 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | <https://github.com/bytecodealliance/wasi-rs> |
| `windows_aarch64_gnullvm` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows_aarch64_msvc` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows_i686_gnu` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows_i686_gnullvm` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows_i686_msvc` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows_x86_64_gnu` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows_x86_64_gnullvm` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows_x86_64_msvc` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-sys` | 0.52.0 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `windows-targets` | 0.52.6 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| `wit-bindgen` | 0.57.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | <https://github.com/bytecodealliance/wit-bindgen> |

## 5. 表 2：npm 生产依赖（`web/`，107 个包）

| 包 | 版本 | 许可表达式（包元数据原文） | 源码仓库 |
| --- | --- | --- | --- |
| `@types/debug` | 4.1.13 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/estree` | 1.0.9 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/estree-jsx` | 1.0.5 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/hast` | 3.0.5 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/mdast` | 4.0.4 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/ms` | 2.1.0 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/react` | 19.3.0 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/unist` | 2.0.11 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@types/unist` | 3.0.3 | MIT | <https://github.com/DefinitelyTyped/DefinitelyTyped> |
| `@ungap/structured-clone` | 1.4.0 | ISC | <https://github.com/ungap/structured-clone> |
| `bail` | 2.0.2 | MIT | <https://github.com/wooorm/bail> |
| `ccount` | 2.0.1 | MIT | <https://github.com/wooorm/ccount> |
| `character-entities` | 2.0.2 | MIT | <https://github.com/wooorm/character-entities> |
| `character-entities-html4` | 2.1.0 | MIT | <https://github.com/wooorm/character-entities-html4> |
| `character-entities-legacy` | 3.0.0 | MIT | <https://github.com/wooorm/character-entities-legacy> |
| `character-reference-invalid` | 2.0.1 | MIT | <https://github.com/wooorm/character-reference-invalid> |
| `comma-separated-tokens` | 2.0.3 | MIT | <https://github.com/wooorm/comma-separated-tokens> |
| `csstype` | 3.2.3 | MIT | <https://github.com/frenic/csstype> |
| `debug` | 4.4.3 | MIT | <https://github.com/debug-js/debug> |
| `decode-named-character-reference` | 1.3.0 | MIT | <https://github.com/wooorm/decode-named-character-reference> |
| `dequal` | 2.0.3 | MIT | <https://github.com/lukeed/dequal> |
| `devlop` | 1.1.0 | MIT | <https://github.com/wooorm/devlop> |
| `escape-string-regexp` | 5.0.0 | MIT | <https://github.com/sindresorhus/escape-string-regexp> |
| `estree-util-is-identifier-name` | 3.0.0 | MIT | <https://github.com/syntax-tree/estree-util-is-identifier-name> |
| `extend` | 3.0.2 | MIT | <https://github.com/justmoon/node-extend> |
| `hast-util-to-jsx-runtime` | 2.3.6 | MIT | <https://github.com/syntax-tree/hast-util-to-jsx-runtime> |
| `hast-util-whitespace` | 3.0.0 | MIT | <https://github.com/syntax-tree/hast-util-whitespace> |
| `html-url-attributes` | 3.0.1 | MIT | <https://github.com/rehypejs/rehype-minify/tree/main/packages/html-url-attributes> |
| `inline-style-parser` | 0.2.7 | MIT | <https://github.com/remarkablemark/inline-style-parser> |
| `is-alphabetical` | 2.0.1 | MIT | <https://github.com/wooorm/is-alphabetical> |
| `is-alphanumerical` | 2.0.1 | MIT | <https://github.com/wooorm/is-alphanumerical> |
| `is-decimal` | 2.0.1 | MIT | <https://github.com/wooorm/is-decimal> |
| `is-hexadecimal` | 2.0.1 | MIT | <https://github.com/wooorm/is-hexadecimal> |
| `is-plain-obj` | 4.1.0 | MIT | <https://github.com/sindresorhus/is-plain-obj> |
| `longest-streak` | 3.1.0 | MIT | <https://github.com/wooorm/longest-streak> |
| `lucide-react` | 0.468.0 | ISC | <https://github.com/lucide-icons/lucide> |
| `markdown-table` | 3.0.4 | MIT | <https://github.com/wooorm/markdown-table> |
| `mdast-util-find-and-replace` | 3.0.3 | MIT | <https://github.com/syntax-tree/mdast-util-find-and-replace> |
| `mdast-util-from-markdown` | 2.1.0 | MIT | <https://github.com/syntax-tree/mdast-util-from-markdown> |
| `mdast-util-gfm` | 3.1.0 | MIT | <https://github.com/syntax-tree/mdast-util-gfm> |
| `mdast-util-gfm-autolink-literal` | 2.0.1 | MIT | <https://github.com/syntax-tree/mdast-util-gfm-autolink-literal> |
| `mdast-util-gfm-footnote` | 2.1.0 | MIT | <https://github.com/syntax-tree/mdast-util-gfm-footnote> |
| `mdast-util-gfm-strikethrough` | 2.0.1 | MIT | <https://github.com/syntax-tree/mdast-util-gfm-strikethrough> |
| `mdast-util-gfm-table` | 2.0.0 | MIT | <https://github.com/syntax-tree/mdast-util-gfm-table> |
| `mdast-util-gfm-task-list-item` | 2.0.0 | MIT | <https://github.com/syntax-tree/mdast-util-gfm-task-list-item> |
| `mdast-util-mdx-expression` | 2.0.1 | MIT | <https://github.com/syntax-tree/mdast-util-mdx-expression> |
| `mdast-util-mdxjs-esm` | 2.0.1 | MIT | <https://github.com/syntax-tree/mdast-util-mdxjs-esm> |
| `mdast-util-mdx-jsx` | 3.2.0 | MIT | <https://github.com/syntax-tree/mdast-util-mdx-jsx> |
| `mdast-util-phrasing` | 4.1.0 | MIT | <https://github.com/syntax-tree/mdast-util-phrasing> |
| `mdast-util-to-hast` | 13.2.1 | MIT | <https://github.com/syntax-tree/mdast-util-to-hast> |
| `mdast-util-to-markdown` | 2.2.0 | MIT | <https://github.com/syntax-tree/mdast-util-to-markdown> |
| `mdast-util-to-string` | 4.0.0 | MIT | <https://github.com/syntax-tree/mdast-util-to-string> |
| `micromark` | 4.0.3 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark> |
| `micromark-core-commonmark` | 2.0.4 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-core-commonmark> |
| `micromark-extension-gfm` | 3.0.0 | MIT | <https://github.com/micromark/micromark-extension-gfm> |
| `micromark-extension-gfm-autolink-literal` | 2.1.0 | MIT | <https://github.com/micromark/micromark-extension-gfm-autolink-literal> |
| `micromark-extension-gfm-footnote` | 2.1.0 | MIT | <https://github.com/micromark/micromark-extension-gfm-footnote> |
| `micromark-extension-gfm-strikethrough` | 2.1.0 | MIT | <https://github.com/micromark/micromark-extension-gfm-strikethrough> |
| `micromark-extension-gfm-table` | 2.1.2 | MIT | <https://github.com/micromark/micromark-extension-gfm-table> |
| `micromark-extension-gfm-tagfilter` | 2.0.0 | MIT | <https://github.com/micromark/micromark-extension-gfm-tagfilter> |
| `micromark-extension-gfm-task-list-item` | 2.1.0 | MIT | <https://github.com/micromark/micromark-extension-gfm-task-list-item> |
| `micromark-factory-destination` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-factory-destination> |
| `micromark-factory-label` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-factory-label> |
| `micromark-factory-space` | 2.1.0 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-factory-space> |
| `micromark-factory-title` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-factory-title> |
| `micromark-factory-whitespace` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-factory-whitespace> |
| `micromark-util-character` | 2.1.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-character> |
| `micromark-util-chunked` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-chunked> |
| `micromark-util-classify-character` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-classify-character> |
| `micromark-util-combine-extensions` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-combine-extensions> |
| `micromark-util-decode-numeric-character-reference` | 2.0.2 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-decode-numeric-character-reference> |
| `micromark-util-decode-string` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-decode-string> |
| `micromark-util-edit-map` | 1.0.0 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-edit-map> |
| `micromark-util-encode` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-encode> |
| `micromark-util-html-tag-name` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-html-tag-name> |
| `micromark-util-normalize-identifier` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-normalize-identifier> |
| `micromark-util-resolve-all` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-resolve-all> |
| `micromark-util-sanitize-uri` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-sanitize-uri> |
| `micromark-util-subtokenize` | 2.1.0 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-subtokenize> |
| `micromark-util-symbol` | 2.0.1 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-symbol> |
| `micromark-util-types` | 2.0.3 | MIT | <https://github.com/micromark/micromark/tree/main/packages/micromark-util-types> |
| `ms` | 2.1.3 | MIT | <https://github.com/vercel/ms> |
| `parse-entities` | 4.0.2 | MIT | <https://github.com/wooorm/parse-entities> |
| `property-information` | 7.2.0 | MIT | <https://github.com/wooorm/property-information> |
| `react` | 19.3.1 | MIT | <https://github.com/react/react> |
| `react-dom` | 19.3.1 | MIT | <https://github.com/react/react> |
| `react-markdown` | 10.1.0 | MIT | <https://github.com/remarkjs/react-markdown> |
| `remark-gfm` | 4.0.1 | MIT | <https://github.com/remarkjs/remark-gfm> |
| `remark-parse` | 11.0.0 | MIT | <https://github.com/remarkjs/remark/tree/main/packages/remark-parse> |
| `remark-rehype` | 11.1.2 | MIT | <https://github.com/remarkjs/remark-rehype> |
| `remark-stringify` | 11.0.0 | MIT | <https://github.com/remarkjs/remark/tree/main/packages/remark-stringify> |
| `scheduler` | 0.28.0 | MIT | <https://github.com/react/react> |
| `space-separated-tokens` | 2.0.2 | MIT | <https://github.com/wooorm/space-separated-tokens> |
| `stringify-entities` | 4.0.4 | MIT | <https://github.com/wooorm/stringify-entities> |
| `style-to-js` | 1.1.21 | MIT | <https://github.com/remarkablemark/style-to-js> |
| `style-to-object` | 1.0.14 | MIT | <https://github.com/remarkablemark/style-to-object> |
| `trim-lines` | 3.0.1 | MIT | <https://github.com/wooorm/trim-lines> |
| `trough` | 2.2.0 | MIT | <https://github.com/wooorm/trough> |
| `unified` | 11.0.5 | MIT | <https://github.com/unifiedjs/unified> |
| `unist-util-is` | 6.0.1 | MIT | <https://github.com/syntax-tree/unist-util-is> |
| `unist-util-position` | 5.0.0 | MIT | <https://github.com/syntax-tree/unist-util-position> |
| `unist-util-stringify-position` | 4.0.0 | MIT | <https://github.com/syntax-tree/unist-util-stringify-position> |
| `unist-util-visit` | 5.1.0 | MIT | <https://github.com/syntax-tree/unist-util-visit> |
| `unist-util-visit-parents` | 6.0.2 | MIT | <https://github.com/syntax-tree/unist-util-visit-parents> |
| `vfile` | 6.0.3 | MIT | <https://github.com/vfile/vfile> |
| `vfile-message` | 4.0.3 | MIT | <https://github.com/vfile/vfile-message> |
| `zwitch` | 2.0.4 | MIT | <https://github.com/wooorm/zwitch> |

## 6. 需特别处理

判定口径：许可表达式只要不完全由 MIT / Apache-2.0 / BSD / ISC / Zlib / Unicode 构成，或虽是白名单内的组合但附加了额外义务（AND、数据许可、静态编译的第三方代码），都列在这里。

### 6.1 Rust · 表 1

| 组件 | 版本 | 许可表达式（原文） | 为什么需要特别处理 |
| --- | --- | --- | --- |
| `webpki-roots` | 1.0.10 | CDLA-Permissive-2.0 | 这不是软件许可而是**数据许可**（Mozilla 根证书清单），不在白名单内。要求保留版权与许可声明，且不得暗示 Mozilla 背书。发行时必须附 CDLA-Permissive-2.0 文本。 |
| `ryu` | 1.0.23 | Apache-2.0 OR BSL-1.0 | 含 **BSL-1.0**（Boost），不在白名单内。属 OR 表达式，可只按 Apache-2.0 履行，不承担 Boost 条款；清单中应标注所选路径。 |
| `memchr` | 2.8.2 | Unlicense OR MIT | **Unlicense** 是公有领域奉献（放弃版权），不在白名单内。OR 可择 MIT；建议按 MIT 履行并附 MIT 文本，避免「无许可声明」的外观。 |
| `winapi-util` | 0.1.11 | Unlicense OR MIT | 同上；仅 Windows 目标使用。 |
| `unicode-ident` | 1.0.24 | (MIT OR Apache-2.0) AND Unicode-3.0 | 三项都在白名单内，但为 **AND**：除 MIT/Apache-2.0 外还须满足 **Unicode-3.0** 的声明保留要求（不得移除版权与许可声明）。无需额外授权，但声明必须齐全。 |
| `ring` | 0.17.14 | Apache-2.0 AND ISC | 两个许可都在白名单内，但 **AND** 要求 **两份声明同时随附**，不能只挑一个。 |
| `rustls` | 0.23.46 | Apache-2.0 OR ISC OR MIT | 三项都在白名单内；OR 只需择一。建议清单统一记为 Apache-2.0，减少随附文本数量。 |
| `matchit` | 0.8.4 | MIT AND BSD-3-Clause | 两者都在白名单内，但 **AND** 须同时附 MIT 与 BSD-3-Clause 文本；BSD 还要求保留免责声明，不得以「MIT 已覆盖」为由省略。 |
| `libsqlite3-sys` | 0.35.0 | MIT | 元数据只覆盖 Rust 绑定的 MIT。本仓库启用 `bundled` 特性（`prismlab-application`、`prismlab-collaboration`、`prismlab-web` 都写 `rusqlite = { features = ["bundled", ...] }`），会把 **SQLite 的 C 源码静态编入二进制**。SQLite 本体属**公有领域**，其 public-domain blessing 文本必须随附——这一点包元数据里完全体现不出来，只能人工补。 |
| `fallible-iterator` | 0.3.0 | MIT/Apache-2.0 | 旧式斜杠写法，**不是合法 SPDX 表达式**。语义等同 MIT 或 Apache-2.0（都在白名单），保留原文即可；但自动许可扫描工具可能报「未知表达式」，需在 CI 规则里显式允许。 |
| `fallible-streaming-iterator` | 0.1.9 | MIT/Apache-2.0 | 同上。 |
| `serde_urlencoded` | 0.7.1 | MIT/Apache-2.0 | 同上。 |

### 6.2 Rust · 表 1b（目标条件依赖）

| 组件 | 版本 | 许可表达式（原文） | 为什么需要特别处理 |
| --- | --- | --- | --- |
| `r-efi` | 5.3.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later | 全仓库唯一出现 **LGPL-2.1-or-later** 的条目。因为是 OR，可选择 MIT / Apache-2.0 从而**不触发 LGPL 的传染性义务**；只有下游主动选择 LGPL 分支时才需遵守。仅 UEFI 目标解析，本发行物不链接，但不得删除该选项的声明。 |
| `wasi` | 0.11.1+wasi-snapshot-preview1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 主表达式带 **LLVM 例外**（不在白名单内）。OR 中另有纯 Apache-2.0 与 MIT 可选，按纯 Apache-2.0 履行即可；仅 wasm 目标解析，本发行物不链接。 |
| `wasip2` | 1.0.4+wasi-0.2.12 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 同上。 |
| `wit-bindgen` | 0.57.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 同上。 |

### 6.3 npm · 表 2

无。107 个包全部是 `MIT`（105）或 `ISC`（2），都在白名单内，无 MPL / CDLA / OpenSSL / LGPL，也无缺少许可信息的包。

## 7. 固定说明：Magpie

渠道配置移植参考了 Magpie（`repo/magpie`，MIT 许可）。PrismLab 发行时须随附 Magpie 的版权声明与 MIT 许可全文。

## 8. 未覆盖 / 后续待办

- **未附许可全文**：正式发行前需补齐每个条目的 LICENSE 文本（可脚本从各包仓库或 vendored crate 目录抓取）。表 6.1 里 `webpki-roots`（CDLA）、`matchit`（BSD-3-Clause）、`ring`（Apache + ISC）三处的文本不能漏。
- **SQLite blessing**：见 6.1 的 `libsqlite3-sys`，需单独补一段公有领域声明。
- **`repo/` 参考仓库**（orca、vibe-kanban、grok-build、hermes-agent 等）不随 PrismLab 发行，故不入表；若日后直接复制其代码，须单独登记。Magpie 的处理见 §7。
- **前端实际打包图**：表 2 是 `npm ls` 声明的生产依赖；`vite build` 经 tree-shaking 后可能少于 107 个包。若要逐字节对应发行产物，应在构建产物上再核一次。
- **建议自动化**：CI 增加 `cargo deny check licenses`（或 `cargo about`）与 npm 侧 `license-checker`，把本文变成可校验的生成物，避免手工清单漂移。

## 9. 2026-11-05：Windows 系统目录选择增补

认证本地服务新增现存目录选择功能。以下两项为 Windows 正常依赖中新增的组件，许可与版本按下载的 crate manifest 核准；原有依赖版本未升级。`rfd` 只作为 Windows target dependency，关闭默认 features；锁文件为跨目标解析保留的 macOS/wasm 条目不意味着本项目在这些平台启用了目录选择。

| crate | 版本 | 许可表达式（元数据原文） | 源码仓库 |
| --- | --- | --- | --- |
| `rfd` | 0.17.2 | MIT | <https://github.com/PolyMeilex/rfd> |
| `raw-window-handle` | 0.6.2 | MIT OR Apache-2.0 OR Zlib（本项选择 MIT） | <https://github.com/rust-windowing/raw-window-handle> |

两项组件的 MIT 文本相同，分别保留以下上游版权行：

```text
rfd 0.17.2
Copyright (c) 2022 Bartłomiej Maryńczak

raw-window-handle 0.6.2
Copyright (c) 2019 Osspial

MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## 10. 2026-11-12：内置技能包（`resources/builtin/skills/`）

资源库的“内置”技能是随程序分发的第三方文本，编译时嵌入 `prismlab-host`。每个包目录保留来源仓库的许可全文（`LICENSE`）和 `pack.json`（来源地址、提交、版权行、未收录文件数）；技能目录自带的 `LICENSE`、`NOTICE` 一并保留。文本按来源原样收录，只统一了换行符。收录规则见 [`resources/builtin/README.md`](resources/builtin/README.md)。

| 包 | 技能数 | 许可 | 版权行 | 来源 | 提交 |
| --- | --- | --- | --- | --- | --- |
| `anti-defensive` | 2 | MIT | Copyright (c) 2026 Adkid-Zephyr | <https://github.com/Adkid-Zephyr/anti-defensive-writing-Skill> | `82d31402caa0` |
| `ccfa` | 18 | MIT | Copyright (c) 2026 Chaoyue Li | <https://github.com/mikubaka88/CCFA-Skills> | `91ca9e280169` |
| `figure-prompt` | 2 | MIT | Copyright (c) 2026 LigphiDonk | <https://github.com/LigphiDonk/academic-figure-generator> | `0a2bec6bb56d` |
| `hermes-dev` | 11 | MIT | Copyright (c) 2025 Nous Research | <https://github.com/NousResearch/hermes-agent> | `e782db3f00b3` |
| `hermes-ml` | 23 | MIT | Copyright (c) 2025 Nous Research | <https://github.com/NousResearch/hermes-agent> | `e782db3f00b3` |
| `hermes-research` | 4 | MIT | Copyright (c) 2025 Nous Research | <https://github.com/NousResearch/hermes-agent> | `e782db3f00b3` |
| `open-science` | 7 | MIT | Copyright (c) 2026 AI4S Workbench contributors | <https://github.com/ai4s-research/open-science> | `e05d7bf988eb` |
| `paper-review` | 1 | MIT | Copyright (c) 2026 paper-review.skill contributors | <https://github.com/jam-cc/paper-review.skill> | `bb9900ff7a95` |
| `paper-skills` | 2 | MIT | Copyright (c) 2025 Li Shixiong | <https://github.com/lishix520/academic-paper-skills> | `c325557646e9` |
| `paper-writing` | 1 | MIT | Copyright (c) 2026 Master-cai | <https://github.com/Master-cai/Research-Paper-Writing-Skills> | `77e7c2c1ba06` |
| `pocock-skills` | 3 | MIT | Copyright (c) 2026 Matt Pocock | <https://github.com/mattpocock/skills> | `84fdeffd12f2` |
| `research-writing` | 19 | MIT | Copyright (c) 2026 旬常 | <https://github.com/Norman-bury/research-writing-skill> | `6f7959554b46` |
| `rovai` | 1 | MIT | Copyright (c) 2026 rovai-ai contributors | <https://github.com/murray17/rovai-ai> | `913b46095cd2` |

补充说明：

- 三个 `hermes-*` 包是从 hermes-agent 的 `skills/` 与 `optional-skills/` 中挑选的 38 个技能。各技能的 frontmatter 都声明 `license: MIT`，并在 `author` 字段写明原作者；`hermes-ml` 中 22 个由 Orchestra Research 撰写，`hermes-dev` 中有标明改编自 obra/superpowers、Matt Pocock、Cocoon AI 等来源的技能。`ast-grep`（Copyright (c) 2026 Yeongyu Kim）和 `pr-lens`（Copyright (c) 2026 Coldtea AI）自带的 MIT 许可文件保留在各自目录。
- `pocock-skills` 取自 rovai-ai（MIT，`913b46095cd2`）随附的改编版本：rovai-ai 收窄了 `SKILL.md` 的描述并增加了展示用的 `agents/openai.yaml`，其余文件与上游一致；各技能目录的 `NOTICE` 记录了上游提交与目录。
- 没有收录的集合：`repo/skill/academic-research-skills` 与 `academic-research-skills-codex`（CC BY-NC 4.0，不允许随可能商用的程序分发）；`awesome-ai-research-writing`、`oral-paper-skill`、`paperskills`（没有许可文件）。
- 许可判断依据各来源仓库的许可文件和技能自述的 `license` 字段；没有逐个文件核对其内容是否另有出处。发现某个技能内含不属于该许可的第三方内容时应移除，CCFA 的范文论文全文就是这样排除的。

内置的 32 个 MCP 模板（`resources/builtin/mcp/catalog.json`）只是启动方式的说明，不随程序分发任何服务器代码：用户添加并允许后，由 `npx` 或 `uvx` 从 npm、PyPI 取得写明的固定版本，或连接写明的远程地址。各服务器的许可记在模板的 `license` 字段。

## 11. 2026-11-14：全文搜索、目录刷新与本地阅读组件

本次增补按当前锁文件、缓存 crate manifest 与已安装 npm 包登记；第 2–6 节的数量仍对应原采集日期。

| 直接组件 | 版本 | 用途 | 元数据许可／本次选择 | 完整许可 |
| --- | --- | --- | --- | --- |
| `ignore` | 0.4.34 | 工作区搜索的 gitignore 与目录遍历 | Unlicense OR MIT／MIT | `docs/licenses/IGNORE-MIT.txt` |
| `winreg` | 0.55.0 | Windows 只读公共搜索目录刷新 | MIT | `docs/licenses/WINREG-MIT.txt` |
| `remark-math` | 6.0.0 | Markdown 数学语法 | MIT | `docs/licenses/REMARK-MATH-MIT.txt` |
| `rehype-katex` | 7.0.1 | 数学节点排版转换 | MIT | 同上 |
| `katex` | 0.16.47 | 本地公式与字体 | MIT | `docs/licenses/KATEX-MIT.txt` |
| `mermaid` | 11.17.2 | 本地图表绘制 | MIT | `docs/licenses/MERMAID-MIT.txt` |
| `dompurify` | 3.4.17 | 静态 SVG 与图表净化 | Apache-2.0 OR MPL-2.0／Apache-2.0 | `docs/licenses/DOMPURIFY-APACHE-2.0.txt` |

Rust 锁文件新增的搜索传递包为 `aho-corasick 1.1.5`、`bstr 1.13.1`、`crossbeam-deque 0.8.8`、`crossbeam-epoch 0.9.21`、`crossbeam-utils 0.8.23`、`globset 0.4.21`、`regex-automata 0.4.18`、`regex-syntax 0.8.11`、`same-file 1.0.6` 与 `walkdir 2.5.0`；另由 `winreg` 引入 `windows-sys 0.59.0`。这些组件均提供 MIT 或 MIT/Apache-2.0 选项，保留原许可表达式于缓存 manifest 与锁定依赖清单。`ignore` 与 `globset` 的最高声明 MSRV 为 1.88，低于本工程 1.90；`winreg` 与此次 `windows-sys` 为 1.60。

公式/图表组件的版本、作者与许可全文见 `web/THIRD_PARTY_NOTICES.md`。KaTeX 字体随构建保存在本地；Mermaid 的图形模块按需加载。SVG/Notebook 阅读不执行产物代码。上述组件不调用模型或自动下载外部图形资源。

## 12. 2026-11-15：所属进程CPU／内存观察

所属进程树采用安全`win32job`查询：原生进程在既有挂起启动点加入只读观测Job，成员查询包含祖先已退出的孤儿及嵌套Job。CPU／RSS由固定的Windows .NET读取器取得成功计数，采样不改变任务或进程控制。

| 直接组件 | 版本 | 元数据许可 | 完整许可与来源 |
| --- | --- | --- | --- |
| `win32job` | 2.1.0 | MIT OR Apache-2.0／本次选择MIT | [WIN32JOB-MIT.txt](docs/licenses/WIN32JOB-MIT.txt)；[上游](https://github.com/ohadravid/win32job-rs)；Ohad Ravid |

本次有效锁定增量为3个外部包。`win32job`仅Windows启用，复用已有`windows 0.62.2`；其余两项如下。原有锁包未移除或升级，先前研究阶段的`sysinfo`增量已全部撤出。`win32job 2.1.0`采用edition2021、未声明MSRV，使用本工程Rust1.90构建；两项`thiserror`声明MSRV1.61。

| crate | 版本 | 元数据许可表达式／完整许可 |
| --- | --- | --- |
| `thiserror` | 1.0.69 | MIT OR Apache-2.0／[THISERROR-MIT.txt](docs/licenses/THISERROR-MIT.txt)；David Tolnay |
| `thiserror-impl` | 1.0.69 | MIT OR Apache-2.0／同上；David Tolnay |

两份完整许可随原`docs/licenses/*.txt`入口复制到候选`licenses/`。有效增量及确切manifest来源见[资源依赖记录](.workflow/implementation/TAKEOVER-2026-11-14-prepared-batches/evidence/process-resources-license-increment.json)；早期`sysinfo-locked-license-increment.json`保留为研究记录，§2–6的统计保持原采集日期。

## 13. 2026-11-15：逐服务 MCP OAuth

`oauth2` 5.0.0 提供授权码、PKCE、CSRF 与刷新令牌请求，关闭默认 features，以 `SyncHttpClient` 接已有 `ureq` 3.1.4。此次没有引入第二套 HTTP 客户端或改变既有 MCP 初始化协议。

| 组件 | 版本 | 元数据许可／本次选择 | 完整许可 |
| --- | --- | --- | --- |
| `oauth2` | 5.0.0 | MIT OR Apache-2.0／MIT | [OAUTH2-OAUTH2-LICENSE.txt](docs/licenses/OAUTH2-OAUTH2-LICENSE.txt)，上游版权行 Alex Crichton |
| `url`／`idna` 及其他可选 MIT 的传递组件 | 按锁文件 | 各自元数据表达式／MIT | `docs/licenses/OAUTH2-*-LICENSE.txt`；有独立 `COPYRIGHT` 的包同时保留该文本 |
| ICU4X、`litemap`、`potential_utf`、`tinystr`、`writeable`、`yoke`、`zerofrom`、`zerotrie`、`zerovec` 及对应派生组件 | 按锁文件 | Unicode-3.0 | 各自 `OAUTH2-*-LICENSE.txt`，含 Unicode 及 ICU 来源版权行 |

有效锁定增量为 38 个外部包，原锁定包未移除或升级；当前 Windows 服务正常依赖包含其中 33 个，其余为跨目标或未启用的派生条目。完整版本、源仓库、MSRV、目标归属及许可文本映射见[OAuth 依赖清单](.workflow/implementation/TAKEOVER-2026-11-14-prepared-batches/evidence/oauth2-locked-license-increment.json)。新增包最高声明 MSRV 为 1.88，工程使用 Rust 1.90。

43 份许可与版权文本从已解析的 crate 原文件保留，沿现有 `docs/licenses/*.txt` 构建入口分发到候选 `licenses/`。第 2–6 节的原统计保持原采集日期。
