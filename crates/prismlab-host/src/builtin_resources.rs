//! Skills and MCP server templates shipped with PrismLab (`resources/builtin`
//! at the repository root, embedded by the build script).
//!
//! A built-in Skill is text an Agent reads when its task calls for it; nothing
//! here installs it into an Agent or changes a native configuration. A
//! built-in MCP entry is a template: it becomes usable only after the user
//! saves it to the resource library and allows its use. Third-party packs keep
//! their licence file and source (`pack.json`, `LICENSE`).

use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use serde::{Deserialize, Serialize};

include!(concat!(env!("OUT_DIR"), "/builtin_resources.rs"));

#[derive(Debug, Clone, Serialize)]
pub struct BuiltinSkill {
    /// Stable identifier, `builtin-<pack>-<folder>`.
    pub id: String,
    pub pack: String,
    pub folder: String,
    /// The name its own SKILL.md declares.
    pub name: String,
    /// The name shown to the user (`titles.json`), else `name`.
    pub title: String,
    /// One or two sentences on what it is for (`titles.json`), may be empty.
    pub summary: String,
    /// The description its own SKILL.md declares.
    pub description: String,
    pub category: String,
    pub license: String,
    pub copyright: String,
    pub source: String,
    /// Paths inside the skill's folder, with their size in bytes.
    pub files: Vec<BuiltinFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuiltinFile {
    pub path: &'static str,
    pub byte_length: usize,
}

/// A variable the server reads; only its name and purpose are shipped.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMcpVariable {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    pub description: String,
}

/// How to start or reach one well-known MCP server. The user reviews and
/// saves it; a template alone never runs anything.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMcp {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    /// `stdio` or `http`.
    pub transport: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub env: Vec<BuiltinMcpVariable>,
    /// Request headers of an HTTP server the user fills in.
    #[serde(default)]
    pub headers: Vec<BuiltinMcpVariable>,
    /// What must already be installed (`Node.js`, `uv`, …).
    #[serde(default)]
    pub requires: Option<String>,
    pub homepage: String,
    #[serde(default)]
    pub license: Option<String>,
    /// What leaves this machine when the server is used.
    #[serde(default)]
    pub data_flow: Option<String>,
}

#[derive(Debug)]
pub struct BuiltinResources {
    pub skills: Vec<BuiltinSkill>,
    pub mcp: Vec<BuiltinMcp>,
}

#[derive(Deserialize)]
struct Pack {
    category: String,
    license: String,
    copyright: String,
    source: String,
}

#[derive(Deserialize)]
struct McpCatalog {
    servers: Vec<BuiltinMcp>,
}

#[derive(Deserialize)]
struct Title {
    title: String,
    summary: String,
}

fn file(path: &str) -> Option<&'static [u8]> {
    BUILTIN_FILES
        .binary_search_by(|(name, _)| (*name).cmp(path))
        .ok()
        .map(|index| BUILTIN_FILES[index].1)
}

/// `name` and `description` of a SKILL.md frontmatter. Only the forms the
/// shipped packs use are read: a plain or quoted scalar on the key's line, or
/// a folded/literal block on the indented lines below it.
fn frontmatter(text: &str, key: &str) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.strip_prefix("---")?.lines().skip(1).peekable();
    while let Some(line) = lines.next() {
        if line.trim_end() == "---" {
            return None;
        }
        let Some(rest) = line
            .strip_prefix(key)
            .and_then(|rest| rest.strip_prefix(':'))
        else {
            continue;
        };
        let value = rest.trim();
        let value = if matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
            let mut block = Vec::new();
            while let Some(next) = lines.peek() {
                if !next.starts_with(' ') && !next.trim().is_empty() {
                    break;
                }
                block.push(next.trim());
                lines.next();
            }
            block.join(" ")
        } else if value.starts_with('"') {
            serde_json::from_str::<String>(value)
                .unwrap_or_else(|_| value.trim_matches('"').to_owned())
        } else if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            value[1..value.len() - 1].replace("''", "'")
        } else {
            value.to_owned()
        };
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        return (!value.is_empty()).then_some(value);
    }
    None
}

fn identifier(pack: &str, folder: &str) -> String {
    let raw = if pack == folder {
        format!("builtin-{pack}")
    } else {
        format!("builtin-{pack}-{folder}")
    };
    raw.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .take(96)
        .collect()
}

