# UI source notices

`src/components/ui/button.tsx` adapts the shadcn/ui new-york Button pattern (Radix Slot and CVA) for PrismLab's existing button contract, semantic tokens and control sizes.

Source: https://ui.shadcn.com/r/styles/new-york-v4/button.json (read 2026-11-02).

## shadcn/ui — MIT

Copyright (c) 2023 shadcn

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

Package dependencies retain their own licenses in their distributed packages and the locked dependency inventory.

## Radix UI Tooltip — MIT

`@radix-ui/react-tooltip` 1.4.1 supplies the tooltip's keyboard, hover, dismissal and collision behavior. PrismLab's `src/ui/Hint.tsx` composes the package with the existing icon controls and theme. The package license is included at `node_modules/@radix-ui/react-tooltip/LICENSE` and recorded in the lockfile.

Gugu and Superset were read for interaction references; their component code and assets were not copied. The Apple Style and KokonutUI references informed spacing and hierarchy, with styles implemented against PrismLab's semantic tokens.

## 本地公式、图表与静态产物阅读（2026-11-14）

| 组件 | 锁定版本 | 用途 | 许可与版权 |
| --- | --- | --- | --- |
| `remark-math` | 6.0.0 | Markdown 行内与块级数学语法 | MIT，Copyright (c) Junyoung Choi |
| `rehype-katex` | 7.0.1 | 将数学节点交给 KaTeX | MIT，Copyright (c) Junyoung Choi |
| `katex` | 0.16.47 | 本地公式排版及随附字体 | MIT，Copyright (c) 2013–2020 Khan Academy and other contributors |
| `mermaid` | 11.17.2 | 按需加载的本地图表绘制 | MIT，Copyright (c) 2014–2022 Knut Sveidqvist |
| `dompurify` | 3.4.17 | Mermaid 与 SVG 静态标记净化 | 选择 Apache-2.0，Copyright (c) Cure53 and other contributors |

完整许可见 `docs/licenses/REMARK-MATH-MIT.txt`（同时适用于 `rehype-katex`）、`KATEX-MIT.txt`、`MERMAID-MIT.txt` 与 `DOMPURIFY-APACHE-2.0.txt`。构建产物在 `licenses/` 保留这些文本与本通知。版本与传递依赖固定于 `package-lock.json`。

`remark-math` 与 `rehype-katex` 的已安装 README 均指向同一 [MIT 许可](https://github.com/remarkjs/remark-math/blob/main/license)。其余许可文本来自对应已安装包。

## MCP OAuth 服务依赖（2026-11-15）

配套本地服务使用 `oauth2` 5.0.0（MIT OR Apache-2.0，本次选择 MIT），通过已有 `ureq` 3.1.4 完成逐服务授权。新增依赖的 MIT、Unicode-3.0 和独立版权文本随构建保存在 `licenses/OAUTH2-*.txt`；版本与目标归属见根目录 `THIRD_PARTY_NOTICES.md` 第 13 节及 OAuth 锁定依赖清单。