fn load() -> BuiltinResources {
    let titles = file("skills/titles.json")
        .and_then(|bytes| {
            serde_json::from_slice::<std::collections::BTreeMap<String, Title>>(bytes).ok()
        })
        .unwrap_or_default();
    let mut skills = Vec::new();
    for (path, bytes) in BUILTIN_FILES {
        // skills/<pack>/<folder>/SKILL.md
        let parts = path.split('/').collect::<Vec<_>>();
        let ["skills", pack, folder, "SKILL.md"] = parts.as_slice() else {
            continue;
        };
        let Some(pack_record) = file(&format!("skills/{pack}/pack.json"))
            .and_then(|bytes| serde_json::from_slice::<Pack>(bytes).ok())
        else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let prefix = format!("skills/{pack}/{folder}/");
        let files = BUILTIN_FILES
            .iter()
            .filter_map(|(name, bytes)| {
                name.strip_prefix(prefix.as_str()).map(|path| BuiltinFile {
                    path,
                    byte_length: bytes.len(),
                })
            })
            .collect();
        let name = frontmatter(text, "name").unwrap_or_else(|| (*folder).into());
        let title = titles.get(&format!("{pack}/{folder}"));
        skills.push(BuiltinSkill {
            id: identifier(pack, folder),
            pack: (*pack).into(),
            folder: (*folder).into(),
            title: title.map_or_else(|| name.clone(), |title| title.title.clone()),
            summary: title.map(|title| title.summary.clone()).unwrap_or_default(),
            name,
            description: frontmatter(text, "description").unwrap_or_default(),
            category: pack_record.category,
            license: pack_record.license,
            copyright: pack_record.copyright,
            source: pack_record.source,
            files,
        });
    }
    let mcp = file("mcp/catalog.json")
        .and_then(|bytes| serde_json::from_slice::<McpCatalog>(bytes).ok())
        .map(|catalog| catalog.servers)
        .unwrap_or_default();
    BuiltinResources { skills, mcp }
}

/// The catalog compiled into this build.
pub fn builtin_resources() -> &'static BuiltinResources {
    static RESOURCES: OnceLock<BuiltinResources> = OnceLock::new();
    RESOURCES.get_or_init(load)
}

impl BuiltinResources {
    pub fn skill(&self, id: &str) -> Option<&BuiltinSkill> {
        self.skills.iter().find(|skill| skill.id == id)
    }

    pub fn mcp(&self, id: &str) -> Option<&BuiltinMcp> {
        self.mcp.iter().find(|server| server.id == id)
    }
}

impl BuiltinSkill {
    /// The text of `path`, relative to this skill's folder. A skill may refer
    /// to a sibling of its pack (`../shared/notes.md`); nothing outside the
    /// pack is reachable.
    pub fn text(&self, path: &str) -> Option<&'static str> {
        let mut parts = vec![self.folder.as_str()];
        for part in path.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop()?;
                }
                part => parts.push(part),
            }
        }
        if parts.is_empty() {
            return None;
        }
        let bytes = file(&format!("skills/{}/{}", self.pack, parts.join("/")))?;
        std::str::from_utf8(bytes).ok()
    }

    /// Writes this skill's pack under `root` once per build of the catalog
    /// and returns the skill's own directory there, so that an Agent can read
    /// the references and run the scripts with its native tools.
    pub fn materialize(&self, root: &Path) -> io::Result<PathBuf> {
        let prefix = format!("skills/{}/", self.pack);
        let files = BUILTIN_FILES
            .iter()
            .filter_map(|(name, bytes)| {
                name.strip_prefix(prefix.as_str())
                    .map(|path| (path, *bytes))
            })
            .collect::<Vec<_>>();
        let pack = root.join(&self.pack);
        let stamp = format!(
            "{}:{}:{}",
            env!("CARGO_PKG_VERSION"),
            files.len(),
            files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()
        );
        let marker = pack.join(".prismlab-builtin");
        if std::fs::read_to_string(&marker).is_ok_and(|saved| saved == stamp) {
            return Ok(pack.join(&self.folder));
        }
        for (path, bytes) in files {
            let target = pack.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(target, bytes)?;
        }
        std::fs::write(marker, stamp)?;
        Ok(pack.join(&self.folder))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn builtin_resources_mcp_catalog_deserializes_without_silent_fallback_or_duplicates() {
        let catalog: McpCatalog =
            serde_json::from_slice(file("mcp/catalog.json").unwrap()).unwrap();
        assert_eq!(catalog.servers.len(), 42);
        assert_eq!(builtin_resources().mcp.len(), catalog.servers.len());
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut connections = BTreeSet::new();
        for server in &catalog.servers {
            assert!(ids.insert(server.id.clone()), "duplicate ID: {}", server.id);
            assert!(
                names.insert(server.name.to_lowercase()),
                "duplicate name: {}",
                server.name
            );
            assert!(server.id.starts_with("builtin-mcp-"));
            assert!(!server.description.is_empty());
            assert!(!server.category.is_empty());
            assert!(server.homepage.starts_with("https://"));
            assert!(
                server
                    .data_flow
                    .as_ref()
                    .is_some_and(|value| !value.is_empty())
            );
            let connection = match server.transport.as_str() {
                "http" => {
                    assert!(server.command.is_none());
                    assert!(server.args.is_empty());
                    let url = server.url.as_ref().unwrap();
                    assert!(url.starts_with("https://") || url.starts_with("http://127.0.0.1:"));
                    url.trim_end_matches('/').to_lowercase()
                }
                "stdio" => {
                    assert!(server.url.is_none());
                    assert!(
                        server
                            .command
                            .as_ref()
                            .is_some_and(|value| !value.is_empty())
                    );
                    assert!(!server.args.iter().any(|arg| arg.contains("@latest")));
                    format!("{:?}:{:?}", server.command, server.args)
                }
                other => panic!("unknown transport: {other}"),
            };
            assert!(
                connections.insert(connection),
                "duplicate connection: {}",
                server.id
            );
        }
        // Existing templates retain their stable IDs alongside the additions.
        for id in [
            "context7",
            "deepwiki",
            "fetch",
            "duckduckgo",
            "tavily",
            "exa",
            "brave-search",
            "firecrawl",
            "arxiv",
            "paper-search",
            "semantic-scholar",
            "markitdown",
            "antv-chart",
            "playwright",
            "chrome-devtools",
            "git",
            "github",
            "memory",
            "sequential-thinking",
            "time",
            "microsoft-learn",
            "huggingface",
            "zotero",
            "docling",
            "pandoc",
            "excel",
            "jupyter",
            "repomix",
            "figma",
            "drawio",
            "searxng",
            "notion",
        ] {
            assert!(
                ids.contains(&format!("builtin-mcp-{id}")),
                "missing original: {id}"
            );
        }
    }

    #[test]
    fn builtin_resources_official_additions_have_chinese_metadata_and_documented_endpoints() {
        let chinese = |text: &str| text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        let catalog = builtin_resources();
        for (id, url) in [
            ("linear", "https://mcp.linear.app/mcp"),
            ("sentry", "https://mcp.sentry.dev/mcp"),
            ("atlassian", "https://mcp.atlassian.com/v1/mcp"),
            ("supabase", "https://mcp.supabase.com/mcp"),
            ("stripe", "https://mcp.stripe.com"),
            ("vercel", "https://mcp.vercel.com"),
            ("neon", "https://mcp.neon.tech/mcp"),
            ("cloudflare-docs", "https://docs.mcp.cloudflare.com/mcp"),
            ("figma-desktop", "http://127.0.0.1:3845/mcp"),
        ] {
            let server = catalog.mcp(&format!("builtin-mcp-{id}")).unwrap();
            assert_eq!(server.url.as_deref(), Some(url));
            assert_eq!(server.transport, "http");
            assert!(chinese(&server.description));
            assert!(chinese(&server.category));
            assert!(chinese(server.data_flow.as_deref().unwrap()));
            assert!(
                server
                    .license
                    .as_ref()
                    .is_some_and(|value| !value.is_empty())
            );
            for variable in server.env.iter().chain(&server.headers) {
                assert!(chinese(&variable.description));
            }
        }
        let filesystem = catalog.mcp("builtin-mcp-filesystem").unwrap();
        assert_eq!(filesystem.command.as_deref(), Some("npx"));
        assert_eq!(
            filesystem.args,
            ["-y", "@modelcontextprotocol/server-filesystem@2.4.1", "."]
        );
        assert!(chinese(&filesystem.description));
        assert!(
            filesystem
                .license
                .as_deref()
                .unwrap()
                .contains("Apache-2.0")
        );
        assert!(
            catalog
                .mcp("builtin-mcp-figma-desktop")
                .unwrap()
                .requires
                .as_deref()
                .unwrap()
                .contains("在开发模式启用桌面 MCP 服务")
        );
    }

    #[test]
    fn builtin_resources_mcp_and_variable_schemas_reject_unknown_fields() {
        let mut server = serde_json::to_value(&builtin_resources().mcp[0]).unwrap();
        server["unsupported"] = serde_json::json!(true);
        assert!(serde_json::from_value::<BuiltinMcp>(server).is_err());
        assert!(
            serde_json::from_value::<BuiltinMcpVariable>(serde_json::json!({
                "name": "API_KEY", "required": true, "description": "密钥", "value": "not-allowed"
            }))
            .is_err()
        );
    }
}
